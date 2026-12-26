//! Workflow and action manifest discovery.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const ACTION_MANIFESTS: [&str; 2] = ["action.yml", "action.yaml"];

/// Errors during workflow discovery.
#[derive(Debug)]
pub enum DiscoveryError {
    /// A directory or filesystem entry could not be read.
    Io(std::io::Error),
    /// An explicit target does not exist.
    NotFound {
        /// Target path as supplied by the caller.
        path: PathBuf,
    },
    /// An explicit file target is not YAML.
    NotWorkflowFile {
        /// Target path as supplied by the caller.
        path: PathBuf,
    },
    /// An explicit target exists but is neither a regular file nor directory.
    NotFileOrDirectory {
        /// Target path as supplied by the caller.
        path: PathBuf,
    },
}

impl std::fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "failed to discover workflows: {e}"),
            Self::NotFound { path } => write!(f, "workflow path not found: {}", path.display()),
            Self::NotWorkflowFile { path } => {
                write!(
                    f,
                    "not a workflow file (expected .yml or .yaml): {}",
                    path.display()
                )
            }
            Self::NotFileOrDirectory { path } => {
                write!(f, "not a file or directory: {}", path.display())
            }
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for DiscoveryError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Find flat `.github/workflows` YAML files and action manifests at the repository
/// root or anywhere under `.github/actions`. Do not follow symlink directories.
///
/// Returns paths relative to `root`, sorted and deduplicated.
pub fn discover_workflows(root: &Path) -> Result<Vec<PathBuf>, DiscoveryError> {
    let mut paths = BTreeSet::new();
    for name in ACTION_MANIFESTS {
        let manifest = root.join(name);
        if manifest.symlink_metadata().is_ok_and(|m| m.is_file()) {
            paths.insert(PathBuf::from(name));
        }
    }

    let github = root.join(".github");
    if is_non_symlink_dir(&github) {
        let workflows = github.join("workflows");
        if is_non_symlink_dir(&workflows) {
            collect_flat_yaml_files(root, &workflows, &mut paths)?;
        }
        let actions = github.join("actions");
        if is_non_symlink_dir(&actions) {
            collect_action_manifests(root, &actions, &mut paths)?;
        }
    }
    Ok(paths.into_iter().collect())
}

/// Resolve explicit workflow targets or fall back to the default repo layout.
///
/// - `targets` empty → [`discover_workflows`]
/// - file target → that file (must be `.yml` / `.yaml`)
/// - directory target → `*.{yml,yaml}` directly in that directory (flat, no recursion)
///
/// Returns paths relative to `root`, sorted and deduplicated.
pub fn resolve_workflow_paths(
    root: &Path,
    targets: &[PathBuf],
) -> Result<Vec<PathBuf>, DiscoveryError> {
    if targets.is_empty() {
        return discover_workflows(root);
    }

    let mut paths = BTreeSet::new();
    for target in targets {
        let absolute = if target.is_absolute() {
            target.clone()
        } else {
            root.join(target)
        };

        if !absolute.exists() {
            return Err(DiscoveryError::NotFound {
                path: target.clone(),
            });
        }

        if absolute.is_file() {
            if !is_yaml(&absolute) {
                return Err(DiscoveryError::NotWorkflowFile {
                    path: target.clone(),
                });
            }
            paths.insert(relative_to_root(root, &absolute));
        } else if absolute.is_dir() {
            collect_flat_yaml_files(root, &absolute, &mut paths)?;
        } else {
            return Err(DiscoveryError::NotFileOrDirectory {
                path: target.clone(),
            });
        }
    }

    Ok(paths.into_iter().collect())
}

/// Resolve a local action call relative to the canonical workspace root.
pub(crate) fn local_action_manifest(
    root: &Path,
    call: &str,
) -> Result<Option<PathBuf>, DiscoveryError> {
    if !call.starts_with("./") {
        return Ok(None);
    }
    let dir = root.join(call);
    for name in ACTION_MANIFESTS {
        let manifest = dir.join(name);
        if manifest.is_file() {
            let real = manifest.canonicalize()?;
            return Ok(real.strip_prefix(root).ok().map(Path::to_owned));
        }
    }
    Ok(None)
}

fn is_non_symlink_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn collect_action_manifests(
    root: &Path,
    dir: &Path,
    paths: &mut BTreeSet<PathBuf>,
) -> Result<(), DiscoveryError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect_action_manifests(root, &path, paths)?;
        } else if kind.is_file() && ACTION_MANIFESTS.iter().any(|name| path.ends_with(name)) {
            paths.insert(relative_to_root(root, &path));
        }
    }
    Ok(())
}

fn collect_flat_yaml_files(
    root: &Path,
    dir: &Path,
    paths: &mut BTreeSet<PathBuf>,
) -> Result<(), DiscoveryError> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && is_yaml(&path) {
            paths.insert(relative_to_root(root, &path));
        }
    }
    Ok(())
}

fn is_yaml(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext == "yml" || ext == "yaml")
}

fn relative_to_root(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}
