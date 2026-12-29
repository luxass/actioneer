//! Integration tests for applying planned workflow changes.

use std::fs;
use std::path::{Path, PathBuf};

use actioneer::config::{ActioneerConfig, PinMode};
use actioneer::engine::{comment_matches_ref, parse_workflow};
use actioneer::github::{RefKind, ResolvedRef};
use actioneer::scan::{
    ApplyReport, ApplyTarget, LocatedReference, PlanReason, PlannedChange, ReferenceReport,
    ResolvedReference, ScanReport, ScanStats, WorkflowReport, all_planned_targets, apply,
};
use tempfile::TempDir;

fn workflow_report(path: &Path, content: &str, planned: PlannedChange) -> ScanReport {
    let document = parse_workflow(content).unwrap();
    let count = document.references.len();
    let references = document
        .references
        .into_iter()
        .map(|reference| ReferenceReport {
            resolved: ResolvedReference {
                comment_match: comment_matches_ref(&reference),
                located: LocatedReference {
                    workflow_path: path.to_path_buf(),
                    reference,
                },
                current: ResolvedRef {
                    sha: "a".repeat(40),
                    ref_kind: RefKind::Tag,
                    published_at: None,
                },
            },
            issues: vec![],
            planned: Some(planned.clone()),
        })
        .collect();

    ScanReport {
        workflows: vec![WorkflowReport {
            path: path.to_path_buf(),
            name: Some("CI".into()),
            references,
        }],
        stats: ScanStats {
            workflows: 1,
            references: count,
            planned: count,
            ..Default::default()
        },
    }
}

const WORKFLOW: &str = concat!(
    "name: CI\non: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n",
    "      - uses: actions/checkout@v4.1.0\n",
);

fn tag_bump() -> PlannedChange {
    PlannedChange {
        from_ref: "v4.1.0".into(),
        to_ref: "v4.2.0".into(),
        from_version: Some("v4.1.0".into()),
        to_sha: "b".repeat(40),
        to_comment: None,
        reason: PlanReason::SemverBump {
            level: "minor".into(),
        },
    }
}

fn apply_tags(root: &Path, report: &ScanReport, dry_run: bool) -> ApplyReport {
    let config = ActioneerConfig {
        pin: PinMode::Tag,
        ..Default::default()
    };
    let targets = all_planned_targets(report);
    apply(root, report, &targets, &config, dry_run).unwrap()
}

#[test]
fn apply_tag_bump_leaves_an_external_hard_link_unchanged() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    let external = dir.path().join("original.yml");
    let workflow_path = Path::new(".github/workflows/ci.yml");
    let file = root.join(workflow_path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&external, WORKFLOW).unwrap();
    fs::hard_link(&external, &file).unwrap();

    let report = workflow_report(workflow_path, WORKFLOW, tag_bump());
    let result = apply_tags(&root, &report, false);
    assert_eq!(result.applied.len(), 1);
    assert!(result.failures.is_empty());
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        WORKFLOW.replace("v4.1.0", "v4.2.0")
    );
    assert_eq!(fs::read_to_string(external).unwrap(), WORKFLOW);
}

