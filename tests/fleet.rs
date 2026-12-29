//! Exercise the real network client, then replay its cache through the compiled CLI.

#[path = "support/github.rs"]
mod mock;

use std::fs;
use std::process::Command;

use actioneer::{
    cache::resolve_cache_dir_with,
    config::{ActioneerConfig, PinMode},
    github::{GitHubClient, GitHubError},
    scan::{AuditIssue, ScanError, scan_workspace},
};
use mock::MockGitHub;
use serde_json::Value;
use tempfile::TempDir;

const CURRENT: &str = "/repos/org/tools/git/ref/tags/v4.1.0";
const TARGET: &str = "/repos/org/tools/git/ref/tags/v4.2.0";
const TAGS: &str = "/repos/org/tools/tags?per_page=100&page=1";
const RELEASES: &str = "/repos/org/tools/releases?per_page=100&page=1";
const OLD: &str = include_str!("../testdata/github/git_ref_tag_lightweight.json");
const NEW: &str = include_str!("../testdata/github/git_ref_branch_main.json");
const OLD_SHA: &str = "a81bbbf8298c0fa03ea29cdc473d45769f953675";
const NEW_SHA: &str = "b4ffde65f46336ab88eb53be808477a3936bae11";
const LIST: &str = include_str!("../testdata/github/releases_checkout.json");
const MIXED: &str = "name: Release
on: push
jobs:
  deploy:
    uses: 'org/tools/.github/workflows/deploy.yaml@v4.1.0'
    with:
      environment: staging
    secrets: inherit
  local:
    uses: ./.github/workflows/build.yml
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: org/tools/lint@v4.1.0
      - uses: org/tools/lint@v4.1.0
";

fn workspace(count: usize, workflow: &str) -> TempDir {
    let root = TempDir::new().unwrap();
    let dir = root.path().join(".github/workflows");
    fs::create_dir_all(&dir).unwrap();
    for i in 0..count {
        fs::write(dir.join(format!("ci-{i:03}.yml")), workflow).unwrap();
    }
    root
}

fn client(root: &TempDir, server: &MockGitHub, config: &ActioneerConfig) -> GitHubClient {
    let cache = resolve_cache_dir_with(root.path().join("cache").to_str());
    GitHubClient::new(config, cache).with_base_url(server.url())
}

fn cli(root: &TempDir, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_actioneer"))
        .current_dir(root.path())
        .env("ACTIONEER_CACHE", root.path().join("cache"))
        .args(["--offline", "--mode", "json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    if code == 0 {
        assert!(output.stderr.is_empty(), "{output:?}");
    }
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("expected JSON: {output:?}"))
}

fn tag_list(tags: &[(&str, &str)]) -> String {
    let rows: Vec<_> = tags
        .iter()
        .map(|(name, sha)| serde_json::json!({"name": name, "commit": {"sha": sha}}))
        .collect();
    serde_json::to_string(&rows).unwrap()
}

