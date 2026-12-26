//! Per-scan GitHub lookups shared by current pins, provenance checks and planning.

use std::collections::HashMap;
use std::rc::Rc;

use semver::Version;

use crate::config::RelativeDuration;
use crate::github::{GitHubClient, GitHubError, ResolvedRef};

use super::ScanError;
use super::pin::VersionLine;
use super::releases::ReleaseCatalog;

/// Cache failures as well as successes for this scan, never across scans.
/// A rate limit applies to the whole client, not just the current repository.
#[derive(Clone, Debug)]
pub(super) enum LookupFailure {
    RateLimited,
    Unavailable(String),
    Failed(String),
}

impl LookupFailure {
    fn from_github(operation: &str, error: GitHubError) -> Self {
        let reason = match error {
            GitHubError::RateLimited => return Self::RateLimited,
            GitHubError::Offline => {
                return Self::Unavailable(format!("{operation}: offline cache miss"));
            }
            GitHubError::NotFound { .. } => {
                return Self::Unavailable(format!("{operation}: not found on GitHub"));
            }
            GitHubError::Http { .. } => "GitHub API request failed",
            GitHubError::CacheRead(_) => "cache read failed",
            GitHubError::CacheWrite(_) => "cache write failed",
            GitHubError::Json(_) | GitHubError::InvalidData(_) => {
                "invalid cached or GitHub response"
            }
            GitHubError::Transport(_) => "GitHub transport failed",
        };
        Self::Failed(format!("{operation}: {reason}"))
    }

    pub(super) fn message(self) -> Result<String, ScanError> {
        match self {
            Self::RateLimited => Err(GitHubError::RateLimited.into()),
            Self::Unavailable(message) | Self::Failed(message) => Ok(message),
        }
    }
}

pub(super) struct Repository<'a> {
    client: &'a GitHubClient,
    owner: String,
    repo: String,
    releases: Option<Result<Rc<ReleaseCatalog>, LookupFailure>>,
    tags: Option<HashMap<String, String>>,
    refs: HashMap<String, Result<ResolvedRef, LookupFailure>>,
    // A commit can be tagged on more than one version line.
    pub(super) versions: HashMap<(VersionLine, String), Option<Version>>,
}

impl<'a> Repository<'a> {
    pub(super) fn new(client: &'a GitHubClient, owner: &str, repo: &str) -> Self {
        Self {
            client,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            releases: None,
            tags: None,
            refs: HashMap::new(),
            versions: HashMap::new(),
        }
    }

    pub(super) fn resolve(&mut self, git_ref: &str) -> Result<ResolvedRef, LookupFailure> {
        self.refs
            .entry(git_ref.to_owned())
            .or_insert_with(|| {
                self.client
                    .resolve_ref_with_tags(&self.owner, &self.repo, git_ref, self.tags.as_ref())
                    .map_err(|error| LookupFailure::from_github(&format!("ref {git_ref:?}"), error))
            })
            .clone()
    }

    /// Share the release list without copying every tag and timestamp per row.
    pub(super) fn releases(
        &mut self,
        min_age: Option<RelativeDuration>,
    ) -> Result<Rc<ReleaseCatalog>, LookupFailure> {
        self.releases
            .get_or_insert_with(|| {
                let items = self
                    .client
                    .list_releases(&self.owner, &self.repo)
                    .map_err(|error| LookupFailure::from_github("release list", error))?;
                if !items.is_empty() || min_age.is_some_and(|age| age.amount > 0) {
                    return Ok(Rc::new(ReleaseCatalog::new(items, min_age)));
                }

                // Some maintainers publish Git tags but no GitHub releases. The
                // tags endpoint already includes each commit, but no release dates.
                let tags = self
                    .client
                    .list_tags(&self.owner, &self.repo)
                    .map_err(|error| LookupFailure::from_github("tag list", error))?;
                let catalog = ReleaseCatalog::from_tags(tags.keys());
                self.tags = Some(tags);
                Ok(Rc::new(catalog))
            })
            .clone()
    }
}
