//! GitHub API client with disk caching.
//!
//! Resolves `owner/repo@git_ref` to a commit SHA and lists releases and tags.
//! The scan layer uses the releases index to enrich resolved refs and enforce
//! release-age policy without a per-ref release request.
//!
//! # Cache policy
//!
//! | `offline` | `no_cache` | Behaviour |
//! |-----------|-----------|-----------|
//! | `false`   | `false`   | Use entries under one hour old. Fetch and cache on miss or expiry. |
//! | `true`    | `false`   | Read even expired entries. Return [`GitHubError::Offline`] on miss. |
//! | `false`   | `true`    | Network only; no cache reads or writes |
//!
//! # Usage
//!
//! ```rust,no_run
//! use actioneer::config::ActioneerConfig;
//! use actioneer::cache::cache_dir;
//! use actioneer::github::GitHubClient;
//!
//! let config = ActioneerConfig::default();
//! let resolved = GitHubClient::new(&config, cache_dir())
//!     .resolve_ref("actions", "checkout", "v4")?;
//! println!("{}", resolved.sha);
//! # Ok::<(), actioneer::github::GitHubError>(())
//! ```

mod cache;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use std::{fmt, io};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::cache::CacheDir;
use crate::config::ActioneerConfig;

pub use cache::CacheEntry;

/// The kind of git reference that was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum RefKind {
    /// A version tag (e.g. `v4`, `v1.2.3`).
    Tag,
    /// A branch name (e.g. `main`, `feature/foo`).
    Branch,
    /// A full commit SHA or a short SHA that GitHub expanded.
    Sha,
}

impl RefKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tag => "tag",
            Self::Branch => "branch",
            Self::Sha => "sha",
        }
    }

    fn namespace(self) -> &'static str {
        match self {
            Self::Tag => "tags",
            Self::Branch => "heads",
            Self::Sha => "commits",
        }
    }
}

impl fmt::Display for RefKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A GitHub release entry used for update planning.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Release {
    /// Git tag attached to the release.
    pub tag_name: String,
    /// RFC 3339 publication timestamp returned by GitHub.
    pub published_at: String,
    /// Whether GitHub marks this as a prerelease.
    pub prerelease: bool,
}

/// Cached list of releases for a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasesIndex {
    /// Published releases in GitHub response order, normally newest first.
    pub releases: Vec<Release>,
    /// Unix timestamp in seconds when the index was cached.
    pub fetched_at: u64,
}

/// A resolved git reference.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ResolvedRef {
    /// Full 40-character commit SHA.
    pub sha: String,
    /// How the input ref was classified.
    pub ref_kind: RefKind,
    /// ISO 8601 publication timestamp from the GitHub Releases API, if available.
    ///
    /// `None` when the ref is a branch, a direct SHA, or the tag has no GitHub
    /// Release entry.
    pub published_at: Option<String>,
}

/// Errors produced by the GitHub client.
#[derive(Debug)]
pub enum GitHubError {
    /// Offline mode is active and there is no cached entry for this request.
    Offline,
    /// The server returned an unexpected HTTP status.
    Http {
        /// HTTP status code.
        status: u16,
        /// Brief description (may be empty).
        message: String,
    },
    /// GitHub API rate limit exceeded (HTTP 403 or 429).
    RateLimited,
    /// The requested ref does not exist on GitHub (HTTP 404).
    NotFound {
        /// Repository owner used by the failed request.
        owner: String,
        /// Repository name used by the failed request.
        repo: String,
        /// Requested tag, branch, or short SHA. Empty for repository-level requests.
        git_ref: String,
    },
    /// Failed to read a cache entry from disk.
    CacheRead(io::Error),
    /// Failed to write a cache entry to disk.
    CacheWrite(io::Error),
    /// JSON (de)serialisation error.
    Json(serde_json::Error),
    /// Unsafe request path or invalid ref data from GitHub or the cache.
    InvalidData(&'static str),
    /// Low-level transport / TLS error from the HTTP client.
    Transport(String),
}

impl fmt::Display for GitHubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline => write!(f, "offline mode: no cached response available"),
            Self::Http { status, message } if message.is_empty() => {
                write!(f, "GitHub API error (HTTP {status})")
            }
            Self::Http { status, message } => {
                write!(f, "GitHub API error (HTTP {status}): {message}")
            }
            Self::RateLimited => write!(f, "GitHub API rate limit exceeded"),
            Self::NotFound {
                owner,
                repo,
                git_ref,
            } => write!(f, "{owner}/{repo}@{git_ref}: ref not found on GitHub"),
            Self::CacheRead(e) => write!(f, "cache read error: {e}"),
            Self::CacheWrite(e) => write!(f, "cache write error: {e}"),
            Self::Json(e) => write!(f, "JSON error: {e}"),
            Self::InvalidData(reason) => write!(f, "invalid GitHub data: {reason}"),
            Self::Transport(s) => write!(f, "transport error: {s}"),
        }
    }
}