#[test]
fn mixed_styles_preserve_notes_and_spacing_through_a_second_scan() {
    let source = format!(
        concat!(
            "jobs:\r\n",
            "  build:\r\n",
            "    steps:\r\n",
            "      - uses: 'org/tools@v4.1.0'    # keep this note\r\n",
            "      - uses: org/tools@{sha}  #  v4.1.0   keep 🚀  \r\n",
            "      - uses: org/tools@v4.1.0 # v4.1.0 (build only)\r\n",
            "      - uses: org/tools@v4",
        ),
        sha = OLD_SHA
    );
    let root = workspace(1, &source);
    let path = root.path().join(".github/workflows/ci-000.yml");
    let tags = tag_list(&[
        ("v4.2.0", NEW_SHA),
        ("v4", NEW_SHA),
        ("v4.1.0", OLD_SHA),
        ("v4.3.0-rc.1", OLD_SHA),
    ]);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (RELEASES, 200, "[]"),
        (TAGS, 200, &tags),
    ]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert_eq!(report.stats.planned, 4);
    server.assert_requests(&[CURRENT, RELEASES, TAGS]);
    let pinned = cli(&root, &["update", "--apply"], 0);
    assert_eq!(pinned["applied"].as_array().unwrap().len(), 4);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!(
            concat!(
                "jobs:\r\n",
                "  build:\r\n",
                "    steps:\r\n",
                "      - uses: 'org/tools@{sha}'    # v4.2.0 keep this note\r\n",
                "      - uses: org/tools@{sha}  #  v4.2.0   keep 🚀  \r\n",
                "      - uses: org/tools@{sha} # v4.2.0 (build only)\r\n",
                "      - uses: org/tools@{sha} # v4.2.0",
            ),
            sha = NEW_SHA
        )
    );
    assert_eq!(cli(&root, &["audit"], 0)["stats"]["issues"], 0);
    assert_eq!(cli(&root, &["update"], 0), serde_json::json!([]));

    fs::write(&path, &source).unwrap();
    fs::write(
        root.path().join(".github/actioneer.toml"),
        "pin = \"auto\"\n",
    )
    .unwrap();
    let plan = cli(&root, &["update"], 0);
    assert_eq!(plan.as_array().unwrap().len(), 3);
    assert_eq!(plan[0]["to"]["label"], "v4.2.0");
    assert_eq!(plan[1]["to"]["pin"], NEW_SHA);
    assert_eq!(plan[1]["from"]["version"], "v4.1.0");
    assert!(
        plan[1]["to"]["label"]
            .as_str()
            .unwrap()
            .contains("v4.2.0 (")
    );
    let preview = cli(&root, &["update", "--dry-run"], 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let applied = cli(&root, &["update", "--apply"], 0);
    assert_eq!(applied["applied"], preview["applied"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        source.replace("v4.1.0", "v4.2.0").replace(OLD_SHA, NEW_SHA)
    );
    assert_eq!(cli(&root, &["update"], 0), serde_json::json!([]));
    assert_eq!(
        cli(&root, &["update", "--pin", "sha"], 0)
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn json_reports_the_actual_bump_instead_of_the_allowed_maximum() {
    let source = format!(
        "jobs:
  build:
    steps:
      - uses: org/tools@v4.1.0
      - uses: org/tools@v4.2.0
      - uses: org/tools@v3.0.0
      - uses: org/tools@{OLD_SHA} # v4.1.0 keep note
      - uses: org/tools@v4.1
      - uses: org/tools@v4
"
    );
    let root = workspace(1, &source);
    let tags = tag_list(&[
        ("v3.0.0", OLD_SHA),
        ("v4.1.0", OLD_SHA),
        ("v4.1", OLD_SHA),
        ("v4.2.0", "cccccccccccccccccccccccccccccccccccccccc"),
        ("v4", "cccccccccccccccccccccccccccccccccccccccc"),
        ("v4.2.1", NEW_SHA),
        ("v4.2", NEW_SHA),
    ]);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (RELEASES, 200, "[]"),
        (TAGS, 200, &tags),
    ]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES, TAGS]);

    let plan = cli(&root, &["update", "--pin", "auto", "--update", "major"], 0);
    assert_eq!(plan.as_array().unwrap().len(), 5);
    for (row, expected) in plan
        .as_array()
        .unwrap()
        .iter()
        .zip(["minor", "patch", "major", "minor", "minor"])
    {
        assert_eq!(
            row["reason"],
            serde_json::json!({"kind": "semver-bump", "level": expected}),
            "{row}"
        );
    }
    assert_eq!(plan[3]["to"]["pin"], NEW_SHA);
    assert_eq!(plan[4]["to"]["pin"], "v4.2");

    // Expanding v4 starts at the release its current commit identifies (v4.2.0).
    let pinned = cli(&root, &["update", "--update", "major"], 0);
    assert_eq!(pinned[5]["from"]["version"], "v4");
    assert_eq!(pinned[5]["to"]["version"], "v4.2.1");
    assert_eq!(pinned[5]["reason"]["level"], "patch");
}

#[test]
fn individual_tag_refs_win_over_a_stale_tag_index_in_either_workflow_order() {
    let root = workspace(1, "");
    let major = "/repos/org/tools/git/ref/tags/v4";
    // v4 has moved ahead of all published tags, so it must not be pinned backwards.
    let tags = tag_list(&[("v4", OLD_SHA), ("v4.1.0", OLD_SHA), ("v4.2.0", OLD_SHA)]);
    let server = MockGitHub::serve(&[
        (major, 200, NEW),
        (CURRENT, 200, OLD),
        (RELEASES, 200, "[]"),
        (TAGS, 200, &tags),
    ]);
    let config = ActioneerConfig::default();
    let github = client(&root, &server, &config);
    github.list_tags("org", "tools").unwrap();
    github.resolve_ref("org", "tools", "v4").unwrap();
    for (first, second) in [("v4.1.0", "v4"), ("v4", "v4.1.0")] {
        let source = format!(
            "jobs:\n  build:\n    steps:\n      - uses: org/tools@{first}\n      - uses: org/tools@{second}\n"
        );
        fs::write(root.path().join(".github/workflows/ci-000.yml"), source).unwrap();
        let report = scan_workspace(root.path(), &[], &config, &github).unwrap();
        let row = report
            .all_references()
            .find(|row| row.resolved.located.reference.raw == "org/tools@v4")
            .unwrap();
        assert_eq!(row.resolved.current.sha, NEW_SHA);
        assert!(row.planned.is_none());
        let offline = cli(&root, &["update"], 0);
        assert_eq!(offline.as_array().unwrap().len(), 1);
        assert_eq!(offline[0]["action"], "org/tools@v4.1.0");
    }
    server.assert_requests(&[major, CURRENT, RELEASES, TAGS]);
}

