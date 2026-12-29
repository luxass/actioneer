# Engine - living specification

> **Version:** v0.2
> This document tracks design decisions, assumptions, and open questions for the
> `actioneer::engine` module. Update it when the design changes.

## Overview

The engine is a pure parsing layer: YAML content in → typed references out.
It does **no** I/O, no network requests, and no file discovery.

```
&str (workflow or action manifest YAML)
        │
        ▼
  parse_workflow()
        │
        ├─ serde_yaml → RawWorkflow (internal)
        │
        ├─ for each jobs.<id>:
        │    • job-level `uses` (reusable workflow call)
        │    • step-level `uses` (per step)
        │
        ├─ if runs.using == "composite":
        │    • step-level `uses` in runs.steps
        │
        ├─ parse_uses() per raw string
        │
        └─ match borrowed YAML values to editable source lines
                │
                ▼
         WorkflowDocument { name, references: Vec<ActionReference> }
```

## Module layout

| Path | Role |
|------|------|
| `src/engine/mod.rs` | Public types: `ActionReference`, `AuditTier`, `PinKind`, `ReferenceKind`, `WorkflowDocument`, `ParseError`, `CommentMatch`; public functions: `parse_workflow`, `comment_matches_ref` |
| `src/engine/parse.rs` | `parse_workflow`, borrowed YAML values, and source positions |
| `src/engine/uses_line.rs` | Locate and replace a single `uses:` value and its trailing comment |
| `src/engine/reference.rs` | `parse_uses` + `classify_ref` |
| `testdata/workflows/` | YAML fixtures for integration tests |
| `tests/engine.rs` | Integration test suite |

## Public API

```rust
pub fn parse_workflow(content: &str) -> Result<WorkflowDocument, ParseError>
pub fn comment_matches_ref(reference: &ActionReference) -> CommentMatch
```

`parse_workflow` is the primary entry point. `comment_matches_ref` operates on an already-parsed
`ActionReference` and is a pure utility with no I/O. `ActionReference::is_local_reusable_workflow`
distinguishes repository-local workflow paths from remote reusable workflow references without
introducing a separate `ReferenceKind`.

## Types

### `ReferenceKind`

Classifies **what** is referenced (orthogonal to how it is pinned):

| Variant | Example `uses:` value |
|---------|----------------------|
| `Action` | `actions/checkout@v4` |
| `LocalAction` | `./my-local-action` |
| `Docker` | `docker://alpine:3.14` |
| `ReusableWorkflow` | `./.github/workflows/ci.yml` or `org/repo/.github/workflows/ci.yml@v1` |

Methods on `ReferenceKind`:

| Method | Return type | Purpose |
|--------|------------|---------|
| `audit_tier()` | `AuditTier` | Which audit tier applies |
| `is_updatable()` | `bool` | Whether automatic updates are supported |

### `AuditTier`

Classifies how a `ReferenceKind` participates in audit and update operations.
The engine always parses every reference regardless of tier; filtering belongs in the
audit/update layer.

| Variant | Meaning |
|---------|---------|
| `Primary` | Full pin checks; automatic updates supported (where implemented) |
| `Secondary` | Partial checks / warnings only; no automatic updates in the current iteration |

Tier assignment per `ReferenceKind`:

| `ReferenceKind` | `AuditTier` | `is_updatable()` | Notes |
|-----------------|-------------|-----------------|-------|
| `Action` | `Primary` | `true` | Full pin checks and SHA update |
| `ReusableWorkflow` | `Primary` | `true` | Only remote job-level calls can receive updates |
| `Docker` | `Secondary` | `false` | Tag/digest warnings only |
| `LocalAction` | `Secondary` | `false` | Inventory only |

The kind-level tier for `ReusableWorkflow` describes remote calls. Local reusable workflow calls
retain that parsed kind, but the scan layer identifies them with
`ActionReference::is_local_reusable_workflow`, inventories them as secondary references, and does
not apply GitHub resolution or SHA-pin requirements. Use `ActionReference::is_updatable()`
to exclude local calls and reusable workflow paths in steps.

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
| `job_id` | `String` | Map key under `jobs:` or `runs` for a composite action |
| `job_name` | `Option<String>` | Job `name:` field if present. `None` for a composite action |
| `step_index` | `Option<usize>` | Zero-based index; `None` for job-level `uses:` |
| `line` | `Option<u32>` | 1-based line number (best-effort) |
| `line_comment` | `Option<String>` | Trailing comment text (without `#`); `None` if absent or empty |

### `CommentMatch`

Returned by [`comment_matches_ref`] after comparing `line_comment` against `git_ref`:

| Variant | Meaning |
|---------|---------|
| `NoComment` | No trailing comment on the `uses:` line |
| `Match` | Comment corresponds to the pinned ref |
| `Mismatch { comment, expected }` | Comment is present but does not match |

## Assumptions and design decisions

### Workflow and action discovery

`src/discovery.rs` selects files before the engine parses them.
With no explicit paths, `resolve_workflow_paths` looks in three places:

| Location | Files |
|----------|-------|
| `.github/workflows/` | `.yml` and `.yaml` files directly in this directory |
| Repository root | `action.yml` and `action.yaml` |
| `.github/actions/` and its subdirectories | Only `action.yml` and `action.yaml` |

Default discovery skips directory symlinks. It finds action manifests even if
`.github/workflows/` does not exist.

Explicit paths replace the defaults. You can specify any `.yml` or `.yaml` file,
including an action manifest elsewhere in the repository. A directory selects only the
YAML files directly inside it. Discovery sorts the paths and removes duplicates.

