# actioneer

`actioneer` audits and updates GitHub Actions pins in workflow files.
It updates actions in steps and remote reusable workflows in jobs.
It leaves local calls such as `./.github/workflows/build.yml` alone.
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
| `actioneer` or `actioneer update` | Scan `.github/workflows/` and open the update TUI |
| `actioneer audit` | Print audit issues; exit 1 when issues are found |
| `actioneer update --mode plain` | Print the proposed update table |
| `actioneer update --mode json` | Print proposed updates as JSON |
| `actioneer update --apply` | Apply every proposed update if the scan is complete |
| `actioneer update --dry-run` | Preview apply results without writing files |
| `actioneer version` | Print the installed version |

Pass one or more files or directories as `PATH` arguments after the subcommand.
For a directory, Actioneer scans only `.yml` and `.yaml` files directly inside it.

```sh
actioneer testdata/workflows/advanced.yml
actioneer audit .github/workflows/ci.yml
actioneer update .github/workflows --mode plain
```

In the terminal, press `↓` or `j` to move from a workflow heading to an update.
Press `Space` to select it. Press `Enter` on an update to apply your selection immediately.
Use `a` to select all, `n` to clear the selection, or `q` to quit without writing.
See [Keyboard controls](docs/tui.md#interactive-selection) for navigation and resizing.

Global options can appear before or after a subcommand:

- `--pin sha|tag` chooses full-SHA pins with tag comments or tag pins.
- `--update major|minor|patch` controls the allowed semver bump.
- `--skip-branches` prevents branch-pinned references from being processed.
- `--min-release-age 7d` rejects releases newer than the given duration.
- `--offline` allows cache reads but performs no network requests.
- `--no-cache` bypasses cache reads and writes.
- `--mode plain|json` disables the TUI and selects an output format.
- `--apply` writes planned updates; `--dry-run` previews those writes.

`--offline` and `--no-cache` are mutually exclusive. To override a Boolean option, use `=false`, for example `--skip-branches=false`.

## Cache and incomplete scans

Actioneer reuses GitHub results for one hour. Set `ACTIONEER_CACHE` to choose a cache directory.
An offline scan can use older entries. It never contacts GitHub.
For online requests, Actioneer uses `GITHUB_TOKEN` or the token from `gh auth token` when available.

If GitHub reports a rate limit, the scan stops. For other lookup failures,
`update --mode plain`, `update --mode json`, and `update --dry-run` show the known changes and exit with status 1.
`update --apply` refuses to write any files until the scan is complete.
Run `actioneer audit` with the same paths and options to see which references failed.
The interactive screen still lets you select individual updates.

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

By default, Actioneer selects stable `v`-prefixed releases within the current major version.
A floating tag such as `v4` stays on that major version even with `--update major`.
Actioneer does not guess the version if it cannot match that tag to a release.

SHA pinning writes the full commit ID and a tag comment. It can pin an existing release without changing the version. For example:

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
