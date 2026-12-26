//! Integration tests for GitHub resolution, caching, and fixtures.

#[path = "support/github.rs"]
mod mock;

use actioneer::{
    cache::resolve_cache_dir_with,
    config::ActioneerConfig,
    github::{CacheEntry, GitHubClient, GitHubError, RefKind, ResolvedRef},
};
use mock::MockGitHub;
use tempfile::TempDir;

// --- Helpers ---

fn online_client(dir: &TempDir, server: &MockGitHub) -> GitHubClient {
    let cache = resolve_cache_dir_with(dir.path().to_str());
    GitHubClient::new(&Default::default(), cache).with_base_url(server.url())
}

/// Create a temp [`TempDir`] and a matching [`GitHubClient`] in offline mode.
///
/// The cache directory is pre-populated by the caller before the client is used.
fn offline_client(dir: &TempDir) -> GitHubClient {
    let config = ActioneerConfig {
        offline: true,
        no_cache: false,
        ..Default::default()
    };
    let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap()));
    GitHubClient::new(&config, cache)
}

/// Create a temp [`TempDir`] and a [`GitHubClient`] with no_cache=true.
fn no_cache_client() -> (TempDir, GitHubClient) {
    let dir = TempDir::new().unwrap();
    let config = ActioneerConfig {
        offline: false,
        no_cache: true,
        ..Default::default()
    };
    // Pass a cache dir so we can verify nothing is written.
    let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap()));
    (dir, GitHubClient::new(&config, cache))
}

/// Write a pre-built [`CacheEntry`] at the expected cache path for `owner/repo@ref`.
fn seed_cache(
    dir: &TempDir,
    owner: &str,
    repo: &str,
    kind: &str,
    git_ref: &str,
    entry: &CacheEntry,
) {
    use actioneer::cache::resolve_cache_dir_with;
    use std::fs;

    let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap())).unwrap();
    let encoded = git_ref.replace('/', "%2F");
    let path = cache
        .path()
        .join("github")
        .join(owner)
        .join(repo)
        .join("refs")
        .join(kind)
        .join(format!("{encoded}.json"));

    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, serde_json::to_vec_pretty(entry).unwrap()).unwrap();
}

// --- Cache hit ---

#[test]
fn cache_hit_tag_returns_cached_sha() {
    let dir = TempDir::new().unwrap();
    let entry = CacheEntry {
        sha: "a81bbbf8298c0fa03ea29cdc473d45769f953675".into(),
        ref_kind: "tag".into(),
        published_at: Some("2023-10-16T17:17:35Z".into()),
        fetched_at: 1_700_000_000,
    };
    seed_cache(&dir, "actions", "checkout", "tags", "v4", &entry);

    let client = offline_client(&dir);
    let resolved = client.resolve_ref("actions", "checkout", "v4").unwrap();

    assert_eq!(resolved.sha, "a81bbbf8298c0fa03ea29cdc473d45769f953675");
    assert_eq!(resolved.ref_kind, RefKind::Tag);
    assert_eq!(
        resolved.published_at.as_deref(),
        Some("2023-10-16T17:17:35Z")
    );
}

#[test]
fn cache_hit_branch_returns_cached_sha() {
    let dir = TempDir::new().unwrap();
    let entry = CacheEntry {
        sha: "b4ffde65f46336ab88eb53be808477a3936bae11".into(),
        ref_kind: "branch".into(),
        published_at: None,
        fetched_at: 1_700_000_000,
    };
    seed_cache(&dir, "actions", "checkout", "heads", "main", &entry);

    let client = offline_client(&dir);
    let resolved = client.resolve_ref("actions", "checkout", "main").unwrap();

    assert_eq!(resolved.sha, "b4ffde65f46336ab88eb53be808477a3936bae11");
    assert_eq!(resolved.ref_kind, RefKind::Branch);
    assert!(resolved.published_at.is_none());
}

#[test]
fn cache_hit_branch_with_slash_in_name() {
    let dir = TempDir::new().unwrap();
    let entry = CacheEntry {
        sha: "deadbeefdeadbeefdeadbeefdeadbeef12345678".into(),
        ref_kind: "branch".into(),
        published_at: None,
        fetched_at: 1_700_000_000,
    };
    seed_cache(
        &dir,
        "myorg",
        "myrepo",
        "heads",
        "feature/cool-thing",
        &entry,
    );

    let client = offline_client(&dir);
    let resolved = client
        .resolve_ref("myorg", "myrepo", "feature/cool-thing")
        .unwrap();

    assert_eq!(resolved.sha, "deadbeefdeadbeefdeadbeefdeadbeef12345678");
    assert_eq!(resolved.ref_kind, RefKind::Branch);
}