### Composite action manifests

A composite action groups steps in an action manifest. If `runs.using` is `composite`,
`parse_workflow` reads `runs.steps[*].uses` in step order. It skips `run:` scripts
and ignores `runs` for other action types.

The engine assigns composite steps the job ID `runs` and no job name.
The top-level action name stays in `WorkflowDocument.name`. Each reference keeps
its step name and zero-based index in `runs.steps`. The index counts script steps too.

Workflow and composite steps share the same reference classification and
[line tracking](#line-tracking). The engine records local references such as
`./.github/actions/setup` without opening other files. During a repository scan, the
[scan layer](scan.md#cli-workflow-targets) follows those calls to find additional manifests.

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
workflow calls include the owner, repository, and ref. The scanner can update these calls at the job level.

### Job-level `uses:` (reusable workflows)

GitHub Actions permits `jobs.<id>.uses` for calling a reusable workflow.
In this case the job has no `steps:` array, and the reference gets
`step_index: None` and `step_name: None`.

Reference: [GitHub docs - reusing workflows](https://docs.github.com/en/actions/using-workflows/reusing-workflows)

**Assumption:** Job-level `uses` always refers to a reusable workflow, never a regular
action. The GHA schema enforces this.

### Inline comment extraction (Renovate-style pinning)

`serde_yaml` discards comments. The engine reads the original line to recover the
comment in `ActionReference::line_comment`. A comment starts with `#` after
whitespace outside the value. The engine trims the comment and treats an empty
comment as `None`. A `#` inside a quoted value belongs to the value.

Keep the entire comment for stale-line checks. Only the first word can supply a version.
For example, `# v4.2.0 build only` names `v4.2.0`. Apply changes the pin and that word in the original line.
It preserves the spacing and the rest of the comment. A note without a version stays in place when a version is inserted.
The engine recognizes a prerelease such as `v4.1.0-rc.1` in a comment even though the planner selects only stable updates.

**Matching via `comment_matches_ref`:**

| Input | Result |
|-------|--------|
| No `line_comment` | `NoComment` |
| Exact ref comment or leading version equal to `git_ref` | `Match` |
| Full or short SHA with a leading version comment | `Match` pending the scan’s provenance check |
| `pin_kind == FullSha` and `line_comment` contains `git_ref` | `Match` |
| Anything else | `Mismatch { comment, expected }` |

### Line tracking

`serde_yaml` can borrow a plain or unescaped quoted value from the input.
The engine records the start position of each borrowed `uses:` value.
It then scans source lines for standalone `uses:` and `- uses:` entries and these single-line forms:

- A step mapping: `- { uses: org/action@v1, with: { token: example } }`
- A one-step sequence: `steps: [{ uses: org/action@v1 }]`
- A reusable workflow job: `build: { uses: org/repo/.github/workflows/build.yml@v1 }`

For inline YAML, the engine parses the mapping separately to find its direct `uses:` field. The key can be quoted.
A `#` inside a quoted string does not start the comment.
The parser does not search for matching text inside a name, input, or script.
Both the start position and the value must match before the engine records a line number and comment.
Repeated values have distinct positions. Text inside a `run:` script cannot claim the line of a real reference.

If the parser must copy the value, the engine keeps the reference without a line number.
It does the same for a line that contains a carriage return, U+0085, U+2028, or U+2029 before its end. YAML ends a line at each of these characters.
The same rule applies to multi-step inline sequences and shared positions such as YAML aliases.
The engine does not expand YAML merge keys. A step that another job reuses through a merge key is updated once, where it is written.
If an update needs a line that the engine cannot locate, the scanner reports `ResolutionFailed`.
Apply parses the file again to make sure that the line still belongs to the same job.

### YAML library choice

Uses `serde_yaml 0.9.x` (wraps `unsafe-libyaml`, YAML 1.2 subset).

**Known:** `serde_yaml 0.9` is marked deprecated upstream. It remains functional and is
the most widely deployed Rust YAML+serde integration. Migration path when needed:
- `serde_yaml_ng` (community continuation of 0.9) - drop-in swap
- `marked_yaml` - adds source location support at the cost of a different deserialization model

The parser reads only `name`, `jobs`, and `runs` at the top level. It ignores the
`on:` trigger key, so YAML 1.1 boolean parsing of `on` does not affect the result.

### IndexMap for job order

`jobs:` is deserialized into `IndexMap<String, RawJob>` (from the `indexmap` crate) to
preserve document order in reports and the update screen.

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

### OQ-1: Composite `action.yml` files

Decision: Use `parse_workflow` and `WorkflowDocument` for both workflows and
[composite action manifests](#composite-action-manifests).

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
- `comment_matches_ref(&ActionReference) -> CommentMatch` compares it against `git_ref`.
- The raw comment text plus `line` is sufficient for the apply layer to patch
  the comment in-place.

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
| `ReusableWorkflow` | Primary for remote calls, secondary for local calls | Remote job-level calls only |
| `Docker` | Secondary — tag/digest warnings | No |
| `LocalAction` | Secondary — inventory only | No |

`AuditTier` enum and `ReferenceKind::audit_tier()` / `ReferenceKind::is_updatable()`
are type-level hooks for this classification. No config flags (`include_local`,
`include_docker`) are needed in this iteration.

## Future hooks

These integration points are intentionally left unimplemented:

- **GitHub API / version resolution** - no network calls from the engine, ever.
- **Caching** - the engine is stateless; caching wraps it from the outside.
