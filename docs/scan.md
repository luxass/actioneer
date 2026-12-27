# Scan pipeline — living specification

> **Version:** v0.2
> Shared analysis layer for `audit` and `update` commands.

## Overview

Both commands use the same workspace scan and [`ScanReport`](../src/scan/types.rs).
`audit` shows `issues`. `update` shows `planned` changes.
The rich picker also requests a copy of each located source line during the scan.
Moving the cursor does not read files or contact GitHub.

```
repo root
    │
    ▼
resolve_workflow_paths()      → workflow and action files or explicit PATH args
    │
    ▼
parse_workflow()              → ActionReference (engine)
    │
    ▼
GitHubClient::resolve_ref()   → ResolvedRef (current pin)
GitHubClient::list_releases() → published versions and dates
GitHubClient::list_tags()     → versions and commits for tag-only repositories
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

- `classify_tag` / `version_baseline` distinguish floating tags (`v4`, `v4.2`) and full versions (`v4.2.0`).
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
| `list_tags` | If the release list is empty and no positive release age applies |
| `resolve_ref` on current pin | Once per unique `uses:` ref (cached) |
| `resolve_ref` on comment tag | Once for SHA pins with full-semver comments |
| `resolve_ref` on plan target | Once per target version and, in auto mode, once per proposed floating tag |
| `resolve_ref` during major-line infer | Only when `@v4` needs effective semver; newest releases first, stops on match |

The scanner groups references by repository. Up to four workers resolve independent repositories online.
Offline scans use one worker. Results stay in path and document order, regardless of response order.
The scanner shares each lookup result, including failures, across all files in one scan.
Repository names are case insensitive. Ref names are case sensitive.
`--no-cache` disables disk access for the cache but keeps this per-scan sharing.
See [GitHub cache policy](github.md#cache-policy) for online expiry and offline reads.

The scanner parses and orders stable release versions once per repository.
It uses the release index for publication dates, not a separate request per tag.
Only a successful empty release list enables the tag fallback. A failed request never does.
The tag index supplies commit IDs without one request per tag. A usable individual ref takes precedence over that index.
A positive minimum age disables this fallback. A commit date cannot establish when someone published a tag.
It does not request the release list for branches or for SHAs without a version baseline.
`--skip-branches` skips even the branch lookup.

When expanding `@v4` to a full tag or SHA, the planner first compares the pinned commit with the newest eligible release on that major line.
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
   not block planning. If the comment names an eligible version in the active release or tag index,
   the planner can re-pin to that exact version.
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
    workflow_paths: &[PathBuf],  // empty = repository discovery
    config: &ActioneerConfig,
    client: &GitHubClient,
) -> Result<ScanReport, ScanError>
```

### CLI workflow targets

Put `PATH` arguments after the subcommand. Global flags can appear on either side of the subcommand.
Boolean flags take an optional value with `=`, so a flag never consumes the next workflow path.

| Invocation | Scans |
|------------|-------|
| `actioneer` | Flat `.github/workflows`, root `action.yml` or `action.yaml`, and manifests under `.github/actions` |
| `actioneer testdata/workflows/advanced.yml` | that file |
| `actioneer testdata/workflows` | `*.{yml,yaml}` directly in that directory (flat) |
| `actioneer audit PATH` / `actioneer update PATH` | same semantics |

Paths are relative to cwd (`root`). Apply writes back using the same relative paths.
Only repository discovery follows local calls. For `./tools/setup`, look for `tools/setup/action.yml`, then `action.yaml`.
Follow nested calls within the repository and visit each manifest once, even if calls form a cycle.
A local call itself is not a remote update target. Explicit file and directory arguments never expand this way.

### Action selectors

`--include PATTERN` and `--exclude PATTERN` each take one pattern. Collect repeated flags from both sides of `audit` or `update`.
Each flag replaces the corresponding string array in `.github/actioneer.toml` (`include` or `exclude`).
If the command omits a flag, keep that list from the file.