// --- Full SHA passthrough ---

#[test]
fn full_sha_returns_immediately_without_cache_or_network() {
    let dir = TempDir::new().unwrap();
    let sha = "a81bbbf8298c0fa03ea29cdc473d45769f953675";
    let client = offline_client(&dir);

    let resolved = client.resolve_ref("actions", "checkout", sha).unwrap();

    assert_eq!(resolved.sha, sha);
    assert_eq!(resolved.ref_kind, RefKind::Sha);
    assert!(resolved.published_at.is_none());
}

// --- Offline mode + cache miss ---

#[test]
fn offline_cache_miss_returns_error() {
    let dir = TempDir::new().unwrap();
    let client = offline_client(&dir);

    let err = client.resolve_ref("actions", "checkout", "v4").unwrap_err();

    assert!(
        matches!(err, GitHubError::Offline),
        "expected Offline, got: {err}"
    );
}

#[test]
fn offline_error_display() {
    let e = GitHubError::Offline;
    assert_eq!(e.to_string(), "offline mode: no cached response available");
}

// --- no_cache mode ---

#[test]
fn no_cache_mode_does_not_write_to_cache() {
    let (dir, client) = no_cache_client();
    let sha = "a81bbbf8298c0fa03ea29cdc473d45769f953675";

    // Full SHA passthrough - no network, no cache write.
    let _ = client.resolve_ref("actions", "checkout", sha).unwrap();

    let cache_root = dir.path().join("github");
    assert!(
        !cache_root.exists(),
        "no_cache mode must not write anything to cache"
    );
}

// --- Ref classification ---

#[test]
fn resolve_full_sha_is_ref_kind_sha() {
    let dir = TempDir::new().unwrap();
    let client = offline_client(&dir);
    let sha = "0".repeat(40);
    let r = client.resolve_ref("x", "y", &sha).unwrap();
    assert_eq!(r.ref_kind, RefKind::Sha);
}

// --- ResolvedRef + RefKind types ---

#[test]
fn ref_kind_display() {
    assert_eq!(RefKind::Tag.to_string(), "tag");
    assert_eq!(RefKind::Branch.to_string(), "branch");
    assert_eq!(RefKind::Sha.to_string(), "sha");
}

#[test]
fn resolved_ref_equality() {
    let a = ResolvedRef {
        sha: "a".repeat(40),
        ref_kind: RefKind::Tag,
        published_at: Some("2024-01-01T00:00:00Z".into()),
    };
    let b = a.clone();
    assert_eq!(a, b);
}

// --- CacheEntry helpers ---

#[test]
fn cache_entry_ref_kind_tag() {
    let e = CacheEntry {
        sha: "a".repeat(40),
        ref_kind: "tag".into(),
        published_at: None,
        fetched_at: 0,
    };
    assert_eq!(e.ref_kind(), RefKind::Tag);
}

#[test]
fn cache_entry_ref_kind_branch() {
    let e = CacheEntry {
        sha: "b".repeat(40),
        ref_kind: "branch".into(),
        published_at: None,
        fetched_at: 0,
    };
    assert_eq!(e.ref_kind(), RefKind::Branch);
}

#[test]
fn cache_entry_ref_kind_sha() {
    let e = CacheEntry {
        sha: "c".repeat(40),
        ref_kind: "sha".into(),
        published_at: None,
        fetched_at: 0,
    };
    assert_eq!(e.ref_kind(), RefKind::Sha);
}

// --- GitHubError display ---

#[test]
fn error_not_found_display() {
    let e = GitHubError::NotFound {
        owner: "actions".into(),
        repo: "checkout".into(),
        git_ref: "v99".into(),
    };
    assert_eq!(
        e.to_string(),
        "actions/checkout@v99: ref not found on GitHub"
    );
}

#[test]
fn error_rate_limited_display() {
    assert_eq!(
        GitHubError::RateLimited.to_string(),
        "GitHub API rate limit exceeded"
    );
}

#[test]
fn error_http_with_message_display() {
    let e = GitHubError::Http {
        status: 500,
        message: "internal server error".into(),
    };
    assert_eq!(
        e.to_string(),
        "GitHub API error (HTTP 500): internal server error"
    );
}

