# Scan pipeline — living specification

> **Version:** v0.2
> Shared analysis layer for `audit` and `update` commands.

## Overview

**Scan once, render many.** Both commands call `scan_workspace()` and receive the same
[`ScanReport`](../src/scan/types.rs). Audit surfaces `issues`; update surfaces `planned`.

```
repo root
    │
    ▼
resolve_workflow_paths()      → .github/workflows/* or explicit PATH args
    │
    ▼
parse_workflow()              → ActionReference (engine)
    │
    ▼
GitHubClient::resolve_ref()   → ResolvedRef (current pin)
GitHubClient::list_releases()   → candidate versions (update planner)
    │
    ▼
audit::evaluate()             → Vec<AuditIssue>
plan::propose()               → Option<PlannedChange>
    │
    ▼
ScanReport
    ├─► actioneer audit  (plain / json)
    └─► actioneer update (plain / json / tui) → optional apply() → ApplyReport
```

## Pin semantics

**Same SHA ≠ same pin.** `@v4`, `@v4.2.0`, and `@abc123… # v4.2.0` can resolve to the same
commit but represent different pinning intent. Audit and plan share helpers in `src/scan/pin.rs`:

- `classify_tag` / `version_baseline` — major-line (`v4`) vs full semver (`v4.2.0`) from the written pin
- `target_comment` / `would_change` compare the proposed pin and comment to the values on disk.

### Reusable workflow policy

Local reusable workflow calls such as `./.github/workflows/build.yml` are retained in the scan
report as secondary inventory rows with no audit finding. The scan does not fetch releases,
resolve a GitHub ref, require a SHA pin, or propose an update for them.

A job can call a remote workflow with `uses: owner/repo/.github/workflows/build.yml@v1`.
Actioneer audits and updates this pin under the same rules as an action in a step.
Apply preserves the workflow path, job inputs, and secrets. A reusable workflow path in a step is not an update target.

### GitHub API budget (per unique remote owner/repo)

| Call | When |
|------|------|
| `list_releases` | Once per repo (cached) |
| `resolve_ref` on current pin | Once per unique `uses:` ref (cached) |
| `resolve_ref` on comment tag | Once for SHA pins with full-semver comments |
| `resolve_ref` on plan target | Once when an update is proposed |
| `resolve_ref` during major-line infer | Only when `@v4` needs effective semver; newest releases first, stops on match |