impl std::error::Error for GitHubError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CacheRead(e) | Self::CacheWrite(e) => Some(e),
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for GitHubError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

/// Both `git/ref/{ref}` and `git/tags/{sha}` return a target object.
#[derive(Deserialize)]
struct GitRefResponse {
    object: GitRefObject,
}

#[derive(Deserialize)]
struct GitRefObject {
    sha: String,
    /// `"commit"` for lightweight tags and branches; `"tag"` for annotated tags.
    #[serde(rename = "type")]
    kind: String,
}

/// Commit returned by the commits API or embedded in a repository tag.
#[derive(Deserialize)]
struct CommitResponse {
    sha: String,
}

/// `GET /repos/{owner}/{repo}/releases` response (partial).
#[derive(Deserialize)]
struct ReleaseListItem {
    tag_name: String,
    published_at: Option<String>,
    prerelease: bool,
}

/// `GET /repos/{owner}/{repo}/tags` response (partial).
#[derive(Deserialize)]
struct TagListItem {
    name: String,
    commit: CommitResponse,
}

#[derive(Serialize, Deserialize)]
struct TagsIndex {
    tags: HashMap<String, String>,
    fetched_at: u64,
}

/// A paginated repository resource stored as one cache entry.
trait RepositoryIndex: Serialize + DeserializeOwned {
    const RESOURCE: &'static str;
    type Item: DeserializeOwned;

    fn fetched_at(&self) -> u64;
    fn from_items(items: Vec<Self::Item>) -> Result<Self, GitHubError>;

    fn validate_cached(&self) -> Result<(), GitHubError> {
        Ok(())
    }
}

impl RepositoryIndex for ReleasesIndex {
    const RESOURCE: &'static str = "releases";
    type Item = ReleaseListItem;

    fn fetched_at(&self) -> u64 {
        self.fetched_at
    }

    fn from_items(items: Vec<ReleaseListItem>) -> Result<Self, GitHubError> {
        let releases = items
            .into_iter()
            .filter_map(|item| {
                Some(Release {
                    tag_name: item.tag_name,
                    published_at: item.published_at?,
                    prerelease: item.prerelease,
                })
            })
            .collect();
        Ok(Self {
            releases,
            fetched_at: cache::now_secs(),
        })
    }
}

impl RepositoryIndex for TagsIndex {
    const RESOURCE: &'static str = "tags";
    type Item = TagListItem;

    fn fetched_at(&self) -> u64 {
        self.fetched_at
    }

    fn from_items(items: Vec<TagListItem>) -> Result<Self, GitHubError> {
        let mut tags = HashMap::with_capacity(items.len());
        for item in items {
            validate_sha(&item.commit.sha, None)?;
            tags.insert(item.name, item.commit.sha);
        }
        Ok(Self {
            tags,
            fetched_at: cache::now_secs(),
        })
    }

    fn validate_cached(&self) -> Result<(), GitHubError> {
        self.tags
            .values()
            .try_for_each(|sha| validate_sha(sha, None))
    }
}

#[derive(Clone)]
enum ApiEndpoint {
    GitHub(Arc<OnceLock<Option<String>>>),
    Custom(String),
}