#[test]
fn compatible_limits_pre_one_updates_without_changing_the_default() {
    let source = "jobs:
  build:
    steps:
      - uses: org/tools@v0.5.7
      - uses: org/tools@v0.5
      - uses: org/tools@v0.0.1
      - uses: org/tools@v0
      - uses: org/tools@v0.0
";
    let root = workspace(1, source);
    let current = "/repos/org/tools/git/ref/tags/v0.5.7";
    let tags = tag_list(&[
        ("v0", OLD_SHA),
        ("v0.0", OLD_SHA),
        ("v0.0.1", OLD_SHA),
        ("v0.0.2", NEW_SHA),
        ("v0.5", OLD_SHA),
        ("v0.5.7", OLD_SHA),
        ("v0.5.9", NEW_SHA),
        ("v0.6.0", "cccccccccccccccccccccccccccccccccccccccc"),
    ]);
    let server = MockGitHub::serve(&[
        (current, 200, OLD),
        (RELEASES, 200, "[]"),
        (TAGS, 200, &tags),
    ]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[current, RELEASES, TAGS]);

    assert_eq!(cli(&root, &["update"], 0)[0]["to"]["version"], "v0.6.0");
    let plan = cli(
        &root,
        &["update", "--update", "compatible", "--pin", "auto"],
        0,
    );
    assert_eq!(plan.as_array().unwrap().len(), 1);
    assert_eq!(plan[0]["to"]["pin"], "v0.5.9");
    assert_eq!(plan[0]["reason"]["level"], "patch");

    fs::write(
        root.path().join(".github/actioneer.toml"),
        "update = \"compatible\"\n",
    )
    .unwrap();
    let audit = cli(&root, &["audit", "--pin", "auto"], 1);
    assert_eq!(audit["stats"]["config_blocked"], 3);
    let applied = cli(&root, &["update", "--apply"], 0);
    assert_eq!(applied["applied"].as_array().unwrap().len(), 5);
    let written = fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap();
    assert_eq!(written.matches(&format!("@{NEW_SHA} # v0.5.9")).count(), 3);
    // v0.0 cannot move to v0.0.2, but it is still pinned to the release it points to.
    assert_eq!(written.matches(&format!("@{OLD_SHA} # v0.0.1")).count(), 2);
    assert_eq!(cli(&root, &["update"], 0), serde_json::json!([]));
    let override_plan = cli(&root, &["update", "--update", "minor"], 0);
    assert_eq!(override_plan[0]["to"]["version"], "v0.6.0");
}

#[test]
fn auto_falls_back_to_the_exact_version_when_the_alias_is_too_young() {
    let source = "jobs:\n  build:\n    steps:\n      - uses: org/tools@v4.1\n";
    let root = workspace(1, source);
    let current = "/repos/org/tools/git/ref/tags/v4.1";
    let alias = "/repos/org/tools/git/ref/tags/v4.2";
    let mut list: Vec<Value> = serde_json::from_str(LIST).unwrap();
    list.push(serde_json::json!({
        "tag_name": "v4.2",
        "published_at": "9999-06-01T00:00:00Z",
        "prerelease": false,
    }));
    let server = MockGitHub::serve(&[
        (current, 200, OLD),
        (RELEASES, 200, &serde_json::to_string(&list).unwrap()),
        (TARGET, 200, NEW),
        (alias, 200, NEW),
    ]);
    let config = ActioneerConfig {
        pin: PinMode::Auto,
        min_release_age: Some("7d".parse().unwrap()),
        ..Default::default()
    };
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert_eq!(
        report.workflows[0].references[0]
            .planned
            .as_ref()
            .unwrap()
            .to_ref,
        "v4.2.0"
    );
    server.assert_requests(&[current, RELEASES, TARGET]);
    cli(
        &root,
        &[
            "update",
            "--apply",
            "--pin",
            "auto",
            "--min-release-age",
            "7d",
        ],
        0,
    );
    cli(
        &root,
        &["audit", "--pin", "auto", "--min-release-age", "7d"],
        0,
    );
}

#[test]
fn auto_moves_only_to_matching_published_aliases_at_the_requested_level() {
    let root = workspace(
        1,
        "jobs:\n  build:\n    steps:\n      - uses: org/tools@v4\n      - uses: org/tools/sub@v4.1\n",
    );
    let tags = tag_list(&[
        ("v4", OLD_SHA),
        ("v4.1", OLD_SHA),
        ("v4.2", NEW_SHA),
        ("v4.2.0", NEW_SHA),
        ("v5", NEW_SHA),
        ("v5.1", OLD_SHA),
        ("v5.1.0", NEW_SHA),
    ]);
    let major = "/repos/org/tools/git/ref/tags/v4";
    let server = MockGitHub::serve(&[(major, 200, OLD), (RELEASES, 200, "[]"), (TAGS, 200, &tags)]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[major, RELEASES, TAGS]);
    let plan = |level| cli(&root, &["update", "--pin", "auto", "--update", level], 0);
    assert_eq!(plan("patch"), serde_json::json!([]));
    let audit = |level| cli(&root, &["audit", "--pin", "auto", "--update", level], 1);
    assert_eq!(audit("patch")["stats"]["config_blocked"], 2);
    assert_eq!(audit("minor")["stats"]["config_blocked"], 1);
    assert_eq!(audit("major")["stats"]["config_blocked"], 0);
    let minor = plan("minor");
    assert_eq!(minor.as_array().unwrap().len(), 1);
    assert_eq!(minor[0]["to"]["pin"], "v4.2");
    let major = plan("major");
    assert_eq!(major[0]["to"]["pin"], "v5");
    // v5.1 points to a different commit, so use the precise tag instead.
    assert_eq!(major[1]["to"]["pin"], "v5.1.0");
}