#[test]
fn error_http_without_message_display() {
    let e = GitHubError::Http {
        status: 503,
        message: String::new(),
    };
    assert_eq!(e.to_string(), "GitHub API error (HTTP 503)");
}

const LIGHTWEIGHT: &str = include_str!("../testdata/github/git_ref_tag_lightweight.json");
const ANNOTATED: &str = include_str!("../testdata/github/git_ref_tag_annotated.json");
const DEREF: &str = include_str!("../testdata/github/git_tag_annotated_deref.json");
const BRANCH: &str = include_str!("../testdata/github/git_ref_branch_main.json");
const RELEASES: &str = include_str!("../testdata/github/releases_checkout.json");

#[test]
fn real_http_client_resolves_lightweight_annotated_branch_and_abbreviated_pins() {
    let tag = "/repos/actions/checkout/git/ref/tags/v4";
    let annotated = "/repos/example/repo/git/ref/tags/v1.0.0";
    let deref = "/repos/example/repo/git/tags/aabbccdd11223344556677889900aabbccdd1122";
    let branch = "/repos/actions/checkout/git/ref/heads/main";
    let commit = "/repos/actions/checkout/commits/a81bbbf";
    let server = MockGitHub::serve(&[
        (tag, 200, LIGHTWEIGHT),
        (annotated, 200, ANNOTATED),
        (deref, 200, DEREF),
        (branch, 200, BRANCH),
        (
            commit,
            200,
            r#"{"sha":"a81bbbf8298c0fa03ea29cdc473d45769f953675"}"#,
        ),
    ]);
    let (dir, client) = no_cache_client();
    let client = client.with_base_url(format!("{}/", server.url()));
    let current = client.resolve_ref("actions", "checkout", "v4").unwrap();
    assert_eq!(current.sha, "a81bbbf8298c0fa03ea29cdc473d45769f953675");
    assert_eq!(current.ref_kind, RefKind::Tag);
    let short = client
        .resolve_ref("actions", "checkout", "a81bbbf")
        .unwrap();
    assert_eq!(short.sha, current.sha);
    assert_eq!(short.ref_kind, RefKind::Sha);
    let main = client.resolve_ref("actions", "checkout", "main").unwrap();
    assert_eq!(main.sha, "b4ffde65f46336ab88eb53be808477a3936bae11");
    assert_eq!(main.ref_kind, RefKind::Branch);
    let release = client.resolve_ref("example", "repo", "v1.0.0").unwrap();
    assert_eq!(release.sha, "deadbeefdeadbeefdeadbeefdeadbeef12345678");
    server.assert_requests(&[tag, annotated, deref, branch, commit]);
    assert!(!dir.path().join("github").exists());
}

#[test]
fn branch_names_have_distinct_request_paths_and_offline_cache_entries() {
    let dir = TempDir::new().unwrap();
    let paths = [
        "/repos/o/r/git/ref/heads/release/v1",
        "/repos/o/r/git/ref/heads/release%252Fv1",
        "/repos/o/r/git/ref/heads/fix/%E7%95%8C%2312",
    ];
    let server = MockGitHub::serve(&[
        (paths[0], 200, BRANCH),
        (paths[1], 200, LIGHTWEIGHT),
        (paths[2], 200, BRANCH),
    ]);
    let cache = resolve_cache_dir_with(dir.path().to_str());
    let online = GitHubClient::new(&Default::default(), cache).with_base_url(server.url());
    for client in [online, offline_client(&dir)] {
        let resolve = |pin| client.resolve_ref("o", "r", pin).unwrap().sha;
        assert_eq!(
            resolve("release/v1"),
            "b4ffde65f46336ab88eb53be808477a3936bae11"
        );
        assert_eq!(
            resolve("release%2Fv1"),
            "a81bbbf8298c0fa03ea29cdc473d45769f953675"
        );
        assert_eq!(
            resolve("fix/界#12"),
            "b4ffde65f46336ab88eb53be808477a3936bae11"
        );
    }
    server.assert_requests(&paths);
}

