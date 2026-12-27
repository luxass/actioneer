# Engine - living specification

## Overview

[The engine](../src/engine/workflow.blood) parses YAML without file or network access.
`parse_workflow` returns a `Workflow` or an error string. It walks each job in
source order, records the job call before the steps and finds the source lines.
For a composite action it reads `runs.steps` and uses `runs` as the job ID.
`rewrite_uses` checks the original value and preserves indentation, quotes and notes.
See [model.blood](../src/model.blood) for the fields and [workflow_tests.blood](../src/engine/workflow_tests.blood) for examples.
The names below describe the JSON contract, not Rust library types.

## Types

### `ReferenceKind`

Classifies **what** is referenced (orthogonal to how it is pinned):

| Variant | Example `uses:` value |
|---------|----------------------|
| `Action` | `actions/checkout@v4` |
| `LocalAction` | `./my-local-action` |
| `Docker` | `docker://alpine:3.14` |
| `ReusableWorkflow` | `./.github/workflows/ci.yml` or `org/repo/.github/workflows/ci.yml@v1` |

### Audit and updates

| Reference | Audit tier | Automatic update |
|-----------|------------|------------------|
| Remote action | Primary | Yes |
| Remote reusable workflow | Primary | Only in a job-level call |
| Local reusable workflow | Secondary | No remote checks or updates |
| Docker or local action | Secondary | Inventory only |

Use `is_updatable(reference)` for update decisions. It checks the location of the call as well as the reference kind.

### `PinKind`

Classifies **how** the `@ref` component is pinned:

| Variant | Rule |
|---------|------|
| `FullSha` | Exactly 40 all-hex characters |
| `ShortSha` | 7–39 all-hex characters |
| `Tag` | Starts with `v` followed by an ASCII digit |
| `Branch` | Anything else (`main`, `master`, `feature/foo`, `HEAD`, ...) |
| `Unpinned` | No `@ref` at all (local actions, Docker, bare `owner/repo`) |

### `ActionReference` fields

| Field | Type | Notes |
|-------|------|-------|
| `raw` | `String` | Exact value from `uses:` |
| `kind` | `ReferenceKind` | What kind of entity |
| `pin_kind` | `PinKind` | How the ref is pinned |
| `owner` | `Option<String>` | GitHub user/org; `None` for local/docker |
| `repo` | `Option<String>` | Repository name; `None` for local/docker |
| `subpath` | `Option<String>` | Third segment+; local path; docker image:tag |
| `git_ref` | `Option<String>` | The `@ref` part only |
| `step_name` | `Option<String>` | Step `name:` field if present |
| `job_id` | `str` | Map key under `jobs:` or `runs` for a composite step |
| `job_name` | `Option<String>` | Job `name:` field if present |
| `step_index` | `Option<usize>` | Zero-based index; `None` for job-level `uses:` |
| `line` | `Option<u32>` | 1-based line number (best-effort) |
| `line_comment` | `Option<String>` | Trailing comment text (without `#`); `None` if absent or empty |

### `CommentMatch`

Returned by `scan_comment_match` after comparing `line_comment` against `git_ref`:

| Variant | Meaning |
|---------|---------|
| `NoComment` | No trailing comment on the `uses:` line |
| `Match` | Comment corresponds to the pinned ref |
| `Mismatch { comment, expected }` | Comment is present but does not match |

## Assumptions and design decisions

### `uses:` forms supported

1. `owner/repo@ref` - standard action
2. `owner/repo/sub/path@ref` - nested path action
3. `./path` or `../path` - local action (no `@ref`)
4. `docker://image:tag` - Docker image
5. `./.github/workflows/foo.yml[@ref]` - local reusable workflow (job-level or step-level)
6. `owner/repo/.github/workflows/foo.yml@ref` - remote reusable workflow

Reusable-workflow detection heuristic: path segment contains `.github/workflows/` AND
ends with `.yml` or `.yaml`. This is unambiguous in practice because regular action
sub-paths do not follow that naming convention.

Local reusable workflow calls have no owner, repository, or required ref. They remain in the
parsed reference inventory but are not candidates for remote GitHub resolution. Remote reusable
workflow calls include owner, repository, and ref components and remain primary audit targets.

### Job-level `uses:` (reusable workflows)

GitHub Actions permits `jobs.<id>.uses` for calling a reusable workflow.
In this case the job has no `steps:` array, and the reference gets
`step_index: None` and `step_name: None`.

