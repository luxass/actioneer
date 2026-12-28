# Interactive update screen

The terminal user interface (TUI) for `update` uses [ratatui](https://ratatui.rs) and [crossterm](https://github.com/crossterm-rs/crossterm).

## Architecture

```
src/tui/
├── mod.rs        terminal setup, event loop, apply, and cleanup
├── app.rs        scan state, keyboard input, and selection
├── selection.rs  workflow groups and selectable rows from ScanReport
├── view.rs       display rows, focus, and scrolling
├── event.rs      background scan, spinner ticks, and terminal input
├── inline.rs     compact output and relative cursor movement
├── theme.rs      colors and styles
└── ui.rs         shared list, key hints, and focused preview
```

### Entry points

```rust
actioneer::tui::run_app(ActioneerConfig, workflow_paths) -> Result<TuiOutcome, TuiError>
```

`actioneer` and `actioneer update` open the TUI by default.
`--mode plain`, `--mode json`, `--apply`, and `--dry-run` bypass the TUI.
The interactive CLI requires both standard input and standard output to be terminals.
If either stream is redirected, the CLI exits with status 1 before scanning and suggests the two output modes.
`actioneer audit` and `actioneer version` do not use the TUI.

### Scan flow

`EventHandler` runs the workspace scan on a background thread. The TUI shows a spinner until the scan finishes.
The rich picker keeps the original `uses:` lines from the scan. The compact picker does not need those lines.
After the scan, the TUI waits for keyboard input or a resize instead of redrawing on a timer.

The TUI lists only planned updates. It shows separate counts for references blocked by audit rules, updates blocked by the configured update level, and unresolved references.
These counts can overlap.
If the scan produces no plans, the TUI shows the workflow and reference counts instead of selection controls.

If the scan fails, the TUI shows the error. When you quit, `run_app` restores the terminal and returns `TuiError::Scan` to the CLI.
Quitting during a scan cancels the interactive session without applying updates.

`App::new` starts no threads. Tests pass a report or error to `App::finish_scan` and draw the screen with ratatui's `TestBackend`.
The tests can inspect the selected targets without writing files.

## Color palette

`theme.rs` assigns a color to each role:

| Role | Use |
|------|-----|
| Brand (violet) | `actioneer` header |
| Accent (sky) | cursor and spinner |
| Workflow (cyan) | workflow headers and source locations |
| Action (amber) | action reference column |
| From (muted gray) | current pin |
| To (green) | target pin |
| Key (soft blue) | footer bindings |
| Success / warn / error | status lines and checkmarks |

A blue-gray band and `›` mark the row with keyboard focus. A checkmark marks each selected update.
After the TUI closes, `src/ansi.rs` uses the same colors if stdout is a terminal.

## Interactive selection

Each workflow or action manifest has a header (`▾` expanded, `▸` collapsed with an item count).
Standard workflows show the filename. Action manifests show their directory so different `action.yml` files remain distinguishable.
Each update shows the current pin and the proposed pin with an arrow between them.
When space permits, `SHA` marks a target commit and `tag` marks a change from a commit to a tag.
If the release number stays the same, short commit IDs show what changes.

The cursor starts on the first update. It skips blank lines between groups and stops at either end of the list.
All rows start unselected. The header shows the selected count and the total number of planned updates.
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

`--tui auto` chooses a layout at launch. At 80 columns by 18 rows or larger, it opens the rich picker.
Otherwise, it opens the compact picker. Set `tui` in `.github/actioneer.toml` to change the default.
The command line takes precedence.

- `--tui compact` uses up to 10 rows below the prompt. It keeps the normal terminal screen and shows the focused file and line in the header.
- `--tui rich` uses the full screen. The header shows the number of files with updates.
  Below the list, the preview shows the file, line number, original YAML (`-`), and proposed YAML (`+`).
  Each source line can use two rows. An ellipsis marks omitted text.
  On a file heading, the preview shows the number of selected updates in that file.

Both layouts use the same keys. Resizing keeps the layout, focus, and selections.
The rich picker hides the preview below 80 columns or 18 rows. It shows the preview again when space permits.
Narrow panes show fewer key hints and give priority to the last part of long action paths.
Below 28 columns or 4 rows, the TUI shows a resize message and accepts only quit keys.

## Terminal safety

- Both layouts restore the previous terminal input mode on exit.
- The compact picker clears its rows and restores the cursor. Only the rich picker switches to the alternate screen.
- The compact picker turns off line wrapping while it is open. A terminal that draws a symbol wider than expected clips that row.
- Partial initialization and event-loop errors restore every state that was
  successfully entered before returning the error.
- Normal exits restore explicitly; the guard also restores best-effort during
  unwinding.
- The panic hook restores the terminal before printing the panic message.

Process aborts and operating-system termination that bypass Rust unwinding (for
example, `SIGKILL`) cannot run cleanup.

## Future work

- [ ] Scrollbar for long tables
- [ ] `?` help overlay
- [ ] Mouse support
