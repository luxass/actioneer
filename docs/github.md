# GitHub Client - living specification

> **Version:** v0.2 (2026-06-30)
> This document tracks design decisions, assumptions, and open questions for the
> `actioneer::github` module. Update it when the design changes.

## Overview

The GitHub client resolves `owner/repo@ref` strings (produced by the engine
layer) to commit SHAs. It also lists repository releases and tags. The scan
layer uses the release index to enforce `min-release-age` and plan updates
without a separate release request for each reference.

```
ActioneerConfig { offline, no_cache, ... }
CacheDir (optional)
         │
         ▼
  GitHubClient::new(config, cache)
         │
         │  resolve_ref(owner, repo, git_ref)
         │
         ├─ Validate owner and repo
         ├─ Full SHA? ──────────────────► return immediately (no I/O)
         │
         ├─ Read cache (unless no_cache)
         │    fresh or offline? ────────► validate and return cached ref
         │
         ├─ Offline tag miss? ──────────► try tags/index.json
         ├─ Offline cache miss? ────────► GitHubError::Offline
         │
         ├─ Fetch from GitHub API
         │    GET /repos/{owner}/{repo}/commits/{short_sha}
         │    or  /repos/{owner}/{repo}/git/ref/tags/{tag}
         │    or  /repos/{owner}/{repo}/git/ref/heads/{branch}
         │    (annotated tag? dereference via /git/tags/{sha})
         │
         ├─ Validate the target and cache it (unless no_cache)
         │
         └── ResolvedRef { sha, ref_kind, published_at }

  list_releases(owner, repo)
         ├─ Validate owner and repo
         ├─ Read releases/index.json under the same cache policy
         ├─ Online miss or expiry? GET /repos/{owner}/{repo}/releases
         └── scan layer enriches matching ResolvedRef values

  list_tags(owner, repo)
         ├─ Validate owner and repo
         ├─ Read tags/index.json under the same cache policy
         ├─ Online miss or expiry? GET /repos/{owner}/{repo}/tags
         └── Return tag names and validated commit SHAs
```

## Module layout

| Path | Role |
|------|------|
| `src/github/mod.rs` | Public types: `GitHubClient`, `ResolvedRef`, `RefKind`, `GitHubError`; private: response types, HTTP helpers, resolution logic |
| `src/github/cache.rs` | `CacheEntry`, paths, freshness rules, and disk I/O for refs, releases, and tags |
| `testdata/github/` | JSON fixtures matching real GitHub API response shapes |
| `tests/github.rs` | Integration tests with a local HTTP server and a temporary cache. Live tests use `#[ignore]`. |

## Public API

```rust
// Construction
GitHubClient::new(config: &ActioneerConfig, cache: Option<CacheDir>) -> GitHubClient
GitHubClient::with_base_url(self, url: impl Into<String>) -> Self  // test helper

// Resolution
GitHubClient::resolve_ref(&self, owner: &str, repo: &str, git_ref: &str)
    -> Result<ResolvedRef, GitHubError>
GitHubClient::list_releases(&self, owner: &str, repo: &str)
    -> Result<Vec<Release>, GitHubError>
GitHubClient::list_tags(&self, owner: &str, repo: &str)
    -> Result<HashMap<String, String>, GitHubError>

// Types
pub struct ResolvedRef { pub sha: String, pub ref_kind: RefKind, pub published_at: Option<String> }
pub enum RefKind { Tag, Branch, Sha }
pub enum GitHubError { Offline, Http, RateLimited, NotFound, CacheRead, CacheWrite, Json, InvalidData(&'static str), Transport }
pub struct CacheEntry { pub sha, pub ref_kind, pub published_at, pub fetched_at }
```

`resolve_ref`, `list_releases`, and `list_tags` require nonempty owner and
repository names. Each name can contain only ASCII letters, digits, `-`, `_`,
and `.`. Neither name can be `.` or `..`. The client rejects unsafe names
before it builds a cache path or an API URL.

## Cache layout

```
<CacheDir>/github/
  <owner>/<repo>/
    refs/
      tags/<encoded_tag>.json
      heads/<encoded_branch>.json
      commits/<short_sha>.json
    releases/
      index.json
    tags/
      index.json
```

The client writes `<owner>` and `<repo>` in lowercase, because GitHub ignores letter case in these names.
The client encodes `/` as `%2F` and `%` as `%25` in the filename.
For example, `feature/foo` maps to `refs/heads/feature%2Ffoo.json`.
An API request keeps the slash but encodes characters such as `%` and `#`. The client rejects
backslashes and colons in refs. Each path component must be nonempty and
cannot be `.` or `..`.

### CacheEntry JSON format

```json
{
  "sha": "a81bbbf8298c0fa03ea29cdc473d45769f953675",
  "ref_kind": "tag",
  "published_at": "2023-10-16T17:17:35Z",
  "fetched_at": 1697480255
}
```