impl ApiEndpoint {
    fn request_uri(&self, path: &str) -> Result<ureq::http::Uri, GitHubError> {
        let base_url = match self {
            Self::GitHub(_) => "https://api.github.com",
            Self::Custom(url) => url.as_str(),
        };
        let uri = format!("{base_url}{path}")
            .parse::<ureq::http::Uri>()
            .map_err(|_| GitHubError::InvalidData("invalid API URL"))?;
        // ureq converts URL credentials into a Basic authorization header.
        if uri
            .authority()
            .is_some_and(|auth| auth.as_str().contains('@'))
        {
            return Err(GitHubError::InvalidData(
                "credentials in the API URL are not allowed",
            ));
        }
        Ok(uri)
    }
}

/// A GitHub API client with configurable caching behaviour.
///
/// Construct via [`GitHubClient::new`]. The underlying HTTP agent pools
/// connections across calls and can be cheaply cloned.
///
/// The first request to `https://api.github.com` looks for `GITHUB_TOKEN`,
/// then tries `gh auth token`. Clones share the result, even if neither source
/// provides a token. Custom endpoints never use GitHub credentials.
#[derive(Clone)]
pub struct GitHubClient {
    agent: ureq::Agent,
    offline: bool,
    cache: Option<CacheDir>,
    endpoint: ApiEndpoint,
    scan_rate_limit: Option<Arc<AtomicBool>>,
}

impl GitHubClient {
    /// Create a new client from `config` and an optional cache directory.
    ///
    /// See type-level docs for authentication resolution order.
    pub fn new(config: &ActioneerConfig, cache: Option<CacheDir>) -> Self {
        Self::build(
            config.offline,
            cache.filter(|_| !config.no_cache),
            ApiEndpoint::GitHub(Arc::default()),
        )
    }

    /// Use a fixture server without GitHub credentials, environment proxies, or redirects.
    /// The base URL can have a trailing slash.
    pub fn with_base_url(self, url: impl Into<String>) -> Self {
        Self::build(
            self.offline,
            self.cache,
            ApiEndpoint::Custom(url.into().trim_end_matches('/').to_owned()),
        )
    }