#[test]
fn a_missing_alias_falls_back_to_the_release_but_a_server_error_blocks_the_update() {
    let source = "jobs:\n  build:\n    steps:\n      - uses: org/tools@v4.1 # v4.1.0-rc.1 build\n";
    let current = "/repos/org/tools/git/ref/tags/v4.1";
    let alias = "/repos/org/tools/git/ref/tags/v4.2";
    let config = ActioneerConfig {
        pin: PinMode::Auto,
        ..Default::default()
    };
    for status in [404, 503] {
        let root = workspace(1, source);
        let server = MockGitHub::serve(&[
            (current, 200, OLD),
            (RELEASES, 200, LIST),
            (TARGET, 200, NEW),
            (alias, status, "unavailable"),
        ]);
        let report =
            scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
        server.assert_requests(&[current, RELEASES, TARGET, alias]);
        assert!(
            report
                .all_references()
                .next()
                .unwrap()
                .issues
                .iter()
                .any(|issue| matches!(issue, AuditIssue::CommentMismatch { .. }))
        );
        if status == 503 {
            assert_eq!(report.stats.planned, 0);
            assert_eq!(report.unresolved_references().count(), 1);
            continue;
        }
        assert_eq!(report.stats.planned, 1);
        assert_eq!(
            report.workflows[0].references[0]
                .planned
                .as_ref()
                .unwrap()
                .to_ref,
            "v4.2.0"
        );
        cli(&root, &["update", "--pin", "auto", "--apply"], 0);
        assert_eq!(
            fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
            source.replace("@v4.1 # v4.1.0-rc.1", "@v4.2.0 # v4.2.0")
        );
    }
}

#[test]
fn tags_never_bypass_release_age_or_hide_a_failed_fetch() {
    let root = workspace(2, MIXED);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (RELEASES, 200, "[]"),
        (TAGS, 503, "down"),
    ]);
    let config = ActioneerConfig {
        min_release_age: Some("7d".parse().unwrap()),
        ..Default::default()
    };
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert_eq!(report.stats.planned, 0);
    server.assert_requests(&[CURRENT, RELEASES]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES, TAGS]);
    assert_eq!(report.unresolved_references().count(), 6);
    assert!(
        report
            .unresolved_references()
            .all(|(_, message)| message.contains("tag list"))
    );
}

#[test]
fn composite_actions_are_scanned_once_and_explicit_targets_never_expand() {
    let root = workspace(
        1,
        "jobs:\n  build:\n    steps:\n      - uses: ./tools/build\n      - uses: org/tools@v4.1.0\n",
    );
    let manifest = "runs:\n  using: composite\n  steps:\n    - uses: ./tools/build\n    - uses: org/tools/lint@v4.1.0\n";
    // Only the build action refers to lint, which in turn refers back to build.
    let nested = manifest.replace("./tools/build", "./tools/lint");
    let paths = [
        ("action.yml", manifest),
        (".github/actions/check/action.yml", manifest),
        ("tools/build/action.yaml", nested.as_str()),
        ("tools/lint/action.yml", manifest),
    ];
    for (path, manifest) in paths {
        let file = root.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, manifest).unwrap();
    }
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES, TARGET]);
    assert_eq!(report.stats.workflows, 1 + paths.len());
    assert_eq!(report.stats.planned, 1 + paths.len());
    let only_ci = cli(&root, &["update", ".github/workflows", "--apply"], 0);
    assert_eq!(only_ci["applied"].as_array().unwrap().len(), 1);
    for (path, manifest) in paths {
        assert_eq!(
            fs::read_to_string(root.path().join(path)).unwrap(),
            manifest
        );
    }
    let applied = cli(&root, &["update", "--pin", "auto", "--apply"], 0);
    assert_eq!(applied["applied"].as_array().unwrap().len(), paths.len());
    for (path, manifest) in paths {
        assert_eq!(
            fs::read_to_string(root.path().join(path)).unwrap(),
            manifest.replace("v4.1.0", "v4.2.0")
        );
    }
    assert_eq!(
        cli(&root, &["update", "--pin", "auto"], 0),
        serde_json::json!([])
    );
}