The scanner shares each lookup result, including failures, across all files in one scan.
Repository names are case insensitive. Ref names are case sensitive.
`--no-cache` disables disk access for the cache but keeps this per-scan sharing.
See [GitHub cache policy](github.md#cache-policy) for online expiry and offline reads.

The scanner parses and orders stable release versions once per repository.
It uses the release index for publication dates, not a separate request per tag.
It does not request the release list for branches or for SHAs without a version baseline.
`--skip-branches` skips even the branch lookup.

For `@v4`, the planner first compares the pinned commit with the newest eligible release on that major line.
If the commits match, it can normalize the pin without a version bump.
Otherwise it resolves stable releases on that line from newest to oldest until it finds the commit.
If none match, the planner leaves the pin alone rather than assuming `v4.0.0` and risking a downgrade.

### SHA release provenance

Actioneer verifies only the release provenance stated by a SHA pin's full-semver comment. It does
not resolve every release tag or claim to prove that a commit is absent from all GitHub releases:

1. A full-semver comment whose tag resolves to the pinned SHA is verified and emits no provenance
   issue.
2. A full-semver comment whose tag resolves to a different SHA emits `ShaCommentMismatch`
   (`sha-comment-mismatch` in JSON), carrying `comment` and the full `expected_sha`. This issue does
   not block planning; if the comment names an official release from `list_releases`, the planner
   may re-pin to that exact release.
3. A full-semver comment that cannot be resolved in the active cache/network mode emits
   `ResolutionFailed` (`resolution-failed` in JSON). Its safe message identifies the comment tag
   and failure category without including raw HTTP bodies. The issue blocks planning.
4. A missing comment or a comment that is not full semver — including major-only, partial-version,
   and arbitrary text comments — emits `ShaProvenanceUnverifiable`
   (`sha-provenance-unverifiable` in JSON), carrying the pinned SHA. This does not claim the commit
   is unofficial, does not block ordinary planning, and does not trigger remediation by itself.

This contract adds at most one comment-tag resolution per SHA pin and preserves the no-bulk-resolve
API budget above.

## Module layout

| Path | Role |
|------|------|
| `src/discovery.rs` | Locate workflow files (default or explicit PATH) |
| `src/scan/mod.rs` | `scan_workspace` orchestration |
| `src/scan/types.rs` | `ScanReport`, `ReferenceReport`, `AuditIssue`, `PlannedChange` |
| `src/scan/pin.rs` | Shared pin classification and target comments |
| `src/scan/repository.rs` | Per-scan ref lookups and shared release lists |
| `src/scan/releases.rs` | Stable versions, publication dates, and eligible update targets |
| `src/scan/audit.rs` | Audit rules (pure) |
| `src/scan/plan.rs` | Update planner, major-line inference, and target SHA resolution |
| `src/scan/apply.rs` | Write planned changes to workflow files |
| `src/engine/uses_line.rs` | Parse and rebuild `uses:` source lines |

## Public API

```rust
pub fn scan_workspace(
    root: &Path,
    workflow_paths: &[PathBuf],  // empty = .github/workflows/
    config: &ActioneerConfig,
    client: &GitHubClient,
) -> Result<ScanReport, ScanError>
```

### CLI workflow targets

Put `PATH` arguments after the subcommand. Global flags can appear on either side of the subcommand.
Boolean flags take an optional value with `=`, so a flag never consumes the next workflow path.

| Invocation | Scans |
|------------|-------|
| `actioneer` | `root/.github/workflows/*.{yml,yaml}` |
| `actioneer testdata/workflows/advanced.yml` | that file |
| `actioneer testdata/workflows` | `*.{yml,yaml}` directly in that directory (flat) |
| `actioneer audit PATH` / `actioneer update PATH` | same semantics |

Paths are relative to cwd (`root`). Apply writes back using the same relative paths.

## Shared types

### `ReferenceReport`

One row per `uses:` reference:

| Field | Purpose |
|-------|---------|
| `resolved` | `LocatedReference` + `ResolvedRef` + `CommentMatch` |
| `issues` | Audit findings |
| `planned` | Proposed update, if any |

### Audit issues (v1)

| Issue | Blocks update? |
|-------|----------------|
| `MutableBranch` | No |
| `ShortSha` | No |
| `NotShaPinned` | No |
| `CommentMismatch` | No |
| `FloatingMajorPin` | No |
| `ShaProvenanceUnverifiable` (`sha-provenance-unverifiable`) | No (no remediation trigger) |
| `ShaCommentMismatch` (`sha-comment-mismatch`) | No (may re-pin to the commented release) |
| `UpdateBlockedByConfig` | No |
| `ReleaseTooYoung` | **Yes** |
| `SkippedBranch` | **Yes** |
| `SecondaryReference` | No (docker/local-action inventory; local reusable workflows emit no finding) |
| `ResolutionFailed` | **Yes** |

### Update planner

- Use `ActionReference::is_updatable()` to select actions and remote job-level workflow calls.
- Select the highest eligible stable `v`-prefixed version. Ignore prereleases and build metadata for version increases.
- For exact versions, `patch` keeps the same major and minor, `minor` keeps the major, and `major` allows any newer release.
- For major-line pins, stay on the written major even with `--update major`.
- Exclude releases younger than `min_release_age`. Never use a mismatched SHA comment as a baseline for a version increase.
- In SHA mode, convert an eligible current tag or verified short SHA even without a newer release.
- Skip plans that change neither the pin nor the comment.

### Apply

`scan::apply(root, report, targets, config, dry_run)` groups targets by file and indexes the scanned lines.
It rereads each file and makes sure that each target is still a `uses:` value in the same job.
The line number, value, and trimmed comment must match the scan. Duplicate claims on a line fail.
A dry run performs the same comparisons without writing any files.

SHA mode writes `@<sha> # <version>`. Tag mode writes `@<tag>` and updates a comment only if one exists.
Apply keeps indentation, quotes, trailing whitespace, line endings, the final newline state, and file permissions.
It writes a separate temporary file in the same directory and renames it over the original.
A stale target does not prevent other valid targets from applying. There is no rollback across files.

## Command wiring

| Command | Input | Output |
|---------|-------|--------|
| `audit` | `ScanReport` | Issues grouped by workflow (plain/json) |
| `update` | `ScanReport` | Planned changes (plain/json/tui) or apply report (`--apply`) |

`audit` exits with status 1 if it finds any issues. Discovery, read, parse, and rate-limit errors stop the scan.
Other lookup errors produce `ResolutionFailed` on the affected references.

For an incomplete scan, plain and JSON plans and `--dry-run` show known changes but exit with status 1.
The CLI writes the first failure and the unresolved count to stderr.
`--apply` refuses to write any files. The TUI shows the unresolved count and still permits explicit selection.
Pressing `Enter` on an update applies the selected rows immediately. Apply failures also cause status 1.

## Deferred

- Async parallel GitHub fetches
- Automatic retries after rate limits