#[test]
fn apply_sha_bump_updates_comment() {
    let dir = TempDir::new().unwrap();
    let workflow_path = PathBuf::from(".github/workflows/ci.yml");
    let file = dir.path().join(&workflow_path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let old_sha = "a81bbbf8298c0fa03ea29cdc473d45769f953675";
    let new_sha = "df4cb1c069e1874edd31b4311f1884172cec0e10";
    let content = format!(
        "name: CI\non: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@{old_sha} # v4.2.0\n"
    );
    fs::write(&file, &content).unwrap();

    let report = workflow_report(
        &workflow_path,
        &content,
        PlannedChange {
            from_ref: old_sha.into(),
            to_ref: new_sha.into(),
            from_version: Some("v4.2.0".into()),
            to_sha: new_sha.into(),
            to_comment: Some("v4.3.0".into()),
            reason: PlanReason::SemverBump {
                level: "minor".into(),
            },
        },
    );

    let config = ActioneerConfig::default();
    let targets = vec![ApplyTarget {
        workflow_path,
        line: 7,
    }];

    let result = apply(dir.path(), &report, &targets, &config, false).unwrap();
    assert_eq!(result.applied.len(), 1);

    let updated = fs::read_to_string(&file).unwrap();
    assert!(updated.contains(&format!("uses: actions/checkout@{new_sha} # v4.3.0")));
}

#[test]
fn apply_dry_run_does_not_write() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    fs::write(&file, WORKFLOW).unwrap();
    let report = workflow_report(path, WORKFLOW, tag_bump());
    let result = apply_tags(dir.path(), &report, true);
    assert_eq!(result.applied.len(), 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), WORKFLOW);
}

#[test]
fn apply_rejects_stale_lines_and_comments_but_writes_valid_targets() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    let scanned = concat!(
        "jobs:\n  build:\n    steps:\n",
        "      - uses: actions/checkout@v4.1.0\n",
        "      - uses: actions/checkout@v4.1.0\n",
        "      - uses: actions/checkout@v4.1.0\n",
        "      - uses: actions/checkout@v4.1.0 # v4.1.0\n",
        "      - uses: actions/checkout@v4.1.0 # v4.1.0\n",
        "      - uses: actions/cache@v4.1.0\n",
    );
    let on_disk = concat!(
        "jobs:\n  build:\n    steps:\n",
        "      # - uses: actions/checkout@v4.1.0\n",
        "      - uses: actions/checkout@v9.9.9\n",
        "      - uses: actions/checkout@v4.1.0 # keep this\n",
        "      - uses: actions/checkout@v4.1.0\n",
        "      - uses: actions/checkout@v4.1.0 # edited\n",
        "      - uses: actions/cache@v4.1.0\n",
    );
    fs::write(&file, on_disk).unwrap();
    let report = workflow_report(path, scanned, tag_bump());
    for dry_run in [true, false] {
        let result = apply_tags(dir.path(), &report, dry_run);
        assert_eq!(result.failures.len(), 5);
        assert_eq!(result.applied.len(), 1);
        assert_eq!(result.applied[0].line, 9);
    }
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        on_disk.replace("cache@v4.1.0", "cache@v4.2.0")
    );
}

#[test]
fn apply_rejects_missing_changed_or_repurposed_uses_lines_without_writing() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    let truncated = "jobs:\n  build:\n    steps:\n      -   name: Checkout\n";
    let scanned = format!("{truncated}          uses: actions/checkout@v4.1.0\n");
    let report = workflow_report(path, &scanned, tag_bump());
    let script = scanned.replace("-   name: Checkout", "- run: |");
    assert!(parse_workflow(&script).unwrap().references.is_empty());
    for changed in [
        script,
        scanned.replace("build:", "publish:"),
        truncated.to_owned(),
        String::new(),
        // Same file size, but the old end of the ref falls inside β.
        scanned.replace("v4.1.0\n", "v4.1.β"),
    ] {
        fs::write(&file, &changed).unwrap();
        let result = apply_tags(dir.path(), &report, false);
        assert_eq!(result.failures.len(), 1, "{changed:?}");
        assert!(result.applied.is_empty(), "{changed:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), changed);
    }
}

#[test]
fn apply_updates_a_late_step_and_preserves_text_appended_after_scan() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    let steps = "      - run: echo preparing\n".repeat(200);
    let scanned = format!("jobs:\n  build:\n    steps:\n{steps}      - uses: org/tools@v4.1.0\n");
    let report = workflow_report(path, &scanned, tag_bump());
    let appended = "      - run: echo org/tools@v4.1.0\n";
    fs::write(&file, format!("{scanned}{appended}")).unwrap();

    let result = apply_tags(dir.path(), &report, false);
    assert!(result.failures.is_empty());
    assert_eq!(result.applied.len(), 1);
    assert_eq!(result.applied[0].line, 204);
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        scanned.replace("v4.1.0", "v4.2.0") + appended
    );
}