#[test]
fn selectors_skip_lookups_and_edits_without_changing_local_action_discovery() {
    let untouched = concat!(
        "      - uses: ./tools/build\n",
        "      - uses: org/tools/save@v4.1.0\n",
        "      - uses: org/tools/save@v9\n",
        "      - uses: org/broken@v1\n",
        "      - uses: other/tools@v1\n",
    );
    let root = workspace(1, &format!("{MIXED}{untouched}"));
    let manifest = root.path().join("tools/build/action.yml");
    let build = "runs:\n  using: composite\n  steps:\n    - uses: org/tools/build@v4.1.0\n";
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(&manifest, build).unwrap();
    fs::write(
        root.path().join(".github/actioneer.toml"),
        "pin = 'tag'\ninclude = ['org/*']\nexclude = ['org/broken', 'org/tools/save']\n",
    )
    .unwrap();
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
        ("/repos/org/broken/git/ref/tags/v1", 429, "rate limited"),
    ]);
    let config = actioneer::config::load(root.path()).unwrap();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES, TARGET]);
    assert_eq!(report.stats.references, 4);
    assert_eq!(report.stats.filtered, 6);
    assert_eq!(report.stats.planned, 4);
    assert_eq!(
        cli(&root, &["audit"], 0),
        serde_json::to_value(&report).unwrap()
    );

    let excluded = cli(
        &root,
        &["update", "--include", "org/tools/save", "--apply"],
        0,
    );
    assert_eq!(excluded["applied"], serde_json::json!([]));
    let plan = cli(&root, &["update", ".github/workflows"], 0);
    assert_eq!(plan.as_array().unwrap().len(), 3);
    let applied = cli(&root, &["update", ".github/workflows", "--apply"], 0);
    assert_eq!(applied["applied"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        format!("{}{untouched}", MIXED.replace("v4.1.0", "v4.2.0"))
    );
    assert_eq!(fs::read_to_string(&manifest).unwrap(), build);

    let applied = cli(&root, &["--include", "org/tools/build", "--apply"], 0);
    assert_eq!(applied["applied"].as_array().unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(manifest).unwrap(),
        build.replace("v4.1.0", "v4.2.0")
    );
}

#[test]
fn mixed_workflow_audit_preview_apply_and_rescan_agree() {
    let root = workspace(1, MIXED);
    let path = root.path().join(".github/workflows/ci-000.yml");
    let config = ActioneerConfig::default();
    {
        let server = MockGitHub::serve(&[
            (CURRENT, 200, OLD),
            (TARGET, 200, NEW),
            (RELEASES, 200, LIST),
        ]);
        let report =
            scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
        assert_eq!(report.stats.planned, 3);
        assert_eq!(report.stats.secondary, 1);
        server.assert_requests(&[CURRENT, RELEASES, TARGET]);
    }

    let audit = cli(&root, &["audit"], 1);
    assert_eq!(audit["stats"]["issues"], 3);
    let plan = cli(&root, &["update"], 0);
    assert_eq!(plan.as_array().unwrap().len(), 3);
    assert_eq!(plan[0]["line"], 5);
    assert_eq!(
        plan[0]["action"],
        "org/tools/.github/workflows/deploy.yaml@v4.1.0"
    );
    assert_eq!(plan[0]["to"]["pin"], NEW_SHA);
    let preview = cli(&root, &["update", "--dry-run"], 0);
    assert_eq!(preview["dry_run"], true);
    assert_eq!(fs::read_to_string(&path).unwrap(), MIXED);
    let applied = cli(&root, &["update", "--apply"], 0);
    assert_eq!(applied["applied"], preview["applied"]);
    assert_eq!(applied["applied"].as_array().unwrap().len(), 3);
    assert_eq!(applied["failures"], serde_json::json!([]));
    let expected = MIXED
        .replace("@v4.1.0'", &format!("@{NEW_SHA}' # v4.2.0"))
        .replace("@v4.1.0", &format!("@{NEW_SHA} # v4.2.0"));
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(cli(&root, &["audit"], 0)["stats"]["issues"], 0);
    assert_eq!(cli(&root, &["update"], 0), serde_json::json!([]));
}

