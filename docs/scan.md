# Scan pipeline — living specification

> **Version:** v0.2
> Shared analysis layer for `audit` and `update` commands.

## Overview

[The workspace scanner](../src/scan/workspace.blood) calls `load_documents` and groups references by repository.
Up to four workers resolve independent repositories online. Offline scans run sequentially.
Reports follow path and document order, regardless of response order. The result contains an audit report and update rows.
All output modes use this result. The terminal does not repeat the scan.

## Pin semantics

The same commit can appear as a floating tag, an exact tag or a SHA with a
version comment. The planner uses the written pin to choose the version range.
It compares both the pin and comment to avoid redundant edits.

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
| `github_list_releases` | Once per repository that needs release metadata |
| `github_list_tags` | If the release list is empty and no positive release age applies |
| Current pin | Once per distinct ref |
| SHA version comment | Once per exact version |
| Proposed update | Once per target version and, in auto mode, once per proposed alias |
| Floating version lookup | Newest releases on that line first, until the commit matches |

The scanner shares each lookup result, including failures, across all files in one scan.
Repository names are case insensitive. Ref names are case sensitive.
`--no-cache` disables disk access for the cache but keeps this per-scan sharing.
See [GitHub cache policy](github.md#cache-policy) for online expiry and offline reads.

The scanner parses and orders stable release versions once per repository.
It uses the release index for publication dates, not a separate request per tag.
A failed release lookup never triggers a tag lookup. The tag index provides commit IDs,
not release dates. A usable individual ref takes precedence over that index.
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

- `src/cli/`: load configuration and resolve workflow paths.
- `src/scan/workers.blood`: group references and resolve repositories with up to four workers.
- `src/scan/pin.blood`: distinguish floating tags, exact versions and non-version comments.
- `src/scan/scan.blood`: audit references and plan eligible updates.
- `src/scan/repository.blood`: share ref lookups and release lists across workflows.
- `src/scan/releases.blood` and `src/scan/plan.blood`: select eligible versions and resolve target pins.
- `src/scan/report.blood`: collect statistics and render plain text and JSON.
- `src/scan/apply.blood`: verify selected lines, parse the result and write each file atomically.

### CLI workflow targets

Put `PATH` arguments after the subcommand. Global flags can appear on either side of the subcommand.
Boolean flags take an optional value with `=`, so a flag never consumes the next workflow path.

| Invocation | Scans |
|------------|-------|
| `actioneer` | Flat `.github/workflows`, root action manifests and manifests under `.github/actions` |
| `actioneer testdata/workflows/advanced.yml` | that file |
| `actioneer testdata/workflows` | `*.{yml,yaml}` directly in that directory (flat) |
| `actioneer audit PATH` / `actioneer update PATH` | same semantics |

Paths are relative to the working directory. Apply writes back to the same paths.
Only default discovery follows local calls. For `./tools/setup`, it looks for
`tools/setup/action.yml`, then `action.yaml`. It follows calls within the repository
and visits each manifest once, even if calls form a cycle. Explicit targets never expand.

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

- Use `is_updatable(reference)` to select actions and remote job-level workflow calls.
- Select the highest eligible stable `v`-prefixed version. Ignore prereleases and build metadata for version increases.
- For exact versions, `patch` keeps the same major and minor, `minor` keeps the major, and `major` allows any newer release.
- In `sha` and `tag` modes, expand `v4` within major 4 and `v4.1` within minor 4.1. Never guess the current version.
- In `auto` mode, keep tags as tags and commit pins as full SHAs. `--update minor` can move `v4.1` to `v4.2` but leaves `v4` alone.
  Keep a floating tag only when it points to the chosen commit and meets the release policy.
  Use the exact version if the alias is missing, uncached offline, ineligible or points elsewhere. A server error blocks the update.
- Exclude releases younger than `min_release_age`. Never use a mismatched SHA comment as a baseline for a version increase.
- In SHA mode, convert an eligible current tag or verified short SHA even without a newer release.
- Skip plans that change neither the pin nor the comment.

### Apply

`apply_updates` groups targets by file and indexes the scanned lines.
It rereads each file and makes sure that each target is still a `uses:` value in the same job.
The line number, value, and trimmed comment must match the scan. Duplicate claims on a line fail.
A dry run performs the same comparisons without writing any files.

SHA mode writes `@<sha> # <version>`. Tag mode writes `@<tag>` and replaces only a leading version in an existing comment.
Both keep notes after the version, including their spacing.
Apply keeps indentation, quotes, trailing whitespace, line endings, the final newline state, and file permissions.
It writes a separate temporary file in the same directory and renames it over the original.
A stale target does not prevent other valid targets from applying. There is no rollback across files.

## Command wiring

| Command | Input | Output |
|---------|-------|--------|
| `audit` | `Scan` | Issues grouped by workflow (plain/json) |
| `update` | `Scan` | Planned changes (plain/json/tui) or apply report (`--apply`) |

`audit` exits with status 1 if it finds any issues. Discovery, read, parse, and rate-limit errors stop the scan.
Other lookup errors produce `ResolutionFailed` on the affected references.

For an incomplete scan, plain and JSON plans and `--dry-run` show known changes but exit with status 1.
The CLI writes the first failure and the unresolved count to stderr.
`--apply` refuses to write any files. The TUI shows the unresolved count and still permits explicit selection.
Pressing `Enter` on an update applies the selected rows immediately. Apply failures also cause status 1.

## Deferred

- Automatic retries after rate limits
