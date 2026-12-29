//! Workspace scan pipeline shared by audit and update commands.

mod apply;
mod audit;
mod display;
mod pin;
mod plan;
mod releases;
mod repository;
mod types;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::{fmt, io};

use indexmap::IndexMap;

use crate::config::ActioneerConfig;
use crate::discovery::{self, DiscoveryError};
use crate::engine::{
    ActionReference, AuditTier, ParseError, PinKind, ReferenceKind, WorkflowDocument,
    comment_matches_ref, parse_workflow,
};
use crate::github::{GitHubClient, GitHubError, RefKind, ResolvedRef};

use pin::{VersionPin, version_baseline, written_version_tag};
use repository::Repository;

pub use types::{
    AppliedChange, ApplyFailure, ApplyReport, ApplyTarget, AuditIssue, LocatedReference,
    PlanReason, PlannedChange, ReferenceReport, ResolvedReference, ScanReport, ScanStats,
    WorkflowReport,
};

pub(crate) use apply::rewrite_uses_line;
pub use apply::{all_planned_targets, apply};
pub(crate) use display::workflow_label;
pub use display::{plan_from_label, plan_to_label, truncate_label};

/// Errors during workspace scanning.
#[derive(Debug)]
pub enum ScanError {
    /// Workflow target discovery failed.
    Discovery(DiscoveryError),
    /// A workflow or apply target could not be read or written.
    Io(io::Error),
    /// A discovered workflow could not be parsed.
    Parse {
        /// Workflow path relative to the scan root.
        path: PathBuf,
        /// Parser error returned by the engine.
        error: ParseError,
    },
    /// A GitHub operation required for a complete scan failed.
    GitHub(GitHubError),
    /// An include pattern matched nothing in a repository-wide scan.
    UnmatchedInclude(String),
}

#[derive(Debug)]
pub(super) enum CommentTagResolution {
    NotApplicable,
    Resolved { tag: String, sha: String },
    Failed { message: String },
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discovery(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Parse { path, error } => write!(f, "{}: {error}", path.display()),
            Self::GitHub(e) => write!(f, "{e}"),
            Self::UnmatchedInclude(pattern) => {
                write!(f, "include pattern matches no reference: {pattern}")
            }
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Discovery(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::Parse { error, .. } => Some(error),
            Self::GitHub(e) => Some(e),
            Self::UnmatchedInclude(_) => None,
        }
    }
}

impl From<DiscoveryError> for ScanError {
    fn from(e: DiscoveryError) -> Self {
        Self::Discovery(e)
    }
}

impl From<io::Error> for ScanError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<GitHubError> for ScanError {
    fn from(e: GitHubError) -> Self {
        Self::GitHub(e)
    }
}

/// Discover workflows, resolve references, audit, and plan updates.
///
/// GitHub API calls per unique remote action:
/// - one `list_releases` per owner/repo, plus `list_tags` for tag-only repositories
/// - one `resolve_ref` per unique pin (cached)
/// - one `resolve_ref` per planned tag or proposed floating alias
/// - for SHA pins with semver comments: one `resolve_ref` for that comment tag
///
/// Paths in the returned report are relative to `root`. Passing no
/// `workflow_paths` discovers workflows, action manifests, and referenced local actions.
///
/// # Errors
///
/// Discovery, file reads, parsing, and GitHub rate limits abort the scan.
/// Other lookup failures become [`AuditIssue::ResolutionFailed`] on the
/// affected references. Independent repositories can still be inspected.
///
/// # Side effects
///
/// The function reads workflow files and may read or populate the GitHub cache
/// or perform network requests according to `config` and `client`. It does not
/// modify workflow files.
pub fn scan_workspace(
    root: &Path,
    workflow_paths: &[PathBuf],
    config: &ActioneerConfig,
    client: &GitHubClient,
) -> Result<ScanReport, ScanError> {
    scan_with_source_lines(root, workflow_paths, config, client, None)
}

/// The rich picker only needs the original lines of located references, not entire files.
pub(crate) type SourceLines = BTreeMap<PathBuf, BTreeMap<u32, String>>;

pub(crate) fn scan_with_source_lines(
    root: &Path,
    workflow_paths: &[PathBuf],
    config: &ActioneerConfig,
    client: &GitHubClient,
    sources: Option<&mut SourceLines>,
) -> Result<ScanReport, ScanError> {
    let documents = load_documents(root, workflow_paths, sources)?;
    // An include that matches nothing in the whole repository is a mistake, such as a misspelled name.
    if workflow_paths.is_empty()
        && let Some(unused) = config.include.iter().find(|selector| {
            let mut references = documents.values().flat_map(|d| &d.references);
            !references.any(|reference| selector.matches(reference))
        })
    {
        return Err(ScanError::UnmatchedInclude(unused.to_string()));
    }
    let found: usize = documents.values().map(|d| d.references.len()).sum();
    let mut workflows = Vec::with_capacity(documents.len());
    for (path, document) in documents {
        let references = document
            .references
            .into_iter()
            .filter(|reference| config.selects_reference(reference))
            .map(|reference| ReferenceReport::unresolved(&path, reference))
            .collect();
        workflows.push(WorkflowReport {
            path,
            name: document.name,
            references,
        });
    }

    resolve_repositories(&mut workflows, config, client)?;
    let mut stats = ScanStats {
        workflows: workflows.len(),
        ..Default::default()
    };
    for row in workflows.iter().flat_map(|workflow| &workflow.references) {
        stats.record(row);
    }
    stats.filtered = found - stats.references;
    Ok(ScanReport { workflows, stats })
}