#[test]
fn tag_mode_rewrites_only_workflow_references_not_matching_script_text() {
    let source = concat!(
        "name: 发布\r\njobs:\r\n  build:\r\n    steps:\r\n",
        "      - run: |\r\n          uses: org/tools@v4.1.0\r\n",
        "      - uses: org/tools@v4.1.0\r\n",
        "  publish:\r\n    uses: \"org/tools/.github/workflows/release.yml@v4.1.0\" # v4.1.0",
    );
    let root = workspace(1, source);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    let plan = cli(&root, &["update", "--pin", "tag"], 0);
    assert_eq!(plan[0]["to"]["version"], "v4.2.0");
    assert_eq!(plan[0]["line"], 7);
    let output = cli(
        &root,
        &[
            "update",
            "--pin",
            "tag",
            "--apply",
            ".github/workflows/ci-000.yml",
        ],
        0,
    );
    assert_eq!(output["applied"].as_array().unwrap().len(), 2);
    let expected = concat!(
        "name: 发布\r\njobs:\r\n  build:\r\n    steps:\r\n",
        "      - run: |\r\n          uses: org/tools@v4.1.0\r\n",
        "      - uses: org/tools@v4.2.0\r\n",
        "  publish:\r\n    uses: \"org/tools/.github/workflows/release.yml@v4.2.0\" # v4.2.0",
    );
    assert_eq!(
        fs::read(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        expected.as_bytes()
    );
    assert_eq!(
        cli(&root, &["update", "--pin", "tag"], 0),
        serde_json::json!([])
    );
}

#[test]
fn already_current_release_can_be_pinned_without_a_version_bump() {
    let root = workspace(
        1,
        "jobs:\n  build:\n    steps:\n      - uses: org/tools@v4.2.0\n",
    );
    let server = MockGitHub::serve(&[(TARGET, 200, NEW), (RELEASES, 200, LIST)]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[TARGET, RELEASES]);
    let plan = cli(&root, &["update"], 0);
    assert_eq!(plan[0]["reason"]["kind"], "pin-to-sha");
    assert_eq!(plan[0]["to"]["pin"], NEW_SHA);
    assert_eq!(plan[0]["to"]["version"], "v4.2.0");
    assert_eq!(
        cli(&root, &["update", "--pin", "tag"], 0),
        serde_json::json!([])
    );
}

#[test]
fn repository_requests_overlap_but_results_keep_workflow_order() {
    let source = "jobs:\n  build:\n    steps:\n      - uses: Org/Other@v4.1.0\n      - uses: org/tools@v4.1.0\n      - uses: org/other@v4.1.0\n";
    let root = workspace(2, source);
    let other = "/repos/Org/Other/git/ref/tags/v4.1.0";
    let list = "/repos/Org/Other/releases?per_page=100&page=1";
    let target = "/repos/Org/Other/git/ref/tags/v4.2.0";
    let server = MockGitHub::serve_after_connections(
        &[
            (other, 200, OLD),
            (list, 200, LIST),
            (target, 200, NEW),
            (CURRENT, 200, OLD),
            (RELEASES, 200, LIST),
            (TARGET, 200, NEW),
        ],
        2,
    );
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[other, list, target, CURRENT, RELEASES, TARGET]);
    assert_eq!(report.stats.planned, 6);
    let offline = cli(&root, &["update"], 0);
    for (i, row) in offline.as_array().unwrap().iter().enumerate() {
        assert_eq!(
            row["action"],
            ["Org/Other@v4.1.0", "org/tools@v4.1.0", "org/other@v4.1.0"][i % 3]
        );
        assert_eq!(row["line"], 4 + i % 3);
    }
    assert_eq!(offline.as_array().unwrap().len(), 6);
}

#[test]
fn large_no_cache_scan_shares_successes_and_failures_and_skips_branches() {
    let yaml = format!(
        "{MIXED}      - uses: org/tools@main\n      - uses: org/broken@v1.0.0\n      - uses: org/broken@v1.0.0\n"
    );
    let root = workspace(128, &yaml);
    let broken = "/repos/org/broken/git/ref/tags/v1.0.0";
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
        (broken, 404, "sensitive error body"),
    ]);
    let config = ActioneerConfig {
        no_cache: true,
        skip_branches: true,
        ..Default::default()
    };
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES, TARGET, broken]);
    assert!(!root.path().join("cache").exists());
    assert_eq!(report.stats.workflows, 128);
    assert_eq!(report.stats.references, 128 * 7);
    assert_eq!(report.stats.planned, 128 * 3);
    assert_eq!(report.stats.blocked, 128 * 3);
    assert_eq!(report.unresolved_references().count(), 128 * 2);
    assert!(
        report
            .unresolved_references()
            .all(|(_, msg)| msg.contains("not found") && !msg.contains("sensitive"))
    );
}

#[test]
fn shared_release_pages_and_explicit_paths_keep_a_large_apply_scoped() {
    let root = workspace(128, MIXED);
    // Put the best patch on the last page. Do not rely on GitHub returning semver order.
    let pages: Vec<_> = (0..10)
        .map(|page| {
            let path = format!("/repos/org/tools/releases?per_page=100&page={}", page + 1);
            let entries: Vec<_> = (0..100)
                .map(|i| {
                    serde_json::json!({
                        "tag_name": format!("v4.1.{}", page * 100 + i),
                        "published_at": "2020-06-01T00:00:00Z",
                        "prerelease": false,
                    })
                })
                .collect();
            (path, serde_json::to_string(&entries).unwrap())
        })
        .collect();
    let target = "/repos/org/tools/git/ref/tags/v4.1.999";
    let mut routes = vec![(CURRENT, 200, OLD), (target, 200, NEW)];
    routes.extend(
        pages
            .iter()
            .map(|(path, body)| (path.as_str(), 200, body.as_str())),
    );
    let server = MockGitHub::serve(&routes);
    let config = ActioneerConfig {
        min_release_age: Some("7d".parse().unwrap()),
        ..Default::default()
    };
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&routes.iter().map(|route| route.0).collect::<Vec<_>>());
    assert_eq!(report.stats.planned, 128 * 3);
    assert!(
        report.planned_changes().all(|(_, row)| row
            .planned
            .as_ref()
            .unwrap()
            .to_comment
            .as_deref()
            == Some("v4.1.999"))
    );

    let first = ".github/workflows/ci-000.yml";
    let last = ".github/workflows/ci-127.yml";
    let result = cli(&root, &["update", "--apply", last, first, last], 0);
    let applied = result["applied"].as_array().unwrap();
    assert_eq!(applied.len(), 6);
    assert!(
        applied[0]["workflow_path"]
            .as_str()
            .unwrap()
            .ends_with("ci-000.yml")
    );
    assert!(
        applied[5]["workflow_path"]
            .as_str()
            .unwrap()
            .ends_with("ci-127.yml")
    );
    for i in 0..128 {
        let path = root.path().join(format!(".github/workflows/ci-{i:03}.yml"));
        let text = fs::read_to_string(path).unwrap();
        if i == 0 || i == 127 {
            assert_eq!(text.matches(NEW_SHA).count(), 3);
            assert_eq!(text.matches("# v4.1.999").count(), 3);
        } else {
            assert_eq!(text, MIXED, "unselected file {i}");
        }
    }
    assert_eq!(
        cli(&root, &["update", first, last], 0),
        serde_json::json!([])
    );
}