| Field | Type | Notes |
|-------|------|-------|
| `sha` | `string` | Full 40-char commit SHA |
| `ref_kind` | `"tag"` \| `"branch"` \| `"sha"` | How the ref was classified when fetched |
| `published_at` | `string \| null` | ISO 8601 from GitHub Releases API |
| `fetched_at` | `u64` | Unix timestamp in seconds when the client fetched the data |

The release index stores `releases` and `fetched_at`. The tag index stores
`tags`, a map from tag names to full commit SHAs, and `fetched_at`.
The client writes one file per index, not one file per listed tag.

For each cache write, the client creates a temporary file in the same
directory with exclusive access.
After it writes the JSON, it renames the file to the destination.
If the write or rename fails, it removes its own temporary file.

## Cache policy

The same policy applies to individual refs and both repository indexes.
Full SHAs never need the cache or the network.

| Mode | Behavior |
|------|----------|
| Default | Use entries less than one hour old. Fetch and cache on a miss or expiry. |
| `--offline` | Read entries of any age. Return `GitHubError::Offline` on a miss. Never write or make requests. |
| `--no-cache` | Skip all disk cache reads and writes. |
| Both flags | Configuration validation returns `ConfigError::Conflict`. |

The client measures age from `fetched_at`, not the file modification time or
`published_at`. An entry expires at exactly 3,600 seconds. Online mode also
refreshes entries with timestamps in the future. If a refresh fails, the
client returns the error and leaves the old file available for offline use.

Before using a cached ref, the client validates its kind and commit SHA.
It also validates every SHA in a cached tag index, even offline.
A malformed entry is an error, not a hit.

In offline mode, `resolve_ref` first looks for a tag in `refs/tags/`.
If the individual entry is missing, it looks up the exact name in `tags/index.json`.
A match returns `RefKind::Tag` with `published_at: None` and writes no files.
If the index or the name is missing, the client returns `GitHubError::Offline`.
A direct online `resolve_ref` call does not read the tag index. When the scanner already has a tag index,
it can use that map after it looks for an individual cached ref. This rule keeps the result independent of workflow order.
Branches and short SHAs never use the tag index.

## GitHub API endpoints

The client requires exactly 40 hexadecimal digits for each commit or tag SHA
it reads from the API or cache. It validates each result before it writes to disk.

### Expand a short SHA

```
GET /repos/{owner}/{repo}/commits/{short_sha}
```

The response contains a top-level `sha` field. The full SHA must start with the
requested 7 to 39 hexadecimal digits, regardless of letter case. The client
also requires this prefix on cache reads. Both short and full SHAs resolve to
`RefKind::Sha`.

### Resolve tag to commit SHA

```
GET /repos/{owner}/{repo}/git/ref/tags/{tag}
```

Response:
```json
{
  "object": {
    "sha": "a81bbbf8298c0fa03ea29cdc473d45769f953675",
    "type": "commit"
  }
}
```

A lightweight tag points to a `commit`. For an annotated tag (`object.type == "tag"`),
the client validates the tag SHA before it uses that SHA in a second request:

```
GET /repos/{owner}/{repo}/git/tags/{object.sha}
```

Response:
```json
{ "object": { "sha": "deadbeefdeadbeefdeadbeefdeadbeef12345678", "type": "commit" } }
```

The second response must point directly to a `commit`. The client rejects
other object types, including nested tags. It caches the final commit SHA under
the original tag name.

### Resolve branch to commit SHA

```
GET /repos/{owner}/{repo}/git/ref/heads/{branch}
```

The response has the same shape as a lightweight tag. The client requires
`object.type == "commit"` and never follows a tag object for a branch.

### List repository releases

```
GET /repos/{owner}/{repo}/releases?per_page=100&page={page}
```

The client follows up to ten pages, ignores releases without `published_at`, and
caches the result at `releases/index.json`. The scan layer enriches a resolved
tag when its name matches an entry. `resolve_ref` does not make a separate
`releases/tags/{tag}` request.

### List repository tags

```
GET /repos/{owner}/{repo}/tags?per_page=100&page={page}
```

`list_tags` maps each `name` to its `commit.sha` without a separate request
for each tag. The response does not supply release dates. The client keeps
all tag names, regardless of the `resolve_ref` classification rules.

As for releases, the client starts at page 1 and stops after ten pages or a
page with fewer than 100 entries. It saves the map to `tags/index.json` only
after all requested pages succeed and all SHAs pass validation.

## Request headers

| Header | Value |
|--------|-------|
| `Accept` | `application/vnd.github+json` |
| `User-Agent` | `actioneer/<version>` |
| `X-GitHub-Api-Version` | `2022-11-28` |
| `Authorization` | `Bearer <token>` only for the default GitHub API when a token is available |