#[test]
fn http_errors_and_invalid_git_objects_cannot_be_cached_as_commit_pins() {
    let server = MockGitHub::serve(&[
        ("/repos/o/r/git/ref/tags/v1", 403, "private"),
        ("/repos/o/r/git/ref/tags/v2", 429, "private"),
        ("/repos/o/r/git/ref/tags/v3", 503, "private"),
        ("/repos/o/r/git/ref/tags/v4", 200, "not-json"),
        (
            "/repos/o/r/git/ref/tags/v5",
            200,
            r#"{"object":{"sha":"incomplete","type":"commit"}}"#,
        ),
        (
            "/repos/o/r/git/ref/tags/v6",
            200,
            &LIGHTWEIGHT.replace("\"commit\"", "\"tree\""),
        ),
        (
            "/repos/o/r/commits/1234567",
            200,
            r#"{"sha":"a81bbbf8298c0fa03ea29cdc473d45769f953675"}"#,
        ),
    ]);
    let dir = TempDir::new().unwrap();
    let cache = resolve_cache_dir_with(dir.path().to_str());
    let client = GitHubClient::new(&Default::default(), cache).with_base_url(server.url());
    let lookup = |pin| client.resolve_ref("o", "r", pin).unwrap_err();
    assert!(matches!(lookup("v1"), GitHubError::RateLimited));
    assert!(matches!(lookup("v2"), GitHubError::RateLimited));
    assert!(
        matches!(lookup("v3"), GitHubError::Http { status: 503, message } if message.is_empty())
    );
    assert!(matches!(lookup("v4"), GitHubError::Json(_)));
    for pin in ["v5", "v6", "1234567"] {
        assert!(
            matches!(lookup(pin), GitHubError::InvalidData(_)),
            "invalid pin: {pin}"
        );
    }
    assert!(matches!(lookup("v99"), GitHubError::NotFound { git_ref, .. } if git_ref == "v99"));
    assert!(!dir.path().join("github").exists());
}

#[test]
fn releases_use_raw_page_size_before_filtering_unpublished_entries() {
    let first = "/repos/o/r/releases?per_page=100&page=1";
    let second = "/repos/o/r/releases?per_page=100&page=2";
    let unpublished =
        serde_json::json!({"tag_name":"v5.0.0", "published_at":null, "prerelease":false});
    let page = serde_json::to_string(&vec![unpublished; 100]).unwrap();
    let server = MockGitHub::serve(&[(first, 200, &page), (second, 200, RELEASES)]);
    let client = GitHubClient::new(&Default::default(), None).with_base_url(server.url());
    let releases = client.list_releases("o", "r").unwrap();
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[1].tag_name, "v4.2.0");
    server.assert_requests(&[first, second]);
}

