//! On-disk cache for GitHub API responses.
//!
//! Cache layout under [`CacheDir`]:
//!
//! ```text
//! <cache_dir>/github/
//!   <owner>/<repo>/
//!     refs/
//!       tags/<encoded_tag>.json
//!       heads/<encoded_branch>.json
//!       commits/<short_sha>.json
//!     releases/
//!       index.json
//!     tags/
//!       index.json
//! ```
//!
//! Branch names that contain `/` (e.g. `feature/foo`) are encoded as
//! `feature%2Ffoo` in the filename so that the file stays within the
//! `heads/` directory. Literal `%` characters become `%25` to avoid collisions.
//!
//! Ref files store a [`CacheEntry`]. Repository indexes store the release list
//! or the tag-to-commit map. Writes are performed atomically: JSON
//! is written to an exclusive sibling file, then renamed to the destination.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::atomic_write::write_atomic;
use crate::cache::CacheDir;

use super::{GitHubError, RefKind};

const CACHE_TTL_SECS: u64 = 60 * 60;

/// A single on-disk cache entry for a resolved GitHub ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    /// Full 40-character commit SHA.
    pub sha: String,
    /// How the ref was classified when it was fetched: `"tag"`, `"branch"`, or `"sha"`.
    pub ref_kind: String,
    /// ISO 8601 publication timestamp from the GitHub Releases API, or `null`.
    pub published_at: Option<String>,
    /// Unix timestamp (seconds) when this entry was written to the cache.
    pub fetched_at: u64,
}

impl CacheEntry {
    /// Reconstruct the [`RefKind`] from the stored string.
    pub fn ref_kind(&self) -> RefKind {
        match self.ref_kind.as_str() {
            "tag" => RefKind::Tag,
            "sha" => RefKind::Sha,
            _ => RefKind::Branch,
        }
    }
}

/// Compute the cache path for a resolved ref entry.
///
/// `kind` is `"tags"`, `"heads"`, or `"commits"`. The ref string is `/`-encoded so that
/// branch names with slashes remain within the `heads/` directory.
pub(super) fn ref_path(
    cache: &CacheDir,
    owner: &str,
    repo: &str,
    kind: &str,
    git_ref: &str,
) -> PathBuf {
    let encoded = encode_ref(git_ref);
    repository_dir(cache, owner, repo)
        .join("refs")
        .join(kind)
        .join(format!("{encoded}.json"))
}

/// Compute the cache path for a repository's release or tag index.
pub(super) fn index_path(cache: &CacheDir, owner: &str, repo: &str, resource: &str) -> PathBuf {
    repository_dir(cache, owner, repo)
        .join(resource)
        .join("index.json")
}

/// GitHub ignores letter case in repository names, so `Actions/Cache` and `actions/cache` share entries.
fn repository_dir(cache: &CacheDir, owner: &str, repo: &str) -> PathBuf {
    cache
        .path()
        .join("github")
        .join(owner.to_ascii_lowercase())
        .join(repo.to_ascii_lowercase())
}

/// Online reads require a timestamp within the past hour. Offline reads ignore age.
pub(super) fn is_usable(fetched_at: u64, now: u64, offline: bool) -> bool {
    offline
        || now
            .checked_sub(fetched_at)
            .is_some_and(|age| age < CACHE_TTL_SECS)
}

/// Read a ref or repository index. A missing file is a cache miss.
pub(super) fn read_entry<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, GitHubError> {
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(GitHubError::CacheRead(e)),
    };
    Ok(Some(serde_json::from_slice(&data)?))
}

/// Write a ref or repository index to `path` atomically.
/// Parent directories are created as needed.
pub(super) fn write_entry(path: &Path, entry: &impl Serialize) -> Result<(), GitHubError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(GitHubError::CacheWrite)?;
    }
    let json = serde_json::to_vec_pretty(entry)?;
    write_atomic(path, &json, None).map_err(GitHubError::CacheWrite)
}

