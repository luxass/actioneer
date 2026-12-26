//! Integration tests for workflow and action discovery and explicit targets.

use std::fs;
use std::path::PathBuf;

use actioneer::discovery::{DiscoveryError, discover_workflows, resolve_workflow_paths};
use tempfile::TempDir;

fn repo_with_files(paths: &[&str]) -> TempDir {
    let dir = TempDir::new().unwrap();
    for path in paths {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    dir
}

#[test]
fn discovers_yml_and_yaml_under_github_workflows() {
    let dir = TempDir::new().unwrap();
    let workflows = dir.path().join(".github/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("ci.yml"), "name: CI\n").unwrap();
    fs::write(workflows.join("release.yaml"), "name: Release\n").unwrap();
    fs::write(workflows.join("README.md"), "nope\n").unwrap();

    let found = discover_workflows(dir.path()).unwrap();
    assert_eq!(found.len(), 2);
    assert!(found[0].to_str().unwrap().ends_with("ci.yml"));
    assert!(found[1].to_str().unwrap().ends_with("release.yaml"));
}

#[test]
fn returns_empty_when_no_workflows_or_actions_exist() {
    let dir = TempDir::new().unwrap();
    let found = discover_workflows(dir.path()).unwrap();
    assert!(found.is_empty());
}

#[test]
fn discovers_only_action_manifests_without_a_workflows_directory() {
    let dir = repo_with_files(&[
        "action.yaml",
        "other.yml",
        ".github/actions/action.yml",
        ".github/actions/team/build/action.yaml",
        ".github/actions/team/build/config.yml",
        ".github/actions/team/actions.yaml",
        "tools/action.yml",
    ]);

    assert_eq!(
        discover_workflows(dir.path()).unwrap(),
        [
            ".github/actions/action.yml",
            ".github/actions/team/build/action.yaml",
            "action.yaml",
        ]
        .map(PathBuf::from)
    );
}

#[test]
fn default_discovery_sorts_manifests_with_flat_workflows() {
    let dir = repo_with_files(&[
        "action.yml",
        ".github/workflows/ci.yml",
        ".github/workflows/nested/ignored.yml",
        ".github/actions/setup/action.yml",
    ]);

    assert_eq!(
        resolve_workflow_paths(dir.path(), &[]).unwrap(),
        [
            ".github/actions/setup/action.yml",
            ".github/workflows/ci.yml",
            "action.yml",
        ]
        .map(PathBuf::from)
    );
}

#[cfg(unix)]
#[test]
fn default_discovery_skips_symlinked_directories() {
    use std::os::unix::fs::symlink;

    let dir = repo_with_files(&["tools/action.yml", ".github/actions/setup/action.yml"]);
    let github = dir.path().join(".github");
    symlink(dir.path().join("tools"), github.join("actions/link")).unwrap();
    symlink(dir.path().join("tools"), github.join("workflows")).unwrap();
    assert_eq!(
        discover_workflows(dir.path()).unwrap(),
        [PathBuf::from(".github/actions/setup/action.yml")]
    );

    fs::remove_dir_all(github.join("actions")).unwrap();
    symlink(dir.path().join("tools"), github.join("actions")).unwrap();
    assert!(discover_workflows(dir.path()).unwrap().is_empty());
}

#[test]
fn explicit_action_targets_stay_flat_scoped_and_deduplicated() {
    let dir = repo_with_files(&[
        "action.yaml",
        ".github/actions/config.yml",
        ".github/actions/setup/action.yml",
        "tools/build/action.yaml",
    ]);
    let targets = [
        "tools/build/action.yaml",
        ".github/actions",
        ".github/actions/config.yml",
    ]
    .map(PathBuf::from);
    assert_eq!(
        resolve_workflow_paths(dir.path(), &targets).unwrap(),
        [".github/actions/config.yml", "tools/build/action.yaml"].map(PathBuf::from)
    );
}

#[test]
fn resolve_single_workflow_file() {
    let dir = TempDir::new().unwrap();
    let workflows = dir.path().join("testdata/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("ci.yml"), "name: CI\n").unwrap();

    let found = resolve_workflow_paths(dir.path(), &[workflows.join("ci.yml")]).unwrap();
    assert_eq!(found, vec![PathBuf::from("testdata/workflows/ci.yml")]);
}

#[test]
fn resolve_flat_workflow_directory() {
    let dir = TempDir::new().unwrap();
    let workflows = dir.path().join("testdata/workflows");
    fs::create_dir_all(&workflows).unwrap();
    fs::write(workflows.join("a.yml"), "name: A\n").unwrap();
    fs::write(workflows.join("b.yaml"), "name: B\n").unwrap();
    fs::create_dir_all(workflows.join("nested")).unwrap();
    fs::write(workflows.join("nested/c.yml"), "name: C\n").unwrap();

    let found = resolve_workflow_paths(dir.path(), &[PathBuf::from("testdata/workflows")]).unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0], PathBuf::from("testdata/workflows/a.yml"));
    assert_eq!(found[1], PathBuf::from("testdata/workflows/b.yaml"));
}

#[test]
fn resolve_empty_directory_returns_no_files() {
    let dir = TempDir::new().unwrap();
    let workflows = dir.path().join("empty");
    fs::create_dir_all(&workflows).unwrap();

    let found = resolve_workflow_paths(dir.path(), &[PathBuf::from("empty")]).unwrap();
    assert!(found.is_empty());
}

#[test]
fn resolve_rejects_non_yaml_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("readme.md"), "nope\n").unwrap();

    let err = resolve_workflow_paths(dir.path(), &[PathBuf::from("readme.md")]).unwrap_err();
    assert!(matches!(err, DiscoveryError::NotWorkflowFile { .. }));
}

#[test]
fn resolve_rejects_missing_path() {
    let dir = TempDir::new().unwrap();
    let err = resolve_workflow_paths(dir.path(), &[PathBuf::from("missing.yml")]).unwrap_err();
    assert!(matches!(err, DiscoveryError::NotFound { .. }));
}