    fn build(offline: bool, cache: Option<CacheDir>, endpoint: ApiEndpoint) -> Self {
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false);
        if matches!(endpoint, ApiEndpoint::Custom(_)) {
            config = config.proxy(None).max_redirects(0);
        }
        Self {
            agent: config.build().into(),
            offline,
            cache,
            endpoint,
            scan_rate_limit: None,
        }
    }

    /// Stop new requests on all workers after a 403 or 429, but allow a later scan to retry.
    pub(crate) fn for_scan(&self) -> Self {
        Self {
            scan_rate_limit: Some(Arc::default()),
            ..self.clone()
        }
    }

    /// Resolve `git_ref` for `owner/repo` to a commit SHA.
    ///
    /// Full SHAs need no I/O. Short SHAs (7 to 39 hex digits) use the commits API.
    /// Tags and branches use the Git refs API, with one extra request for annotated
    /// tags. Offline tag lookups also try the cached [`Self::list_tags`] index.
    /// The scan layer adds release dates from [`Self::list_releases`].
    pub fn resolve_ref(
        &self,
        owner: &str,
        repo: &str,
        git_ref: &str,
    ) -> Result<ResolvedRef, GitHubError> {
        self.resolve_ref_with_tags(owner, repo, git_ref, None)
    }

    /// A tag index is a fallback. An individual cached ref always takes precedence.
    pub(crate) fn resolve_ref_with_tags(
        &self,
        owner: &str,
        repo: &str,
        git_ref: &str,
        tags: Option<&HashMap<String, String>>,
    ) -> Result<ResolvedRef, GitHubError> {
        validate_repository(owner, repo)?;
        let ref_kind = classify_ref(git_ref);
        if ref_kind == RefKind::Sha && git_ref.len() == 40 {
            return Ok(ResolvedRef {
                sha: git_ref.to_string(),
                ref_kind,
                published_at: None,
            });
        }

        if git_ref.contains(['\\', ':'])
            || git_ref
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(GitHubError::InvalidData("unsafe ref path"));
        }
        let prefix = (ref_kind == RefKind::Sha).then_some(git_ref);
        let path = self
            .cache
            .as_ref()
            .map(|cache| cache::ref_path(cache, owner, repo, ref_kind.namespace(), git_ref));
        if let Some(path) = &path
            && let Some(entry) = cache::read_entry::<CacheEntry>(path)?
            && cache::is_usable(entry.fetched_at, cache::now_secs(), self.offline)
        {
            if entry.ref_kind != ref_kind.as_str() {
                return Err(GitHubError::InvalidData(
                    "cached ref kind does not match the request",
                ));
            }
            validate_sha(&entry.sha, prefix)?;
            return Ok(ResolvedRef {
                sha: entry.sha,
                ref_kind,
                published_at: entry.published_at,
            });
        }

        if ref_kind == RefKind::Tag {
            let indexed = match tags {
                Some(tags) => tags.get(git_ref).cloned(),
                None if self.offline => self.list_tags(owner, repo)?.remove(git_ref),
                None => None,
            };
            if let Some(sha) = indexed {
                return Ok(ResolvedRef {
                    sha,
                    ref_kind,
                    published_at: None,
                });
            }
        }
        if self.offline {
            return Err(GitHubError::Offline);
        }

        let sha = self.api_resolve_sha(owner, repo, git_ref, ref_kind)?;
        validate_sha(&sha, prefix)?;
        if let Some(path) = path {
            let entry = CacheEntry {
                sha: sha.clone(),
                ref_kind: ref_kind.to_string(),
                published_at: None,
                fetched_at: cache::now_secs(),
            };
            cache::write_entry(&path, &entry)?;
        }

        Ok(ResolvedRef {
            sha,
            ref_kind,
            published_at: None,
        })
    }

    /// List GitHub releases for `owner/repo`, newest first.
    ///
    /// Results are cached at `{cache}/github/{owner}/{repo}/releases/index.json`
    /// using the same offline/no_cache policy as [`Self::resolve_ref`].
    pub fn list_releases(&self, owner: &str, repo: &str) -> Result<Vec<Release>, GitHubError> {
        Ok(self.list_index::<ReleasesIndex>(owner, repo)?.releases)
    }

    /// Map repository tag names to full commit SHAs without per-tag requests.
    /// The cache stores the entire map in `tags/index.json`, separate from `refs/tags/`.
    pub fn list_tags(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<HashMap<String, String>, GitHubError> {
        Ok(self.list_index::<TagsIndex>(owner, repo)?.tags)
    }

    fn list_index<I: RepositoryIndex>(&self, owner: &str, repo: &str) -> Result<I, GitHubError> {
        const PAGE_SIZE: usize = 100;
        const MAX_PAGES: usize = 10;

        validate_repository(owner, repo)?;
        let resource = I::RESOURCE;
        let path = self
            .cache
            .as_ref()
            .map(|cache| cache::index_path(cache, owner, repo, resource));
        if let Some(path) = &path
            && let Some(index) = cache::read_entry::<I>(path)?
            && cache::is_usable(index.fetched_at(), cache::now_secs(), self.offline)
        {
            index.validate_cached()?;
            return Ok(index);
        }

        if self.offline {
            return Err(GitHubError::Offline);
        }

        let mut items = Vec::new();
        for page in 1..=MAX_PAGES {
            let url = format!("/repos/{owner}/{repo}/{resource}?per_page={PAGE_SIZE}&page={page}");
            let batch: Vec<I::Item> = self.get_json(&url, || GitHubError::NotFound {
                owner: owner.to_string(),
                repo: repo.to_string(),
                git_ref: String::new(),
            })?;
            let last_page = batch.len() < PAGE_SIZE;
            items.extend(batch);
            if last_page {
                break;
            }
        }

        let index = I::from_items(items)?;
        if let Some(path) = path {
            cache::write_entry(&path, &index)?;
        }
        Ok(index)
    }

    fn api_resolve_sha(
        &self,
        owner: &str,
        repo: &str,
        git_ref: &str,
        ref_kind: RefKind,
    ) -> Result<String, GitHubError> {
        let not_found = || GitHubError::NotFound {
            owner: owner.to_string(),
            repo: repo.to_string(),
            git_ref: git_ref.to_string(),
        };
        let repo_path = format!("/repos/{owner}/{repo}");
        if ref_kind == RefKind::Sha {
            let path = format!("{repo_path}/commits/{git_ref}");
            let commit: CommitResponse = self.get_json(&path, not_found)?;
            return Ok(commit.sha);
        }

        let path = format!(
            "{repo_path}/git/ref/{}/{}",
            ref_kind.namespace(),
            encode_ref_path(git_ref)
        );
        let mut resp: GitRefResponse = self.get_json(&path, not_found)?;
        if ref_kind == RefKind::Tag && resp.object.kind == "tag" {
            validate_sha(&resp.object.sha, None)?;
            let path = format!("{repo_path}/git/tags/{}", resp.object.sha);
            resp = self.get_json(&path, not_found)?;
        }
        if resp.object.kind != "commit" {
            return Err(GitHubError::InvalidData("expected a commit object"));
        }
        Ok(resp.object.sha)
    }

    /// Perform a `GET` request to an API path and deserialize the JSON response body.
    ///
    /// `not_found_err` is called to construct the error when the server responds
    /// with HTTP 404. Rate-limit responses (403/429) map to
    /// [`GitHubError::RateLimited`].
    fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        not_found_err: impl FnOnce() -> GitHubError,
    ) -> Result<T, GitHubError> {
        if self
            .scan_rate_limit
            .as_ref()
            .is_some_and(|limited| limited.load(Ordering::Relaxed))
        {
            return Err(GitHubError::RateLimited);
        }
        let mut req = self
            .agent
            .get(self.endpoint.request_uri(path)?)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", &format!("actioneer/{}", crate::VERSION))
            .header("X-GitHub-Api-Version", "2022-11-28");

        if let ApiEndpoint::GitHub(auth) = &self.endpoint
            && let Some(token) = auth.get_or_init(resolve_github_token)
        {
            req = req.header("Authorization", &format!("Bearer {token}"));
        }

        let mut resp = req
            .call()
            .map_err(|e| GitHubError::Transport(e.to_string()))?;
        match resp.status().as_u16() {
            200..=299 => resp.body_mut().read_json().map_err(map_body_error),
            404 => Err(not_found_err()),
            403 | 429 => {
                if let Some(limited) = &self.scan_rate_limit {
                    limited.store(true, Ordering::Relaxed);
                }
                Err(GitHubError::RateLimited)
            }
            status => Err(GitHubError::Http {
                status,
                message: String::new(),
            }),
        }
    }
}

