//! Per-scan GitHub lookups shared by current pins, provenance checks and planning.

use std::collections::HashMap;
use std::rc::Rc;

use semver::Version;

use crate::config::RelativeDuration;
use crate::github::{GitHubClient, GitHubError, ResolvedRef};

use super::ScanError;
use super::releases::ReleaseCatalog;

/// Cache failures as well as successes for this scan, never across scans.
/// A rate limit applies to the whole client, not just the current repository.
#[derive(Clone, Debug)]
pub(super) enum LookupFailure {
    RateLimited,
    Failed(String),
}

impl LookupFailure {
    fn from_github(operation: &str, error: GitHubError) -> Self {
        let reason = match error {
            GitHubError::RateLimited => return Self::RateLimited,
            GitHubError::Offline => "offline cache miss",
            GitHubError::NotFound { .. } => "not found on GitHub",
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
            Self::Failed(message) => Ok(message),
        }
    }
}

pub(super) struct Repository<'a> {
    client: &'a GitHubClient,
    owner: String,
    repo: String,
    releases: Option<Result<Rc<ReleaseCatalog>, LookupFailure>>,
    refs: HashMap<String, Result<ResolvedRef, LookupFailure>>,
    // A commit can be tagged on more than one major line.
    pub(super) versions: HashMap<(u64, String), Option<Version>>,
}

impl<'a> Repository<'a> {
    pub(super) fn new(client: &'a GitHubClient, owner: &str, repo: &str) -> Self {
        Self {
            client,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            releases: None,
            refs: HashMap::new(),
            versions: HashMap::new(),
        }
    }

    pub(super) fn resolve(&mut self, git_ref: &str) -> Result<ResolvedRef, LookupFailure> {
        self.refs
            .entry(git_ref.to_owned())
            .or_insert_with(|| {
                self.client
                    .resolve_ref(&self.owner, &self.repo, git_ref)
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
                self.client
                    .list_releases(&self.owner, &self.repo)
                    .map(|items| Rc::new(ReleaseCatalog::new(items, min_age)))
                    .map_err(|error| LookupFailure::from_github("release list", error))
            })
            .clone()
    }
}