#[test]
fn inline_uses_edits_preserve_the_mapping_and_ignore_identical_script_and_input_text() {
    let source = |pin: &str, note: &str, suffix: &str| {
        format!(
            "jobs:
  build:
    steps:
      - run: |
          uses: org/tools@v4.1.0
      - {{ name: '測試', uses: 'org/tools@{pin}', with: {{ uses: org/tools@v4.1.0 }} }}  # {note}keep note
  lint:
    steps: [{{ uses: org/tools/lint@{pin} }}]{suffix}
  call: {{ uses: org/tools/.github/workflows/build.yml@{pin}, secrets: inherit }}{suffix}",
        )
        .replace('\n', "\r\n")
    };
    let yaml = source("v4.1.0", "", "");
    let root = workspace(1, &yaml);
    let path = root.path().join(".github/workflows/ci-000.yml");
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert_eq!(report.stats.planned, 3);
    let preview = cli(&root, &["update", "--dry-run"], 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), yaml);
    let result = cli(&root, &["update", "--apply"], 0);
    assert_eq!(result["applied"], preview["applied"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        source(NEW_SHA, "v4.2.0 ", " # v4.2.0")
    );
    assert_eq!(cli(&root, &["update"], 0), serde_json::json!([]));

    fs::write(&path, yaml).unwrap();
    cli(&root, &["update", "--pin", "tag", "--apply"], 0);
    assert_eq!(fs::read_to_string(path).unwrap(), source("v4.2.0", "", ""));
}

#[test]
fn shared_anchors_and_multiple_inline_steps_cannot_redirect_a_write() {
    let yaml = concat!(
        "jobs:\n  build:\n    steps:\n",
        "      - run: |\n          uses: org/tools@v4.1.0\n",
        "      - &shared\n        uses: org/tools@v4.1.0 # 測試\n      - *shared\n",
        "      - uses: org/tools/lint@v4.1.0\n",
        "  test:\n    steps: [{ uses: org/tools@v4.1.0 }, { uses: org/tools/lint@v4.1.0 }]\n",
    );
    let root = workspace(1, yaml);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert_eq!(report.stats.planned, 1);
    assert_eq!(report.unresolved_references().count(), 4);
    for (located, reason) in report.unresolved_references() {
        assert_eq!(located.reference.line, None);
        assert!(reason.contains("source line"));
    }
    let preview = cli(&root, &["update", "--dry-run"], 1);
    assert_eq!(preview["applied"].as_array().unwrap().len(), 1);
    assert_eq!(preview["applied"][0]["line"], 9);
    let result = Command::new(env!("CARGO_BIN_EXE_actioneer"))
        .current_dir(root.path())
        .env("ACTIONEER_CACHE", root.path().join("cache"))
        .args(["update", "--offline", "--apply"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        yaml
    );
}

#[test]
fn failed_target_or_release_list_is_not_reported_as_up_to_date() {
    for failed in [TARGET, RELEASES] {
        let root = workspace(2, MIXED);
        let mut routes = vec![(CURRENT, 200, OLD), (failed, 503, "sensitive error body")];
        if failed == TARGET {
            routes.push((RELEASES, 200, LIST));
        }
        let server = MockGitHub::serve(&routes);
        let config = ActioneerConfig::default();
        let report =
            scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
        assert_eq!(report.stats.planned, 0);
        assert_eq!(report.stats.blocked, 6);
        assert_eq!(report.unresolved_references().count(), 6);
        assert!(report.unresolved_references().all(|(_, msg)| {
            msg.contains("GitHub API request failed") && !msg.contains("sensitive")
        }));
        server.assert_requests(&routes.iter().map(|r| r.0).collect::<Vec<_>>());
        assert_eq!(cli(&root, &["update"], 1), serde_json::json!([]));
    }
}

#[test]
fn verified_sha_uses_the_release_date_and_respects_the_age_gate() {
    let root = workspace(
        1,
        &format!("jobs:\n  build:\n    steps:\n      - uses: org/tools@{OLD_SHA} # v4.1.0\n"),
    );
    let list = LIST.replace("2020-06-01", "9999-06-01");
    let server = MockGitHub::serve(&[(CURRENT, 200, OLD), (RELEASES, 200, &list)]);
    let config = ActioneerConfig {
        min_release_age: Some("7d".parse().unwrap()),
        ..Default::default()
    };
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    server.assert_requests(&[CURRENT, RELEASES]);
    assert_eq!(report.stats.planned, 0);
    assert_eq!(report.stats.blocked, 1);
    assert!(matches!(
        report.workflows[0].references[0].issues.as_slice(),
        [AuditIssue::ReleaseTooYoung { .. }]
    ));
}

#[test]
fn a_rate_limit_stops_queued_repositories_but_not_the_next_scan() {
    let mut source = String::from("jobs:\n  build:\n    steps:\n");
    let paths: Vec<_> = (0..12)
        .map(|id| {
            source.push_str(&format!("      - uses: org/tool-{id}@v1\n"));
            format!("/repos/org/tool-{id}/git/ref/tags/v1")
        })
        .collect();
    let root = workspace(1, &source);
    let routes: Vec<_> = paths
        .iter()
        .map(|path| (path.as_str(), 429, "rate limited"))
        .collect();
    let server = MockGitHub::serve_after_connections(&routes, 4);
    let config = ActioneerConfig::default();
    let github = client(&root, &server, &config);
    let scan = || scan_workspace(root.path(), &[], &config, &github);
    assert!(matches!(
        scan(),
        Err(ScanError::GitHub(GitHubError::RateLimited))
    ));
    let mut expected: Vec<_> = paths[..4].iter().map(String::as_str).collect();
    server.assert_requests(&expected);

    fs::write(
        root.path().join(".github/workflows/ci-000.yml"),
        "jobs:\n  build:\n    steps:\n      - uses: org/tool-4@v1\n",
    )
    .unwrap();
    assert!(matches!(
        scan(),
        Err(ScanError::GitHub(GitHubError::RateLimited))
    ));
    expected.push(&paths[4]);
    server.assert_requests(&expected);
}

#[test]
fn rate_limit_during_planning_stops_the_scan_instead_of_retrying_each_row() {
    let root = workspace(2, MIXED);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (RELEASES, 200, LIST),
        (TARGET, 429, "private"),
    ]);
    let config = ActioneerConfig::default();
    let result = scan_workspace(root.path(), &[], &config, &client(&root, &server, &config));
    assert!(matches!(
        result,
        Err(ScanError::GitHub(GitHubError::RateLimited))
    ));
    server.assert_requests(&[CURRENT, RELEASES, TARGET]);
}

