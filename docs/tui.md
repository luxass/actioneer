# Interactive update screen

[The selector](../src/tui/session.blood) uses Blood's `terminal` package.
Bare `actioneer` and `actioneer update` open the selector unless you specify
`--mode plain`, `--mode json`, `--apply` or `--dry-run`. Interactive mode requires
a terminal on both standard input and standard output. If either is redirected,
Actioneer exits with status 1 before the scan.

The screen shows a spinner during the scan. After the scan, it waits for input
or a resize. It shows separate counts for blocked updates, updates outside the
configured version range and unresolved references. These counts can overlap.
If the scan fails, the screen shows the error. Dismiss it to exit with status 1.

## Colour palette

Semantic roles in `src/tui/view.blood` — tuned for dark terminals, inspired by modern CLIs (cargo, gh):

| Role | Use |
|------|-----|
| Brand (violet) | `actioneer` header |
| Accent (sky) | subcommand name, info icons, spinner |
| Workflow (cyan) | workflow file column |
| Action (amber) | action reference column |
| From (muted gray) | current pin |
| To (green) | target pin |
| Key (soft blue) | footer bindings |
| Success / warn / error | status lines and checkmarks |

Selected table rows get a subtle blue-gray background band.

Post-TUI apply output uses the same semantics via `src/cli/summary.blood` when stdout is a TTY.

## Interactive selection

Each workflow or action manifest has a header (`▾` expanded, `▸` collapsed with an item count).
Standard workflows show the filename. Action manifests show their directory so different `action.yml` files remain distinguishable.
With `--pin auto`, the target column shows a version for a tag and a version plus a short commit ID for a SHA.
The cursor skips blank lines between groups and stops at either end of the list.
All rows start unselected. The top bar shows the selected count and the total number of planned updates.
Collapsing a group keeps its selections.

| Key | Action |
|-----|--------|
| `↑` / `k` | Move the cursor up. |
| `↓` / `j` | Move the cursor down. |
| `Page Up` / `Page Down` | Move by one screen of rows. |
| `Home` / `End` | Move to the first or last row in the list. |
| `Space` | On an update, toggle its selection. On a header, expand or collapse the group. |
| `Enter` | On an update, apply all selected updates. On a header, expand or collapse the group. |
| `a` | Select all updates, including those in collapsed groups. |
| `n` | Clear all selections, including those in collapsed groups. |
| `q` / `Esc` / `Ctrl-C` | Quit without applying updates. |

If you press `Enter` on an update with nothing selected, the TUI asks you to select an update.
Otherwise, `Enter` on an update applies the selection immediately without confirmation.
The TUI closes and the CLI prints the summary to stdout.

## Terminal sizes

The list works in terminals as small as 32 columns by 7 rows. Terminals with at least 64 columns and 16 rows show borders.
Narrow terminals show fewer key hints.
Below the minimum size, the TUI accepts only quit keys. Resizing keeps the same row in focus and adjusts the scroll position.

The `From` and `To` columns show the current and target pins. If a version and commit ID do not fit together, the version takes priority.
Long names keep both ends so you can distinguish action paths and workflow filenames.
When space permits, the column headings show the workflow file and source line for the focused update.

## Terminal safety

The terminal host registers exit cleanup. Actioneer closes the host explicitly
on success, cancellation and errors. If restoration fails, it does not apply the
selection. Forced termination such as SIGKILL cannot run cleanup.

## Future work

- [ ] Scrollbar for long tables
- [ ] `?` help overlay
- [ ] Mouse support
