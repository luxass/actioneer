# actioneer

`actioneer` audits and updates GitHub Actions pins in workflows and composite actions.
It updates step actions and remote reusable workflows without rewriting local calls.
Use the terminal interface to select updates. For scripts and pipelines, use `--mode plain` or `--mode json`.

## Build

actioneer targets Rust 1.95 or newer.

```sh
cargo build --locked
cargo test --locked
```

Run the development build with `cargo run --`:

```sh
cargo run -- --help
cargo run -- version
```

## Usage

| Invocation | Behavior |
|------------|----------|
| `actioneer` or `actioneer update` | Scan the repository and open the update picker |
| `actioneer --tui compact` | Select updates in a short list below the shell prompt |
| `actioneer --tui rich` | Use the full screen and preview the focused YAML edit |
| `actioneer audit` | Print audit issues; exit 1 when issues are found |
| `actioneer update --mode plain` | Print the proposed update table |
| `actioneer update --mode json` | Print proposed updates as JSON |
| `actioneer update --apply` | Apply every proposed update if the scan is complete |
| `actioneer update --dry-run` | Preview apply results without writing files |
| `actioneer version` | Print the installed version |

By default, Actioneer scans workflow files in `.github/workflows/` and action manifests
(`action.yml` or `action.yaml`) at the repository root and under `.github/actions/`.
It also follows local action calls, such as `uses: ./tools/build`, within the repository.

To limit the scan and any edits, pass files or directories after the subcommand.
An explicit directory includes only its immediate `.yml` and `.yaml` files. Explicit paths never pull in more files through local calls.

```sh
actioneer testdata/workflows/advanced.yml
actioneer audit .github/workflows/ci.yml
actioneer update .github/workflows --mode plain
actioneer update --pin auto --dry-run
actioneer update .github/actions/build/action.yml --apply
```

At launch, Actioneer uses the full screen if the terminal has at least 80 columns and 18 rows.
In smaller panes, it opens a compact list below the shell prompt.
To set a default for the repository, add `tui = "compact"` or `tui = "rich"` to `.github/actioneer.toml`.

The cursor starts on the first update. Use `↑` and `↓` or `k` and `j` to move.
Press `Space` to select an update. Press `Enter` on an update to apply your selection immediately.
Use `a` to select all, `n` to clear the selection, or `q` to quit without writing.
See [Keyboard controls](docs/tui.md#interactive-selection) for navigation and resizing.

Global options can appear before or after a subcommand:

- `--pin sha|tag|auto` chooses commit pins, tag pins, or the style of each existing reference.
- `--update major|minor|patch|compatible` controls which versions Actioneer can select.
- `--skip-branches` prevents branch-pinned references from being processed.
- `--min-release-age 7d` rejects releases newer than the given duration.
- `--offline` allows cache reads but performs no network requests.
- `--no-cache` bypasses cache reads and writes.
- `--tui auto|compact|rich` selects the interactive layout. The default is `auto`.
- `--mode plain|json` disables the TUI and selects an output format.
- `--apply` writes planned updates; `--dry-run` previews those writes.

`--offline` and `--no-cache` are mutually exclusive. To override a Boolean option, use `=false`, for example `--skip-branches=false`.

## Choosing an update level

The default, `--update minor`, allows changes within the same major version, including `v0.5.7` to `v0.6.0`.
Use `--update patch` to keep the major and minor versions fixed. Use `--update major` to allow a new major version.

For stricter limits before version 1.0, use `--update compatible` or set `update = "compatible"` in `.github/actioneer.toml`.
This follows the semver caret rule. For example:

- `v0.0.3` stays at that version.
- `v0.5.7` can move to `v0.5.9` but not to `v0.6.0`.
- `v1.2.3` can move to `v1.5.0` but not to `v2.0.0`.

## Choosing a pin style

Use `--pin auto` for repositories that mix tags and commit pins. For example, if `v4.2.0` is available:

- `@v4.1.0` becomes `@v4.2.0`.
- `@<old-sha> # v4.1.0 keep this note` becomes `@<new-sha> # v4.2.0 keep this note`.
- `@v4` stays at `@v4` unless you allow a major update with `--update major`.

For a floating tag such as `@v4` or `@v4.1`, Actioneer keeps the same number of version components when possible.
For example, it uses `@v5` if that tag meets the release policy and points to the selected commit.
If the tag is missing, too new, or points elsewhere, Actioneer uses the full version, such as `@v5.1.0`.

The default, `--pin sha`, writes a full commit ID and a version comment. It can pin a current tag without a version bump.
Use `--pin tag` to write the selected version as a tag. Both modes keep floating pins on their written version line.

## Cache and incomplete scans

Actioneer reuses GitHub results for one hour. Set `ACTIONEER_CACHE` to choose a cache directory.
An offline scan can use older entries. It never contacts GitHub.
For online requests, Actioneer uses `GITHUB_TOKEN` or the token from `gh auth token` when available.

If GitHub reports a rate limit, the scan stops. For other lookup failures,
`update --mode plain`, `update --mode json`, and `update --dry-run` show the known changes and exit with status 1.
`update --apply` refuses to write any files until the scan is complete.
Run `actioneer audit` with the same paths and options to see which references failed.
The interactive screen still lets you select individual updates.

## Filtering actions and reusable workflows

Use `--include` and `--exclude` to select remote `uses:` references.
Use `PATH` arguments to limit which files Actioneer reads and edits.

```sh
actioneer audit --include 'actions/*' --exclude actions/cache/save
actioneer update .github/workflows/ci.yml --include actions/cache --include org/ci/.github/workflows/deploy.yml --dry-run
```

`actions/cache` matches the repository and all its subpaths. `actions/cache/save` matches only that action.
Omit the `@ref`. The `*` wildcard matches zero or more characters. Quote wildcard patterns so the shell passes them to Actioneer.

Repeat either flag before or after `audit` or `update`. If you supply includes, a reference must match at least one of them.
An include also leaves local actions and Docker images out of the report, because they cannot match a pattern.
Exclusions always win. Actioneer skips lookups for filtered references, so their lookup failures cannot block `--apply`.
Plain output and the audit JSON report how many references the filters skipped. A misspelled pattern shows up there as an unexpected count.
When Actioneer scans the whole repository, each include pattern must match at least one reference. If one does not, the scan stops with an error.

To set defaults, add nonempty lists to `.github/actioneer.toml`:

```toml
include = ["actions/*", "org/ci/.github/workflows/*.yml"]
exclude = ["actions/cache/save"]
```

Each flag replaces only its own list. For example, `--include actions/cache` keeps the exclusion for `actions/cache/save`.

## Configuration

An optional `.github/actioneer.toml` supplies defaults. Command-line options
override values loaded from the file.

```toml
pin = "sha"
update = "minor"
skip_branches = false
min-release-age = "7d"
mode = "plain"
```

Actioneer selects stable `v`-prefixed releases within the current major version by default.
If a project publishes no GitHub releases, Actioneer checks Git tags instead.
A positive `--min-release-age` requires release dates, so it excludes undated tags.

A full SHA pin looks like this:

```yaml
uses: actions/checkout@9c091bb21b7c1c1d1991bb908d89e4e9dddfe3e0 # v7.0.0
```

## Development

Run all repository checks with:

```sh
just ci
```

The default tests use temporary workspaces and a local HTTP server. They require no GitHub credentials.
Run `cargo test --locked --test fleet` to exercise the scan, CLI preview, apply, and rescan together.

The living design specifications are in `docs/`. Contributors and coding agents
should also read `AGENTS.md`, which records the architecture, deferred features,
and repository conventions.