impl ReferenceReport {
    fn unresolved(path: &Path, reference: ActionReference) -> Self {
        Self {
            resolved: ResolvedReference {
                comment_match: comment_matches_ref(&reference),
                located: LocatedReference {
                    workflow_path: path.to_owned(),
                    reference,
                },
                current: ResolvedRef {
                    sha: String::new(),
                    ref_kind: RefKind::Sha,
                    published_at: None,
                },
            },
            issues: Vec::new(),
            planned: None,
        }
    }
}

/// Group mutable rows rather than results: each repository has one owner and
/// network completion order cannot affect the order of the report.
fn resolve_repositories(
    workflows: &mut [WorkflowReport],
    config: &ActioneerConfig,
    client: &GitHubClient,
) -> Result<(), ScanError> {
    let mut groups = IndexMap::new();
    for row in workflows
        .iter_mut()
        .flat_map(|workflow| &mut workflow.references)
    {
        let reference = &row.resolved.located.reference;
        let skip = !is_primary(reference)
            || (config.skip_branches && reference.pin_kind == PinKind::Branch);
        if !skip
            && let (Some(owner), Some(repo), Some(git_ref)) =
                (&reference.owner, &reference.repo, &reference.git_ref)
            && !git_ref.is_empty()
        {
            let key = (owner.to_ascii_lowercase(), repo.to_ascii_lowercase());
            let (_, _, rows) = groups
                .entry(key)
                .or_insert_with(|| (owner.clone(), repo.clone(), Vec::new()));
            rows.push(row);
            continue;
        }
        row.issues = audit::evaluate(
            &row.resolved,
            &Default::default(),
            config,
            &CommentTagResolution::NotApplicable,
        );
        if !skip {
            row.issues.push(AuditIssue::ResolutionFailed {
                message: "missing repository or ref in uses: value".into(),
            });
        }
    }

    const MAX_WORKERS: usize = 4;
    let workers = if config.offline {
        1
    } else {
        groups.len().min(MAX_WORKERS)
    };
    let pending = Mutex::new(groups.into_values());
    let client = client.for_scan();
    let run = || -> Result<(), ScanError> {
        loop {
            let Some((owner, repo, rows)) = pending.lock().unwrap().next() else {
                return Ok(());
            };
            let mut source = Repository::new(&client, &owner, &repo);
            for row in rows {
                scan_reference(row, config, &mut source)?;
            }
        }
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers).map(|_| scope.spawn(run)).collect();
        run()?;
        for handle in handles {
            handle.join().unwrap()?;
        }
        Ok(())
    })
}

/// Follow local actions only for a repository-wide scan. Explicit targets are a write boundary.
fn load_documents(
    root: &Path,
    targets: &[PathBuf],
    mut sources: Option<&mut SourceLines>,
) -> Result<BTreeMap<PathBuf, WorkflowDocument>, ScanError> {
    let mut pending = discovery::resolve_workflow_paths(root, targets)?;
    let mut documents = BTreeMap::new();
    let canonical_root = if targets.is_empty() && !pending.is_empty() {
        Some(root.canonicalize()?)
    } else {
        None
    };
    while let Some(path) = pending.pop() {
        if documents.contains_key(&path) {
            continue;
        }
        let content = std::fs::read_to_string(root.join(&path))?;
        let document = parse_workflow(&content).map_err(|error| ScanError::Parse {
            path: path.clone(),
            error,
        })?;
        if let Some(root) = &canonical_root {
            for reference in &document.references {
                if reference.kind == ReferenceKind::LocalAction
                    && let Some(local) = discovery::local_action_manifest(root, &reference.raw)?
                {
                    pending.push(local);
                }
            }
        }
        if let Some(sources) = sources.as_deref_mut() {
            let lines: Vec<_> = content.lines().collect();
            let located = document.references.iter().filter_map(|reference| {
                let number = reference.line?;
                let line = lines.get(number as usize - 1)?;
                Some((number, (*line).to_owned()))
            });
            sources.insert(path.clone(), located.collect());
        }
        documents.insert(path, document);
    }
    Ok(documents)
}