const FIRST_TAGS_PAGE: &str = "/repos/o/r/tags?per_page=100&page=1";
const SECOND_TAGS_PAGE: &str = "/repos/o/r/tags?per_page=100&page=2";
const TAGS: &str = r#"[
    {"name":"v2", "commit":{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}},
    {"name":"main", "commit":{"sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}}
]"#;

fn full_tag_page() -> String {
    let tags: Vec<_> = (1..=100)
        .map(|n| {
            serde_json::json!({
                "name": format!("v1.0.{n}"),
                "commit": {"sha": format!("{n:040x}")}
            })
        })
        .collect();
    serde_json::to_string(&tags).unwrap()
}

#[test]
fn list_tags_caches_pages_together_for_offline_tag_resolution() {
    let server = MockGitHub::serve(&[
        (FIRST_TAGS_PAGE, 200, &full_tag_page()),
        (SECOND_TAGS_PAGE, 200, TAGS),
    ]);
    let dir = TempDir::new().unwrap();
    let online = online_client(&dir, &server);
    let offline = offline_client(&dir).with_base_url(server.url());
    let tags = online.list_tags("o", "r").unwrap();
    assert_eq!(tags.len(), 102);
    assert_eq!(tags["v1.0.100"], format!("{:040x}", 100));
    assert_eq!(tags["v2"], "a".repeat(40));
    assert_eq!(tags["main"], "b".repeat(40));
    assert_eq!(online.list_tags("o", "r").unwrap(), tags);
    assert_eq!(offline.list_tags("o", "r").unwrap(), tags);

    let pin = offline.resolve_ref("o", "r", "v2").unwrap();
    assert_eq!(pin.sha, tags["v2"]);
    assert_eq!(pin.ref_kind, RefKind::Tag);
    assert_eq!(pin.published_at, None);
    for git_ref in ["v3", "main"] {
        assert!(matches!(
            offline.resolve_ref("o", "r", git_ref),
            Err(GitHubError::Offline)
        ));
    }
    assert!(dir.path().join("github/o/r/tags/index.json").is_file());
    assert!(!dir.path().join("github/o/r/refs").exists());
    server.assert_requests(&[FIRST_TAGS_PAGE, SECOND_TAGS_PAGE]);
}

#[test]
fn individual_tag_lookup_takes_precedence_over_the_tag_index() {
    let tag = "/repos/o/r/git/ref/tags/v2";
    let server = MockGitHub::serve(&[(FIRST_TAGS_PAGE, 200, TAGS), (tag, 200, LIGHTWEIGHT)]);
    let dir = TempDir::new().unwrap();
    let online = online_client(&dir, &server);
    let tags = online.list_tags("o", "r").unwrap();
    let pin = online.resolve_ref("o", "r", "v2").unwrap();
    assert_ne!(pin.sha, tags["v2"]);
    let offline = offline_client(&dir);
    assert_eq!(offline.resolve_ref("o", "r", "v2").unwrap(), pin);
    server.assert_requests(&[FIRST_TAGS_PAGE, tag]);
}

#[test]
fn failed_tag_refresh_preserves_the_expired_index_for_offline_use() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("github/o/r/tags/index.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = r#"{"tags":{"v1":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"fetched_at":1}"#;
    std::fs::write(&path, old).unwrap();
    let server = MockGitHub::serve(&[
        (FIRST_TAGS_PAGE, 200, &full_tag_page()),
        (SECOND_TAGS_PAGE, 429, "rate limited"),
    ]);
    let client = online_client(&dir, &server);
    assert!(matches!(
        client.list_tags("o", "r"),
        Err(GitHubError::RateLimited)
    ));
    let pin = offline_client(&dir).resolve_ref("o", "r", "v1").unwrap();
    assert_eq!(pin.sha, "a".repeat(40));
    assert_eq!(std::fs::read_to_string(path).unwrap(), old);
    server.assert_requests(&[FIRST_TAGS_PAGE, SECOND_TAGS_PAGE]);
}

#[test]
fn list_tags_rejects_invalid_network_and_cached_shas() {
    let bad = r#"[{"name":"v1","commit":{"sha":"abc1234"}}]"#;
    let server = MockGitHub::serve(&[(FIRST_TAGS_PAGE, 200, bad)]);
    let dir = TempDir::new().unwrap();
    let client = online_client(&dir, &server);
    assert!(matches!(
        client.list_tags("o", "r"),
        Err(GitHubError::InvalidData(_))
    ));
    let path = dir.path().join("github/o/r/tags/index.json");
    assert!(!path.exists());

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let invalid = serde_json::json!({"tags": {"v1": "z".repeat(40)}, "fetched_at": 1});
    std::fs::write(path, invalid.to_string()).unwrap();
    let offline = offline_client(&dir);
    assert!(matches!(
        offline.list_tags("o", "r"),
        Err(GitHubError::InvalidData(_))
    ));
    assert!(matches!(
        offline.resolve_ref("o", "r", "v1"),
        Err(GitHubError::InvalidData(_))
    ));
    server.assert_requests(&[FIRST_TAGS_PAGE]);
}

#[test]
fn list_tags_stops_after_ten_full_pages_and_respects_no_cache() {
    let paths: Vec<_> = (1..=10)
        .map(|n| format!("/repos/o/r/tags?per_page=100&page={n}"))
        .collect();
    let page = full_tag_page();
    let routes: Vec<_> = paths
        .iter()
        .map(|p| (p.as_str(), 200, page.as_str()))
        .collect();
    let server = MockGitHub::serve(&routes);
    let (dir, client) = no_cache_client();
    let path = dir.path().join("github/o/r/tags/index.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "unreadable JSON").unwrap();
    let client = client.with_base_url(server.url());
    let tags = client.list_tags("o", "r").unwrap();
    assert_eq!(tags.len(), 100);
    server.assert_requests(&paths.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "unreadable JSON");
}

#[test]
fn online_refreshes_expired_refs_and_releases_but_offline_reuses_them() {
    let dir = TempDir::new().unwrap();
    let old = CacheEntry {
        sha: "a".repeat(40),
        ref_kind: "tag".into(),
        published_at: None,
        fetched_at: 1,
    };
    seed_cache(&dir, "o", "r", "tags", "v4", &old);
    let releases = dir.path().join("github/o/r/releases");
    std::fs::create_dir_all(&releases).unwrap();
    std::fs::write(
        releases.join("index.json"),
        r#"{"releases":[],"fetched_at":1}"#,
    )
    .unwrap();
    let offline = offline_client(&dir);
    assert_eq!(offline.resolve_ref("o", "r", "v4").unwrap().sha, old.sha);
    assert!(offline.list_releases("o", "r").unwrap().is_empty());

    let tag = "/repos/o/r/git/ref/tags/v4";
    let index = "/repos/o/r/releases?per_page=100&page=1";
    // A failed refresh must neither serve stale data online nor destroy a usable offline copy.
    let failed = MockGitHub::serve(&[(tag, 503, "down"), (index, 503, "down")]);
    let refresh = GitHubClient::new(
        &Default::default(),
        resolve_cache_dir_with(dir.path().to_str()),
    )
    .with_base_url(failed.url());
    assert!(matches!(
        refresh.resolve_ref("o", "r", "v4"),
        Err(GitHubError::Http { status: 503, .. })
    ));
    assert!(matches!(
        refresh.list_releases("o", "r"),
        Err(GitHubError::Http { status: 503, .. })
    ));
    failed.assert_requests(&[tag, index]);
    assert_eq!(offline.resolve_ref("o", "r", "v4").unwrap().sha, old.sha);
    assert!(offline.list_releases("o", "r").unwrap().is_empty());

    let server = MockGitHub::serve(&[(tag, 200, LIGHTWEIGHT), (index, 200, RELEASES)]);
    let online = GitHubClient::new(
        &Default::default(),
        resolve_cache_dir_with(dir.path().to_str()),
    )
    .with_base_url(server.url());
    for client in [&online, &online, &offline] {
        assert_eq!(
            client.resolve_ref("o", "r", "v4").unwrap().sha,
            "a81bbbf8298c0fa03ea29cdc473d45769f953675"
        );
        assert_eq!(client.list_releases("o", "r").unwrap().len(), 2);
    }
    server.assert_requests(&[tag, index]);
}

// --- Releases list cache ---

#[test]
fn list_releases_offline_cache_hit() {
    use std::fs;

    let dir = TempDir::new().unwrap();
    let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap())).unwrap();
    let path = cache
        .path()
        .join("github")
        .join("actions")
        .join("checkout")
        .join("releases")
        .join("index.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();

    let index = actioneer::github::ReleasesIndex {
        releases: vec![actioneer::github::Release {
            tag_name: "v4.2.0".into(),
            published_at: "2021-06-01T00:00:00Z".into(),
            prerelease: false,
        }],
        fetched_at: 1_700_000_000,
    };
    fs::write(&path, serde_json::to_vec_pretty(&index).unwrap()).unwrap();

    let client = offline_client(&dir);
    let releases = client.list_releases("actions", "checkout").unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].tag_name, "v4.2.0");
}