Reference: [GitHub docs - reusing workflows](https://docs.github.com/en/actions/using-workflows/reusing-workflows)

**Assumption:** Job-level `uses` always refers to a reusable workflow, never a regular
action. The GHA schema enforces this.

### Source lines and comments

The engine matches each YAML value to its source position. Only a standalone
`uses:` or `- uses:` key with a complete matching value gets a writable line.
An identical value in a script or another step does not count. A flow mapping
or alias can still appear in the report without a line. If an update needs
that line, the scanner reports `ResolutionFailed`.

A comment starts with `#` after whitespace outside the value. The engine trims
it and treats an empty comment as absent. A quoted `#` belongs to the value.
A version at the start of the comment describes the pin. A note after that
version is not part of the Git ref. For example, `# v4.2.0   keep this`
becomes `# v4.3.0   keep this`. A note alone is not a version mismatch.
Apply reads and parses the file again before changing any line.

### YAML and job order

Blood's `yaml` package preserves mapping order. The parser rejects duplicate keys
and checks aliases. Only `runs.using: composite` contributes action steps.
A multiline or escaped value can lack a source line. Apply refuses to write those values.

### SHA threshold

- **Full SHA:** exactly 40 hex characters.
- **Short SHA:** 7–39 hex characters (all hex digits, case-insensitive).
  The lower bound of 7 matches git's default `--abbrev` length.

This is a heuristic. A 7-character all-hex string could also be a branch name (unlikely
but possible). See Open Questions below.

### Tag detection

A `@ref` is classified as `Tag` if it starts with `v` followed immediately by an ASCII
digit (`v4`, `v1.2.3`, `v2.0.0-rc1`). This covers all standard GHA action tags.
Non-`v`-prefixed tags (e.g., `2.0`, `release-2024`) are currently classified as `Branch`.
This is intentional and documented as a future refinement.

## Open questions

These questions need owner decisions before the affected feature can be built.
Update this section as decisions are made.

### OQ-2: Reusable workflows vs. regular actions - same type or separate?

Currently both use `ActionReference`, distinguished by `kind: ReferenceKind::ReusableWorkflow`.
Should reusable workflow references have their own type with extra fields (e.g., `inputs`,
`secrets`)?

**Decision (2026-06-27):** Keep unified `ActionReference` + `ReferenceKind`. Split only if
audit/update logic needs dedicated fields (inputs, secrets).

### OQ-3: Short SHA detection threshold

The current threshold (7–39 hex chars) means a 7-character all-hex branch name like
`abc1234` would be misclassified as `ShortSha`. Should the minimum be raised (e.g. 12)?

**Tradeoff:** Higher threshold → fewer false positives, but misses very short SHAs.
In practice most short SHAs in GHA pinning are ≥ 7 chars.

**Decision (2026-06-27):** Keep 7-char minimum (matches git default `--abbrev`).

### OQ-4: Matrix-expanded steps

Steps inside matrix jobs produce identical `uses:` values but may refer to different
effective environments. For v0.1 we parse them identically (no matrix expansion).

**Decision needed for:** audit/update features that need to understand matrix context.

### OQ-5: Non-`v`-prefixed tags

Tags like `2.0`, `latest`, or `release-2024` are classified as `Branch` today.
Should `PinKind` get a `OtherTag` variant, or should the heuristic be broadened?

**Decision (2026-06-27):** Defer until a real action using this style blocks audit/update.

### OQ-7: Renovate-style trailing comments on `uses:` lines

Tools like Renovate pin actions to a SHA and write the human-readable tag in a trailing
comment: `uses: actions/checkout@deadbeef # v4.2.0`. Should the engine parse and expose
this comment so the audit layer can verify or update it?

**Decision (2026-06-27):** Yes - implemented.

- `ActionReference::line_comment: Option<String>` stores the comment text (without `#`).
- `scan_comment_match` compares it against `git_ref`.
- Apply also checks the job, step and original value.

### OQ-6: Column / byte offset

`line` is a 1-based line number. A `column` field (1-based) or `byte_offset` (from the
start of the file) would be needed for zero-diff patching or editor integrations. The
current line-based apply path does not need either field; defer until a zero-diff
patching interface is designed.

### OQ-8: Docker and local-action scope in audit/update

Should `Docker` and `LocalAction` references participate in audit and update commands,
or should they be silently skipped?

**Context:** The engine parses all four `ReferenceKind` variants unconditionally.
Higher-level commands must decide what to do with each.

**Decision (2026-06-27):** Parse always; filter at the audit/update layer, not in the
engine. Tier table:

| `ReferenceKind` | Audit tier | Update |
|-----------------|-----------|--------|
| `Action` | Primary — full pin checks | Yes |
| `ReusableWorkflow` | Primary for remote calls | Remote job calls only |
| `Docker` | Secondary — tag/digest warnings | No |
| `LocalAction` | Secondary — inventory only | No |

## Future hooks

These integration points are intentionally left unimplemented:

- **File discovery** - locating `*.yml` files under `.github/workflows/` belongs in a
  higher-level layer, not the engine.
- **GitHub API / version resolution** - no network calls from the engine, ever.
- **Caching** - the engine is stateless; caching wraps it from the outside.
