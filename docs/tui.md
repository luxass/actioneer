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

## Focus and selection

The selector uses the terminal's own colours. A bold `›` marks the focused row.
The focused action name is bold. A green checkmark marks a selected update,
even when the cursor moves to another row.

## Interactive selection

Each workflow or action manifest has a bold header with an update count (`▾` expanded, `▸` collapsed).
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
When space permits, an arrow separates the pins. The panel below the list shows the focused update’s file, line, current pin type and reason for the change. On smaller screens, the file and line appear in the column heading instead.

## Terminal safety

The terminal host registers exit cleanup. Actioneer closes the host explicitly
on success, cancellation and errors. If restoration fails, it does not apply the
selection. Forced termination such as SIGKILL cannot run cleanup.

## Future work

- [ ] Scrollbar for long tables
- [ ] `?` help overlay
- [ ] Mouse support
