//! Exercise the real network client, then replay its cache through the compiled CLI.

#[path = "support/github.rs"]
mod mock;

use std::fs;
use std::process::Command;

use actioneer::{
    cache::resolve_cache_dir_with,
    config::ActioneerConfig,
    github::{GitHubClient, GitHubError},
    scan::{AuditIssue, ScanError, scan_workspace},
};
use mock::MockGitHub;
use serde_json::Value;
use tempfile::TempDir;

const CURRENT: &str = "/repos/org/tools/git/ref/tags/v4.1.0";
const TARGET: &str = "/repos/org/tools/git/ref/tags/v4.2.0";
const RELEASES: &str = "/repos/org/tools/releases?per_page=100&page=1";
const OLD: &str = include_str!("../testdata/github/git_ref_tag_lightweight.json");
const NEW: &str = include_str!("../testdata/github/git_ref_branch_main.json");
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
fn an_unlocatable_flow_mapping_cannot_redirect_a_write_into_a_script() {
    let yaml = concat!(
        "jobs:\n  build:\n    steps:\n",
        "      - run: |\n          uses: org/tools@v4.1.0\n",
        "      - { uses: org/tools@v4.1.0 }\n",
        "      - uses: org/tools/lint@v4.1.0\n",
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
    let (located, reason) = report.unresolved_references().next().unwrap();
    assert_eq!(located.reference.line, None);
    assert!(reason.contains("source line"));
    let preview = cli(&root, &["update", "--dry-run"], 1);
    assert_eq!(preview["applied"].as_array().unwrap().len(), 1);
    assert_eq!(preview["applied"][0]["line"], 7);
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
    let sha = "a81bbbf8298c0fa03ea29cdc473d45769f953675";
    let root = workspace(
        1,
        &format!("jobs:\n  build:\n    steps:\n      - uses: org/tools@{sha} # v4.1.0\n"),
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