#[test]
fn bulk_apply_refuses_incomplete_scan_while_preview_keeps_known_plans() {
    let yaml = format!("{MIXED}      - uses: org/broken@v1.0.0\n");
    let root = workspace(1, &yaml);
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    let report =
        scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();
    assert!(report.all_references().any(|r| {
        r.issues
            .iter()
            .any(|i| matches!(i, AuditIssue::ResolutionFailed { .. }))
    }));
    assert_eq!(
        cli(&root, &["update", "--dry-run"], 1)["applied"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let output = Command::new(env!("CARGO_BIN_EXE_actioneer"))
        .current_dir(root.path())
        .env("ACTIONEER_CACHE", root.path().join("cache"))
        .args(["update", "--offline", "--apply"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("incomplete scan") && stderr.contains("org/broken@v1.0.0"),
        "{stderr}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        yaml
    );
}

#[test]
fn tag_mode_converts_a_sha_pin_and_preserves_the_note() {
    let workflow = |pin: &str, version: &str| {
        format!(
            "jobs:\n  build:\n    steps:\n      - uses:\t'org/tools@{pin}'\t#  {version}\twas v4.1.0  \n"
        )
    };
    let root = workspace(1, &workflow(OLD_SHA, "v4.1.0"));
    let server = MockGitHub::serve(&[
        (CURRENT, 200, OLD),
        (TARGET, 200, NEW),
        (RELEASES, 200, LIST),
    ]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();

    cli(&root, &["update", "--pin", "tag", "--apply"], 0);
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        workflow("v4.2.0", "v4.2.0")
    );
}

#[test]
fn shared_sha_follows_each_version_comment_on_its_own_major_line() {
    let workflow = |sha3: &str, v3: &str, sha4: &str, v4: &str| {
        format!(
            "jobs:\n  build:\n    steps:\n      - uses: org/tools@{sha3} # {v3}\n      - uses:  org/tools@{sha4}  #\t{v4}\n"
        )
    };
    let root = workspace(1, &workflow(OLD_SHA, "v3", OLD_SHA, "v4"));
    let v3_sha = "3".repeat(40);
    let tags = tag_list(&[
        ("v3.5.0", OLD_SHA),
        ("v3.6.0", &v3_sha),
        ("v4.1.0", OLD_SHA),
        ("v4.2.0", NEW_SHA),
    ]);
    let server = MockGitHub::serve(&[(RELEASES, 200, "[]"), (TAGS, 200, &tags)]);
    let config = ActioneerConfig::default();
    scan_workspace(root.path(), &[], &config, &client(&root, &server, &config)).unwrap();

    cli(&root, &["update", "--apply"], 0);
    assert_eq!(
        fs::read_to_string(root.path().join(".github/workflows/ci-000.yml")).unwrap(),
        workflow(&v3_sha, "v3.6.0", NEW_SHA, "v4.2.0")
    );
}