#[test]
fn apply_preserves_each_line_ending_and_missing_final_newline() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    let mixed = concat!(
        "jobs:\r\n  build:\n    steps:\r\n",
        "      - uses: 'actions/checkout@v4.1.0' # v4.1.0  \r\n",
        "      - run: echo unchanged\n",
        "      - uses: actions/cache@v4.1.0\n",
        "      - uses: \"actions/checkout@v4.1.0\"",
    );
    for content in [WORKFLOW.replace('\n', "\r\n"), mixed.to_string()] {
        fs::write(&file, &content).unwrap();
        let report = workflow_report(path, &content, tag_bump());
        let result = apply_tags(dir.path(), &report, false);
        assert!(result.failures.is_empty());
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            content.replace("v4.1.0", "v4.2.0")
        );
    }
}

#[cfg(unix)]
#[test]
fn apply_preserves_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    fs::write(&file, WORKFLOW).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
    let report = workflow_report(path, WORKFLOW, tag_bump());
    let result = apply_tags(dir.path(), &report, false);
    assert_eq!(result.applied.len(), 1);
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn apply_refuses_an_inline_pin_moved_to_an_input_after_the_scan() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    let file = dir.path().join(path);
    let scanned = "jobs:\n  test:\n    steps: [{ uses: org/tool@v4.1.0 }] # keep note\n";
    let report = workflow_report(path, scanned, tag_bump());
    for changed in [
        scanned.replace(
            "{ uses: org/tool@v4.1.0 }",
            "{ uses: org/other@v4, with: { uses: org/tool@v4.1.0 } }",
        ),
        scanned.replace("keep note", "updated note"),
    ] {
        fs::write(&file, &changed).unwrap();
        let result = apply_tags(dir.path(), &report, false);
        assert_eq!(result.failures.len(), 1);
        assert!(result.applied.is_empty());
        assert_eq!(fs::read_to_string(&file).unwrap(), changed);
    }
}

#[test]
fn apply_leaves_existing_temp_files_alone() {
    let dir = TempDir::new().unwrap();
    let path = Path::new("ci.yml");
    fs::write(dir.path().join(path), WORKFLOW).unwrap();
    let existing = [0, 1].map(|i| {
        dir.path()
            .join(format!(".actioneer-{}-{i}.tmp", std::process::id()))
    });
    for file in &existing {
        fs::write(file, "unrelated").unwrap();
    }
    let report = workflow_report(path, WORKFLOW, tag_bump());
    let result = apply_tags(dir.path(), &report, false);
    assert_eq!(result.applied.len(), 1);
    for file in existing {
        assert_eq!(fs::read_to_string(file).unwrap(), "unrelated");
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn apply_rejects_ambiguous_report_lines_only_in_the_affected_workflow() {
    let dir = TempDir::new().unwrap();
    let first = Path::new("a.yml");
    let second = Path::new("b.yml");
    for path in [first, second] {
        fs::write(dir.path().join(path), WORKFLOW).unwrap();
    }
    let mut report = workflow_report(first, WORKFLOW, tag_bump());
    let references = &mut report.workflows[0].references;
    let mut duplicate = references[0].clone();
    duplicate.planned = None;
    references.push(duplicate);
    report
        .workflows
        .extend(workflow_report(second, WORKFLOW, tag_bump()).workflows);

    let result = apply_tags(dir.path(), &report, false);
    assert_eq!(result.failures.len(), 1);
    assert_eq!(result.applied.len(), 1);
    assert_eq!(
        fs::read_to_string(dir.path().join(first)).unwrap(),
        WORKFLOW
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(second)).unwrap(),
        WORKFLOW.replace("v4.1.0", "v4.2.0")
    );
}
