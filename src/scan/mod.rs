//! Workspace scan pipeline shared by audit and update commands.

mod apply;
mod audit;
mod display;
mod pin;
mod plan;
mod releases;
mod repository;
mod types;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use crate::config::ActioneerConfig;
use crate::discovery::{self, DiscoveryError};
use crate::engine::{
    ActionReference, AuditTier, ParseError, PinKind, comment_matches_ref, parse_workflow,
};
use crate::github::{GitHubClient, GitHubError, RefKind, ResolvedRef};

use pin::{TagShape, classify_tag};
use repository::Repository;

pub use types::{
    AppliedChange, ApplyFailure, ApplyReport, ApplyTarget, AuditIssue, LocatedReference,
    PlanReason, PlannedChange, ReferenceReport, ResolvedReference, ScanReport, ScanStats,
    WorkflowReport,
};

pub use apply::{all_planned_targets, apply};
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
/// - one `list_releases` per owner/repo
/// - one `resolve_ref` per unique pin (cached)
/// - at most one `resolve_ref` for the planned target tag
/// - for SHA pins with semver comments: one `resolve_ref` for that comment tag
///
/// Paths in the returned report are relative to `root`. Passing no
/// `workflow_paths` discovers the flat `root/.github/workflows` directory.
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
    let paths = discovery::resolve_workflow_paths(root, workflow_paths)?;
    let mut workflows = Vec::new();
    let mut stats = ScanStats::default();

    let mut repositories = HashMap::new();
    for path in paths {
        let content = std::fs::read_to_string(root.join(&path))?;
        let document = parse_workflow(&content).map_err(|error| ScanError::Parse {
            path: path.clone(),
            error,
        })?;
        let mut references = Vec::with_capacity(document.references.len());
        for reference in document.references {
            let located = LocatedReference {
                workflow_path: path.clone(),
                reference,
            };
            let row = scan_reference(located, config, client, &mut repositories)?;
            stats.record(&row);
            references.push(row);
        }
        workflows.push(WorkflowReport {
            path,
            name: document.name,
            references,
        });
    }
    stats.workflows = workflows.len();
    Ok(ScanReport { workflows, stats })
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

fn scan_reference<'a>(
    located: LocatedReference,
    config: &ActioneerConfig,
    client: &'a GitHubClient,
    repositories: &mut HashMap<(String, String), Repository<'a>>,
) -> Result<ReferenceReport, ScanError> {
    let mut resolved = ResolvedReference {
        comment_match: comment_matches_ref(&located.reference),
        located,
        current: ResolvedRef {
            sha: String::new(),
            ref_kind: RefKind::Sha,
            published_at: None,
        },
    };
    let reference = &resolved.located.reference;
    let skip =
        !is_primary(reference) || (config.skip_branches && reference.pin_kind == PinKind::Branch);
    let coordinates = match (&reference.owner, &reference.repo, &reference.git_ref) {
        (Some(owner), Some(repo), Some(git_ref)) if !skip && !git_ref.is_empty() => {
            Some((owner, repo, git_ref))
        }
        _ => None,
    };
    let Some((owner, repo, git_ref)) = coordinates else {
        let mut issues = audit::evaluate(
            &resolved,
            &Default::default(),
            config,
            &CommentTagResolution::NotApplicable,
        );
        if !skip {
            issues.push(AuditIssue::ResolutionFailed {
                message: "missing repository or ref in uses: value".into(),
            });
        }
        return Ok(ReferenceReport {
            resolved,
            issues,
            planned: None,
        });
    };

    let key = (owner.to_ascii_lowercase(), repo.to_ascii_lowercase());
    let source = repositories
        .entry(key)
        .or_insert_with(|| Repository::new(client, owner, repo));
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
    let mut issues = audit::evaluate(&resolved, releases, config, &comment);
    if let Some(message) = failure {
        issues.push(AuditIssue::ResolutionFailed { message });
    }
    let planned = match plan::propose(&resolved, releases, config, source, &issues) {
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
    Ok(ReferenceReport {
        resolved,
        issues,
        planned,
    })
}

fn needs_releases(reference: &ActionReference, comment: &CommentTagResolution) -> bool {
    match reference.pin_kind {
        PinKind::Tag => true,
        PinKind::FullSha | PinKind::ShortSha => {
            matches!(comment, CommentTagResolution::Resolved { .. })
                || reference
                    .line_comment
                    .as_deref()
                    .is_some_and(|tag| matches!(classify_tag(tag), TagShape::MajorOnly(_)))
        }
        _ => false,
    }
}

fn resolve_comment_tag(
    reference: &ActionReference,
    repository: &mut Repository<'_>,
) -> Result<CommentTagResolution, ScanError> {
    if matches!(reference.pin_kind, PinKind::FullSha | PinKind::ShortSha)
        && let Some(tag) = reference.line_comment.as_ref()
        && matches!(classify_tag(tag), TagShape::FullSemver(_))
    {
        return Ok(match repository.resolve(tag) {
            Ok(resolved) => CommentTagResolution::Resolved {
                tag: tag.clone(),
                sha: resolved.sha,
            },
            Err(error) => CommentTagResolution::Failed {
                message: error.message()?,
            },
        });
    }
    Ok(CommentTagResolution::NotApplicable)
}