// --- gh auth token (ignored unless gh is logged in) ---

#[test]
#[ignore = "requires gh cli logged in; run with --include-ignored"]
fn gh_auth_token_used_when_env_unset() {
    let gh_ok = std::process::Command::new("gh")
        .args(["auth", "status"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !gh_ok {
        eprintln!("skipping: gh not installed or not logged in");
        return;
    }

    // If GITHUB_TOKEN is set in the test runner env, this test cannot verify gh fallback.
    if std::env::var("GITHUB_TOKEN").is_ok_and(|t| !t.trim().is_empty()) {
        eprintln!("skipping: GITHUB_TOKEN is set in environment");
        return;
    }

    let token = actioneer::github::resolve_github_token();
    assert!(
        token.is_some(),
        "expected gh auth token when GITHUB_TOKEN unset and gh is logged in"
    );
}

// --- Live network test (ignored in CI) ---

#[test]
#[ignore = "requires live network access; run with --include-ignored"]
fn live_resolve_actions_checkout_v4() {
    let config = ActioneerConfig::default();
    let client = GitHubClient::new(&config, None);
    let resolved = client.resolve_ref("actions", "checkout", "v4").unwrap();
    assert_eq!(resolved.sha.len(), 40, "SHA must be 40 hex chars");
    assert!(
        resolved.sha.chars().all(|c| c.is_ascii_hexdigit()),
        "SHA must be hex"
    );
    assert_eq!(resolved.ref_kind, RefKind::Tag);
}