/// Resolve a GitHub API token for authenticated requests.
///
/// 1. `GITHUB_TOKEN` env (preferred)
/// 2. `gh auth token` fallback
/// 3. `None` — caller proceeds without auth
pub fn resolve_github_token() -> Option<String> {
    github_token_from_env(|key| std::env::var(key).ok()).or_else(gh_auth_token)
}

fn github_token_from_env(env: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    let token = env("GITHUB_TOKEN")?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

/// Read a token from `gh auth token` when the GitHub CLI is available.
fn gh_auth_token() -> Option<String> {
    let output = std::process::Command::new("gh")
        .args(["auth", "token"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let token = String::from_utf8(output.stdout).ok()?;
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// Map a body-read [`ureq::Error`] to a [`GitHubError`].
fn map_body_error(e: ureq::Error) -> GitHubError {
    match e {
        ureq::Error::Json(je) => GitHubError::Json(je),
        e => GitHubError::Transport(e.to_string()),
    }
}

/// Escape literal URL delimiters in branch names, but keep slash-separated ref components.
fn encode_ref_path(git_ref: &str) -> String {
    use std::fmt::Write;
    let mut path = String::with_capacity(git_ref.len());
    for byte in git_ref.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            path.push(char::from(byte));
        } else {
            write!(path, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    path
}

/// Each name must be a single path component in both API URLs and the disk cache.
fn validate_repository(owner: &str, repo: &str) -> Result<(), GitHubError> {
    for name in [owner, repo] {
        if matches!(name, "" | "." | "..")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(GitHubError::InvalidData("unsafe owner or repository name"));
        }
    }
    Ok(())
}

fn validate_sha(sha: &str, prefix: Option<&str>) -> Result<(), GitHubError> {
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(GitHubError::InvalidData(
            "expected a 40-digit hexadecimal SHA",
        ));
    }
    if let Some(prefix) = prefix
        && !sha
            .get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    {
        return Err(GitHubError::InvalidData(
            "commit SHA does not match the requested prefix",
        ));
    }
    Ok(())
}

/// Mirror the pin classification in `engine/reference.rs`.
fn classify_ref(s: &str) -> RefKind {
    if (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        RefKind::Sha
    } else if s.starts_with('v') && s.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
        RefKind::Tag
    } else {
        RefKind::Branch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_classification_matches_engine_boundaries() {
        assert_eq!(classify_ref("abc123"), RefKind::Branch);
        assert_eq!(classify_ref("aBc1234"), RefKind::Sha);
        assert_eq!(classify_ref(&"f".repeat(39)), RefKind::Sha);
        assert_eq!(classify_ref(&"F".repeat(40)), RefKind::Sha);
        assert_eq!(classify_ref(&"f".repeat(41)), RefKind::Branch);
        assert_eq!(classify_ref("abc123g"), RefKind::Branch);
    }

    #[test]
    fn unsafe_paths_fail_before_cache_lookup() {
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        let client = GitHubClient::new(&config, None);
        for name in ["", ".", "..", "o/r", r"a\b", "%2e%2e", "x?y", "a:b", "#r"] {
            assert!(matches!(
                client.resolve_ref(name, "repo", "v1"),
                Err(GitHubError::InvalidData(_))
            ));
            assert!(matches!(
                client.list_releases("owner", name),
                Err(GitHubError::InvalidData(_))
            ));
            assert!(matches!(
                client.list_tags("owner", name),
                Err(GitHubError::InvalidData(_))
            ));
        }
        for git_ref in ["../main", r"..\main", "C:main"] {
            assert!(matches!(
                client.resolve_ref("o", "r", git_ref),
                Err(GitHubError::InvalidData(_))
            ));
        }
        assert!(matches!(
            client.resolve_ref("my-org", ".github_repo", "feature/foo"),
            Err(GitHubError::Offline)
        ));
    }

    #[test]
    fn offline_and_custom_clients_do_not_resolve_credentials() {
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        let client = GitHubClient::new(&config, None);
        assert!(matches!(
            client.list_releases("o", "r"),
            Err(GitHubError::Offline)
        ));
        assert!(matches!(&client.endpoint, ApiEndpoint::GitHub(token) if token.get().is_none()));

        let custom = client.with_base_url("http://127.0.0.1:8080/");
        assert_eq!(
            custom.endpoint.request_uri("/repos/o/r").unwrap(),
            "http://127.0.0.1:8080/repos/o/r"
        );
        let config = custom.agent.config();
        assert!(config.proxy().is_none());
        assert_eq!(config.max_redirects(), 0);
        assert!(config.timeouts().global.is_some());
    }

    #[test]
    fn custom_endpoint_rejects_embedded_credentials() {
        let endpoint = ApiEndpoint::Custom("http://user:token@127.0.0.1:8080".into());
        assert!(matches!(
            endpoint.request_uri("/repos/o/r"),
            Err(GitHubError::InvalidData(_))
        ));
    }

    #[test]
    fn resolve_github_token_reads_env() {
        let token = github_token_from_env(|key| {
            assert_eq!(key, "GITHUB_TOKEN");
            Some("ghp_from_env".into())
        });
        assert_eq!(token.as_deref(), Some("ghp_from_env"));
    }

    #[test]
    fn resolve_github_token_trims_env() {
        let token = github_token_from_env(|_| Some("  ghp_trimmed  \n".into()));
        assert_eq!(token.as_deref(), Some("ghp_trimmed"));
    }

    #[test]
    fn resolve_github_token_ignores_empty_env() {
        assert!(github_token_from_env(|_| Some("   ".into())).is_none());
    }
}