/// Return the current Unix timestamp in seconds.
pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Encode a ref string for use as a file-system path component.
fn encode_ref(s: &str) -> String {
    s.replace('%', "%25").replace('/', "%2F")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_cache() -> (TempDir, CacheDir) {
        use crate::cache::resolve_cache_dir_with;
        let dir = TempDir::new().unwrap();
        let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap())).unwrap();
        (dir, cache)
    }

    #[test]
    fn a_repository_has_one_cache_directory_in_any_letter_case() {
        let (_dir, cache) = temp_cache();
        assert_eq!(
            index_path(&cache, "Actions", "Cache", "tags"),
            index_path(&cache, "actions", "cache", "tags")
        );
        assert_eq!(
            ref_path(&cache, "Actions", "Cache", "tags", "v4"),
            ref_path(&cache, "actions", "cache", "tags", "v4")
        );
    }

    #[test]
    fn online_cache_expires_at_exactly_one_hour() {
        let fetched_at = 1_700_000_000;
        assert!(is_usable(fetched_at, fetched_at, false));
        assert!(is_usable(fetched_at, fetched_at + 3_599, false));
        assert!(!is_usable(fetched_at, fetched_at + 3_600, false));
        assert!(!is_usable(fetched_at, fetched_at + 3_601, false));
        assert!(!is_usable(fetched_at, fetched_at - 1, false));
    }

    #[test]
    fn offline_cache_ignores_age() {
        assert!(is_usable(0, 3_600, true));
        assert!(is_usable(0, u64::MAX, true));
        assert!(is_usable(1, 0, true));
    }

    #[test]
    fn encode_simple_tag() {
        assert_eq!(encode_ref("v4"), "v4");
        assert_eq!(encode_ref("v1.2.3"), "v1.2.3");
    }

    #[test]
    fn encode_branch_with_slash() {
        assert_eq!(encode_ref("feature/foo"), "feature%2Ffoo");
        assert_eq!(encode_ref("feature%2Ffoo"), "feature%252Ffoo");
    }

    #[test]
    fn round_trip_entry() {
        let (_dir, cache) = temp_cache();
        let path = ref_path(&cache, "actions", "checkout", "tags", "v4");
        let entry = CacheEntry {
            sha: "a81bbbf8298c0fa03ea29cdc473d45769f953675".into(),
            ref_kind: "tag".into(),
            published_at: Some("2023-10-16T00:00:00Z".into()),
            fetched_at: 1_700_000_000,
        };
        write_entry(&path, &entry).unwrap();
        let loaded = read_entry::<CacheEntry>(&path).unwrap().unwrap();
        assert_eq!(loaded, entry);
    }

    #[test]
    fn offline_short_sha_requires_a_matching_cached_commit() {
        use crate::config::ActioneerConfig;
        use crate::github::GitHubClient;

        let (_dir, cache) = temp_cache();
        let path = ref_path(&cache, "o", "r", "commits", "ABC1234");
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        let client = GitHubClient::new(&config, Some(cache));
        let mut entry = CacheEntry {
            sha: format!("abc1234{}", "0".repeat(33)),
            ref_kind: "sha".into(),
            published_at: None,
            fetched_at: 0,
        };
        write_entry(&path, &entry).unwrap();
        let resolve = || client.resolve_ref("o", "r", "ABC1234");
        let resolved = resolve().unwrap();
        assert_eq!(resolved.sha, entry.sha);
        assert_eq!(resolved.ref_kind, RefKind::Sha);

        entry.ref_kind = "branch".into();
        write_entry(&path, &entry).unwrap();
        assert!(matches!(resolve(), Err(GitHubError::InvalidData(_))));

        entry.ref_kind = "sha".into();
        for sha in [
            "0".repeat(40),
            "abc1234".into(),
            format!("abc1234{}", "z".repeat(33)),
        ] {
            entry.sha = sha;
            write_entry(&path, &entry).unwrap();
            assert!(matches!(resolve(), Err(GitHubError::InvalidData(_))));
        }
    }

    #[test]
    fn read_missing_returns_none() {
        let (_dir, cache) = temp_cache();
        let path = ref_path(&cache, "no-owner", "no-repo", "tags", "nonexistent");
        assert!(read_entry::<CacheEntry>(&path).unwrap().is_none());
    }

    #[test]
    fn write_creates_parents() {
        let (_dir, cache) = temp_cache();
        let path = ref_path(&cache, "a", "b", "heads", "feature/deep/branch");
        let entry = CacheEntry {
            sha: "0".repeat(40),
            ref_kind: "branch".into(),
            published_at: None,
            fetched_at: 0,
        };
        write_entry(&path, &entry).unwrap();
        assert!(path.exists());
    }
}
