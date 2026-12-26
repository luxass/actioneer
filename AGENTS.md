# Actioneer (Blood experiment)

Use the compiler pinned in `package.blood`. Run `blood build -o actioneer` before `blood test --engine native`. The process tests launch that executable. Run `just ci` before review. Do not tag this experimental port. Publishing still targets Rust.

## Where to make changes

- CLI flags, TOML and path discovery: `src/cli/`. Sort and deduplicate paths. Follow local actions only in default discovery. Keep explicit directories flat. Reject offline mode together with `no_cache`.
- Workflow syntax and single-line rewrites: `src/engine/` and `docs/engine.md`. Keep the parser free of I/O. Source lines start at 1. Step indices start at 0.
- GitHub and disk cache: `src/github/` and `docs/github.md`. Do not send credentials in process arguments. Use the GitHub fixtures, loopback server and temporary caches for tests.
- Audit and update policy: `src/scan/` and `docs/scan.md`. Share each lookup per repository. Keep reports in source order. Only use the tag index after a successful empty release list without a positive age limit. In `auto` mode preserve each pin style.
- Command routing: `src/main.blood`. Scan once. Use `src/scan/report.blood` for output and `src/scan/apply.blood` for verified writes. Never write during a dry run or bulk apply after an incomplete scan.
- Interactive mode: `src/tui/` and `docs/tui.md`. Start with nothing selected. Restore the terminal before applying selected updates.

Keep one `actioneer` namespace. Put tests in sibling `*_tests.blood` files. Keep the original test names for comparisons with Rust. Update the relevant design notes when behavior changes.
