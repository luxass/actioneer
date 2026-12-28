//! Action selectors shared by CLI commands and repository configuration.

use std::fs;
use std::process::Command;

use actioneer::{cli::Cli, config::ActioneerConfig, github::GitHubClient, scan::scan_workspace};
use clap::Parser;

fn selected(config: &str, args: &[&str]) -> Vec<String> {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("ci.yml"),
        "jobs:
  publish:
    uses: org/ci/.github/workflows/Publish.yml@main
  test:
    steps:
      - uses: Actions/Cache@main
      - uses: actions/cache/restore@main
      - uses: actions/cache/save@main
      - uses: actions/checkout@main
      - uses: other/cache/save@main
      - uses: other/cache/./extra/@main
      - uses: docker://alpine:3
",
    )
    .unwrap();
    let flags = ["actioneer", "--offline", "--skip-branches"];
    let cli = Cli::try_parse_from(flags.iter().chain(args).chain(&["ci.yml"])).unwrap();
    let mut config: ActioneerConfig = toml::from_str(config).unwrap();
    config.apply_overrides(&cli.config_args());
    let client = GitHubClient::new(&config, None);
    let report = scan_workspace(root.path(), cli.workflow_paths(), &config, &client).unwrap();
    report
        .all_references()
        .map(|row| row.resolved.located.reference.raw.clone())
        .collect()
}

#[test]
fn repository_exclusions_cover_subpaths_and_leave_unmatched_inventory() {
    assert_eq!(
        selected(
            "",
            &["audit", "--exclude", "actions/cache", "--exclude", "org/ci"]
        ),
        [
            "actions/checkout@main",
            "other/cache/save@main",
            "other/cache/./extra/@main",
            "docker://alpine:3"
        ]
    );
    // A pattern names path components, however the workflow spells the path.
    assert_eq!(
        selected("", &["--include", "other/cache/extra"]),
        ["other/cache/./extra/@main"]
    );
    assert!(selected("", &["--include", "org/ci/.github/workflows/publish.yml"]).is_empty());
    // A wildcard pattern still has to match the whole name.
    assert!(
        selected(
            "",
            &["--include", "actions/c*k", "--include", "actions/heck*"]
        )
        .is_empty()
    );
}

#[test]
fn a_repository_scan_rejects_an_include_that_matches_nothing() {
    let root = tempfile::tempdir().unwrap();
    let workflows = root.path().join(".github/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(
        workflows.join("ci.yml"),
        "jobs:\n  test:\n    steps:\n      - uses: actions/checkout@main\n",
    )
    .unwrap();
    let audit = |pattern| {
        Command::new(env!("CARGO_BIN_EXE_actioneer"))
            .current_dir(root.path())
            .env("ACTIONEER_CACHE", root.path().join("cache"))
            .args(["audit", "--offline", "--skip-branches", "--mode", "plain"])
            .args(["--include", "actions/*", "--include", pattern])
            .output()
            .unwrap()
    };
    let output = audit("actions/chekout");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("include pattern matches no reference: actions/chekout"),
        "{error}"
    );
    assert!(!audit("Actions/Checkout").stdout.is_empty());
}

#[test]
fn plain_output_reports_how_many_references_the_filters_skipped() {
    let root = tempfile::tempdir().unwrap();
    let workflow = "jobs:\n  test:\n    steps:\n      - uses: actions/checkout@main\n      - uses: docker://alpine:3\n";
    fs::write(root.path().join("ci.yml"), workflow).unwrap();
    for command in ["audit", "update"] {
        let output = Command::new(env!("CARGO_BIN_EXE_actioneer"))
            .current_dir(root.path())
            .env("ACTIONEER_CACHE", root.path().join("cache"))
            .args([command, "ci.yml", "--offline", "--mode", "plain"])
            .args(["--include", "actions/chekout"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Filters skipped 2 reference(s)."),
            "{stdout}"
        );
    }
}

#[test]
fn repeated_selectors_on_either_side_of_a_command_replace_only_their_own_list() {
    let defaults = "include = ['actions/cache']\nexclude = ['actions/cache/save']";
    assert_eq!(
        selected(defaults, &[]),
        ["Actions/Cache@main", "actions/cache/restore@main"]
    );
    assert_eq!(
        selected(
            defaults,
            &[
                "--include",
                "org/ci/.github/workflows/P*b*.yml",
                "audit",
                "--include",
                "*/cache/save",
            ]
        ),
        [
            "org/ci/.github/workflows/Publish.yml@main",
            "other/cache/save@main"
        ]
    );
    assert_eq!(
        selected(defaults, &["update", "--exclude", "actions/cache/r*"]),
        ["Actions/Cache@main", "actions/cache/save@main"]
    );
    assert_eq!(
        selected(
            defaults,
            &[
                "--exclude",
                "actions/cache/restore",
                "update",
                "--include",
                "actions/*",
                "--exclude",
                "*/checkout",
            ]
        ),
        ["Actions/Cache@main", "actions/cache/save@main"]
    );
}

#[test]
fn invalid_selectors_fail_during_cli_and_toml_parsing() {
    for key in ["include", "exclude"] {
        let flag = format!("--{key}");
        for pattern in [
            "",
            "  ",
            "actions",
            "/repo",
            "owner/",
            "a//b",
            "a/b/",
            "a/b/../c",
            "./local",
            ".github/workflows/ci.yml",
            "docker://alpine",
            "a/b@v1",
            "a/b c",
            "a/b?",
        ] {
            let err = Cli::try_parse_from(["actioneer", "update", "--apply", &flag, pattern])
                .unwrap_err();
            assert!(err.to_string().contains("invalid action selector"), "{err}");
            let toml = format!("{key} = ['valid/repo', {pattern:?}]");
            assert!(toml::from_str::<ActioneerConfig>(&toml).is_err(), "{toml}");
        }
        assert!(toml::from_str::<ActioneerConfig>(&format!("{key} = []")).is_err());
    }
}