## Authentication

The first request to the default `https://api.github.com` endpoint triggers
token lookup. The client and its clones share the result, even if neither
source supplies a token. Construction, cache hits, offline use, and full SHA
resolution do not read `GITHUB_TOKEN` or run `gh`.

| Priority | Source |
|----------|--------|
| 1 | `GITHUB_TOKEN` if it contains more than whitespace |
| 2 | `gh auth token` if the GitHub CLI is available and the user is logged in |
| 3 | Proceed without authentication |

Without a token, requests still go out but are limited to **60 requests/hour**.
Authenticated requests get **5,000 requests/hour**.

Set `GITHUB_TOKEN` explicitly in CI. Locally, `gh auth login` is enough if the
CLI is on your `PATH`.

## Error handling

| Condition | Error variant |
|-----------|---------------|
| HTTP 404 | `NotFound { owner, repo, git_ref }` |
| HTTP 403 or 429 | `RateLimited` |
| Other non-success status, including a redirect from a custom endpoint | `Http { status, message: "" }` |
| Offline + cache miss | `Offline` |
| Disk read failure | `CacheRead(io::Error)` |
| Disk write failure | `CacheWrite(io::Error)` |
| JSON parse failure or missing required field | `Json(serde_json::Error)` |
| Unsafe path or API URL, invalid SHA or prefix, unexpected object type or cached ref kind | `InvalidData(&'static str)` |
| Transport, TLS, or timeout error | `Transport(String)` |

## HTTP client

The client uses a blocking [`ureq`](https://crates.io/crates/ureq) 3.x agent
with rustls. Clones share a connection pool. A scan runs up to four repository lookups at once.
A 403 or 429 stops new requests across that scan. In-flight requests can finish.
A later scan starts with a fresh rate-limit state. Each HTTP request has a 30-second
timeout from DNS lookup through the response body.

`with_base_url` accepts a base URL with or without a trailing slash. It disables
environment proxies and redirects so that requests stay on the fixture server.
The client rejects URLs with embedded credentials before it sends a request.
An override never looks up or sends a GitHub token, even if the original client
already has one.

## Assumptions and design decisions

### Ref classification heuristic

`resolve_ref` classifies the `git_ref` string using the same rule as
`engine/reference.rs`:
- 40 hexadecimal digits → `RefKind::Sha` (no I/O)
- 7 to 39 hexadecimal digits → `RefKind::Sha` (commits endpoint)
- Starts with `v` + ASCII digit → `RefKind::Tag`
- Anything else → `RefKind::Branch`

This means non-`v`-prefixed tags (e.g. `2.0`, `release-2024`) are queried as
branches, which will fail with HTTP 404 on the `heads/` endpoint. This is
consistent with the engine's `PinKind` heuristic. See OQ-1 below.

### Release date comes from the releases index

Tag `published_at` is taken from the cached `list_releases` index when the pin
tag matches a release name. `resolve_ref` no longer makes a separate
`releases/tags/{tag}` request per tag lookup.

### No cache directory

If `cache` is `None`, the client skips disk reads and writes. In offline mode,
only full SHAs resolve without a cache directory.

## Open questions

### OQ-1: Non-`v`-prefixed tags

Tags like `2.0`, `latest`, or `release-2024` are classified as `Branch` and
resolved against the `heads/` endpoint. This will 404 for most repos.

**Options:**
1. Try `tags/` if `heads/` returns 404 (two extra requests worst case).
2. Add a `RefKind::OtherTag` variant (requires engine coordination).
3. Accept the limitation; document it.

**Decision (2026-06-27):** Accept for v0.1. Only `v`-prefixed tags are supported.

### OQ-2: Cache lifetime

Decision (2026-06-30): Refresh refs and release lists after one hour online.
Keep expired entries available offline. See [Cache policy](#cache-policy).

### OQ-3: Pagination limits

Tag and branch ref lookups are single-item requests and do not need pagination.
Release and tag lists use the same limit of ten pages of 100 entries each.
The client stops early when a page contains fewer than 100 entries.
It counts entries before it filters unpublished releases or combines tag names.

### OQ-4: `skip_branches` config integration

`ActioneerConfig::skip_branches` is intended to skip branch-pinned refs in
audit/update. The GitHub client does not enforce this — it will resolve any ref
it receives. Filtering belongs in the audit/update command layer.

### OQ-5: Rate limit backoff

For HTTP 403 and 429, the client returns `RateLimited` immediately. It does not
retry the request or wait for `X-RateLimit-Reset`.

## Future hooks

- File discovery: A separate layer searches for workflow files.
- Cache management: Conditional requests and a manual `cache clear` command
  remain deferred.
- Rate limits: Automatic retries and backoff remain deferred.