Match `owner/repo` against the repository and all its subpaths. Match `owner/repo/subpath` only against references with that subpath.
For example, `org/ci/.github/workflows/*.yml` selects remote workflow files, not local `PATH` arguments.
Owner and repository names ignore ASCII case. Subpaths are case sensitive. `*` matches zero or more characters within the owner, repository, or entire subpath.
The match covers the full name without `@ref`. Compare subpaths by component, so `save/` and `./save` match the pattern `save`.

Omit unused lists. Reject empty arrays, missing owners or repositories, and empty, `.` or `..` path components before scanning.
Each component accepts ASCII letters, digits, `-`, `_`, `.`, and `*`. An owner cannot start with `.`.

`scan_workspace` completes local action discovery before filtering references. Explicit paths still limit discovery and edits.
With no includes, start with all references. Otherwise, keep only references that match at least one include.
Then remove any reference that matches an exclusion. Local calls and Docker images never match a selector.

Count all scanned files, but build report rows only for selected references. Filter before grouping repositories or resolving pins.
A scan without `PATH` arguments returns `ScanError::UnmatchedInclude` if an include pattern matches no reference in the repository.
Make this comparison before applying exclusions. A scan of explicit paths skips it, because a pattern can apply to other files.
`ScanStats::filtered` counts the references left out. Plain audit and update output print it as `Filters skipped N reference(s).`
Skipped references cause no lookups, findings, or edits. Audit, plans, the TUI, and bulk apply use the same filtered report.

## Shared types

### `ReferenceReport`

One row per selected `uses:` reference:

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
- `compatible` keeps the major version from `v1` onward. For `v0.x.y` with nonzero `x`, it allows only patch updates.
  For `v0.0.y`, it allows pin conversion but no version increase. These limits also apply to a version inferred from a floating pin.
  In `auto` mode, a floating tag below `v1` stays on its written line. Audit reports newer blocked lines under the same policy.
- In `sha` and `tag` modes, expand `v4` within major 4 and `v4.1` within minor 4.1. Do not guess an unknown baseline.
  If the update level allows nothing newer, expand the pin to the release that it points to today.
- In `auto` mode, keep tags as tags and commit pins as full SHAs. A floating tag changes only when its written components change.
  For example, `--update minor` can move `v4.1` to `v4.2` but leaves `v4` alone. `--update major` can move `v4` to `v5`.
  Use the shorter tag only if it points to the selected commit and its own release meets the age and prerelease rules.
  A missing tag, an offline cache miss for the alias, or a different commit selects the exact version instead.
  A GitHub server error still blocks the update. If only a higher update level permits a new line, report `UpdateBlockedByConfig`.
- Exclude releases younger than `min_release_age`. Never use a mismatched SHA comment as a baseline for a version increase.
- In SHA mode, convert an eligible current tag or verified short SHA even without a newer release.
- Skip plans that change neither the pin nor the comment.

For a `semver-bump`, the JSON plan reports the largest version component that changed in `reason.level`.
For example, `v4.1.0` to `v4.2.1` is a minor update even with `--update major`.
When expanding a floating pin, compare the selected release with the release identified by the current commit.

### Apply

`scan::apply(root, report, targets, config, dry_run)` groups targets by file and indexes the scanned lines.
It rereads each file and makes sure that each target is still a `uses:` value in the same job.
The line number, value, and trimmed comment must match the scan. Duplicate claims on a line fail.
A dry run performs the same comparisons without writing any files.

The rich picker uses `rewrite_uses_line` to preview a change against the scanned line.
Apply uses the same function on the verified line from disk. It never writes the preview text directly.
For [single-line mappings](engine.md#line-tracking), edit only the direct `uses:` value.
Place a version comment after the closing `}` or `]` so it does not hide other fields or delimiters.

SHA mode writes `@<sha> # <version>`. Tag mode writes `@<tag>` and updates only a leading version in an existing comment.
Replace the value and comment spans in the original line. Keep any note after the version, including its spacing.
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

- Automatic retries after rate limits