fn is_primary(reference: &ActionReference) -> bool {
    reference.kind.audit_tier() == AuditTier::Primary && !reference.is_local_reusable_workflow()
}

impl ScanStats {
    fn record(&mut self, row: &ReferenceReport) {
        let reference = &row.resolved.located.reference;
        self.references += 1;
        if is_primary(reference) {
            self.primary += 1;
        } else {
            self.secondary += 1;
        }
        self.issues += row.issues.len();
        self.config_blocked += row
            .issues
            .iter()
            .filter(|issue| matches!(issue, AuditIssue::UpdateBlockedByConfig { .. }))
            .count();
        if row.planned.is_some() {
            self.planned += 1;
        } else if reference.is_updatable() && audit::blocks_update(&row.issues) {
            self.blocked += 1;
        }
    }
}

fn scan_reference(
    row: &mut ReferenceReport,
    config: &ActioneerConfig,
    source: &mut Repository<'_>,
) -> Result<(), ScanError> {
    let resolved = &mut row.resolved;
    let reference = &resolved.located.reference;
    let git_ref = reference
        .git_ref
        .as_deref()
        .expect("grouped rows have a ref");
    let mut failure = None;
    match source.resolve(git_ref) {
        Ok(current) => resolved.current = current,
        Err(error) => failure = Some(error.message()?),
    }
    let comment = resolve_comment_tag(reference, source)?;
    let empty = releases::ReleaseCatalog::default();
    let mut releases = None;
    if failure.is_none() && needs_releases(reference, &comment) {
        match source.releases(config.min_release_age) {
            Ok(list) => releases = Some(list),
            Err(error) => failure = Some(error.message()?),
        }
    }
    let releases = releases.as_deref().unwrap_or(&empty);
    let release_tag = match &comment {
        CommentTagResolution::Resolved { tag, sha }
            if sha.eq_ignore_ascii_case(&resolved.current.sha) =>
        {
            Some(tag)
        }
        _ if reference.pin_kind == PinKind::Tag => reference.git_ref.as_ref(),
        _ => None,
    };
    if let Some(tag) = release_tag
        && let Some(date) = releases.published_at(tag)
    {
        resolved.current.published_at = Some(date.clone());
    }
    let mut issues = audit::evaluate(resolved, releases, config, &comment);
    if let Some(message) = failure {
        issues.push(AuditIssue::ResolutionFailed { message });
    }
    row.planned = match plan::propose(resolved, releases, config, source, &issues) {
        Ok(Some(_)) if reference.line.is_none() => {
            issues.push(AuditIssue::ResolutionFailed {
                message: "cannot identify a unique source line for this update".into(),
            });
            None
        }
        Ok(change) => change,
        Err(error) => {
            issues.push(AuditIssue::ResolutionFailed {
                message: format!("update lookup failed for {}", error.message()?),
            });
            None
        }
    };
    row.issues = issues;
    Ok(())
}

fn needs_releases(reference: &ActionReference, comment: &CommentTagResolution) -> bool {
    match reference.pin_kind {
        PinKind::Tag => true,
        PinKind::FullSha | PinKind::ShortSha => {
            matches!(comment, CommentTagResolution::Resolved { .. })
                || matches!(version_baseline(reference), VersionPin::Floating(_))
        }
        _ => false,
    }
}

fn resolve_comment_tag(
    reference: &ActionReference,
    repository: &mut Repository<'_>,
) -> Result<CommentTagResolution, ScanError> {
    if matches!(reference.pin_kind, PinKind::FullSha | PinKind::ShortSha)
        && let Some(tag) = written_version_tag(reference)
        && matches!(version_baseline(reference), VersionPin::Exact(_))
    {
        return Ok(match repository.resolve(tag) {
            Ok(resolved) => CommentTagResolution::Resolved {
                tag: tag.to_owned(),
                sha: resolved.sha,
            },
            Err(error) => CommentTagResolution::Failed {
                message: error.message()?,
            },
        });
    }
    Ok(CommentTagResolution::NotApplicable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_lines_hold_the_scanned_line_of_each_located_reference() {
        let root = tempfile::tempdir().unwrap();
        let workflow = concat!(
            "jobs:\n  build:\n    steps:\n",
            "      - uses: ./local   # first\n",
            "\n",
            "      - run: |\n          uses: docker://not-a-step\n",
            "      - uses: 'docker://alpine:3'\n",
        );
        std::fs::write(root.path().join("ci.yml"), workflow).unwrap();
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        let client = GitHubClient::new(&config, None);
        let mut sources = SourceLines::new();
        let targets = [PathBuf::from("ci.yml")];
        scan_with_source_lines(root.path(), &targets, &config, &client, Some(&mut sources))
            .unwrap();
        let lines = &sources[Path::new("ci.yml")];
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[&4], "      - uses: ./local   # first");
        assert_eq!(lines[&8], "      - uses: 'docker://alpine:3'");
    }
}
