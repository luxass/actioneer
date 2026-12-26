# actioneer

`actioneer` audits and updates GitHub Actions pins in workflows and composite actions.
It updates step actions and remote reusable workflows without rewriting local calls.
Use the terminal interface to select updates. For scripts and pipelines, use `--mode plain` or `--mode json`.

## Build

This branch replaces the Rust executable with an experimental Blood port. Use
[Blood 0.0.23](https://github.com/anomalyco/blood/releases/tag/v0.0.23) and
Clang 16 or newer. The first build needs Git and network access to fetch the
packages in `package.lock`. For GitHub requests, install curl. Actioneer reads
`GITHUB_TOKEN` or runs `gh auth token` if the GitHub CLI is available.

```sh
blood pkg fetch
blood build -o actioneer
./actioneer --help
./actioneer version
```

Build before testing. The process tests run the executable from temporary directories.

```sh
blood test --engine native
```

Tests live next to the code in `src/` and keep their original Rust names.
For example, run `blood test -k apply_dry_run_does_not_write --engine native`.
Terminal restoration tests use Linux pseudo-terminals. The default run skips
the two tests that require a GitHub login or a live connection.

This experiment targets the CLI, not the Rust library API. The release workflows
still expect Cargo. Do not tag or publish this branch.

## Usage

| Invocation | Behavior |
|------------|----------|
| `actioneer` or `actioneer update` | Scan the repository and open the update picker |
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

In the terminal, press `↓` or `j` to move from a workflow heading to an update.
Press `Space` to select it. Press `Enter` on an update to apply your selection immediately.
Use `a` to select all, `n` to clear the selection, or `q` to quit without writing.
See [Keyboard controls](docs/tui.md#interactive-selection) for navigation and resizing.

Global options can appear before or after a subcommand:

- `--pin sha|tag|auto` chooses commit pins, tag pins, or the style of each existing reference.
- `--update major|minor|patch` controls the allowed semver bump.
- `--skip-branches` prevents branch-pinned references from being processed.
- `--min-release-age 7d` rejects releases newer than the given duration.
- `--offline` allows cache reads but performs no network requests.
- `--no-cache` bypasses cache reads and writes.
- `--mode plain|json` disables the TUI and selects an output format.
- `--apply` writes planned updates; `--dry-run` previews those writes.

`--offline` and `--no-cache` are mutually exclusive. To override a Boolean option, use `=false`, for example `--skip-branches=false`.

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
After building, run `blood test src/scan/fleet_tests.blood src/scan/styles_tests.blood --engine native` to test preview, apply and rescan together.

The living design specifications are in `docs/`. Contributors and coding agents
should also read `AGENTS.md`, which records the architecture, deferred features,
and repository conventions.
