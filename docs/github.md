# GitHub Client - living specification

[The GitHub client](../src/github/resolve.blood) resolves remote pins and lists releases and tags.
The scanner shares results across a workspace. The disk cache also works across
processes. Tests use a temporary cache, simulated services and GitHub response fixtures.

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
`tags` (a map of names to commit IDs) and `fetched_at`. For every cache write,
the client creates a temporary file in the same directory with exclusive access.
After it writes the JSON, it renames the file to the destination.
If the write or rename fails, it removes its own temporary file.

## Cache policy

The same policy applies to tags, branches, short SHAs, release lists and tag lists.
Full SHAs never need the cache or the network.

| Mode | Behavior |
|------|----------|
| Default | Use entries less than one hour old. Fetch and cache on a miss or expiry. |
| `--offline` | Read entries of any age. Report an offline cache miss if the entry is absent. Never write or make requests. |
| `--no-cache` | Skip all disk cache reads and writes. |
| Both flags | Actioneer rejects this combination. |

The client measures age from `fetched_at`, not the file modification time or
`published_at`. An entry expires at exactly 3,600 seconds. Online mode also
refreshes entries with timestamps in the future. If a refresh fails, the
client returns the error and leaves the old file available for offline use.

Before using a cached ref, the client validates its kind and commit SHA.
The same validation applies offline. A malformed entry is an error, not a hit.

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
`Sha`.

### Resolve tag to commit SHA

```
GET /repos/{owner}/{repo}/git/ref/tags/{tag}
```

Response:
```json
{
  "object": {
    "sha": "...",
    "type": "commit"   // or "tag" for annotated tags
  }
}
```

For annotated tags (`object.type == "tag"`), a second request dereferences the
tag object to the actual commit SHA:

```
GET /repos/{owner}/{repo}/git/tags/{object.sha}
```

Response:
```json
{ "object": { "sha": "...", "type": "commit" } }
```

### Resolve branch to commit SHA

```
GET /repos/{owner}/{repo}/git/ref/heads/{branch}
```

Same response shape as the tag endpoint. `object.type` is always `"commit"` for
branch refs.

### List repository releases

```
GET /repos/{owner}/{repo}/releases?per_page=100&page={page}
```

The client follows up to ten pages, ignores releases without `published_at`, and
caches the result at `releases/index.json`. The scan layer enriches a resolved
tag when its name matches an entry. `github_resolve_ref` does not make a separate
`releases/tags/{tag}` request.

### List repository tags

```
GET /repos/{owner}/{repo}/tags?per_page=100&page={page}
```

Only a successful empty release list and no positive age limit enable this fallback.
The client validates every commit ID before replacing the index. It reads at most
ten pages of 100 tags. A usable individual ref always takes precedence over the
index. Offline mode can use the cached index if an individual ref is missing.

## Request headers

| Header | Value |
|--------|-------|
| `Accept` | `application/vnd.github+json` |
| `User-Agent` | `actioneer/<version>` |
| `X-GitHub-Api-Version` | `2022-11-28` |
| `Authorization` | `Bearer <token>` when a token is resolved (see Authentication) |

## Authentication

The first request to GitHub triggers a token lookup. All workers in that scan
share the result, even if neither source supplied a token. Cache hits, offline
scans and requests to the test server do not trigger this lookup.

Actioneer tries these sources in order:

| Priority | Source |
|----------|--------|
| 1 | `GITHUB_TOKEN` environment variable (**always preferred** when set) |
| 2 | `gh auth token` (GitHub CLI, when installed and logged in) |
| 3 | No token — proceed unauthenticated |

Without a token, requests still go out but are limited to **60 requests/hour**.
Authenticated requests get **5,000 requests/hour**.

Set `GITHUB_TOKEN` explicitly in CI. Locally, `gh auth login` is enough if the
CLI is on your `PATH`.

## HTTP client and errors

Actioneer runs curl with HTTPS, a 30-second timeout and no redirects.
It sends the authorization header on stdin. The token stays out of command arguments.
Only a request to GitHub needs a token lookup. The HTTP tests use a loopback
server without authentication, redirects or proxy settings.

Up to four repositories can make requests concurrently. HTTP 403 or 429 stops
new requests for that scan. Other lookup failures block the affected
references. Error messages omit HTTP response bodies. See [the scan policy](scan.md#command-wiring)
for the effect on previews and writes.

## Classification and request limits

The client uses the same pin rules as [the engine](engine.md#pinkind).
It resolves full SHAs locally, expands short SHAs and treats non-`v` tags
as branch names. The scanner filters skipped branches before lookup.
It shares failures as well as successes across workflows.

Release pagination stops after a short page or ten pages. The client counts
all entries on each page before it filters unpublished releases. It does not
retry rate limits or guess a tag when a branch lookup fails.
