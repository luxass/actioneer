use ratatui::{
    Frame,
    layout::Margin,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::app::{App, ScanPhase};
use super::theme;
use super::view::{DisplayRow, ListView};
use crate::scan::ScanStats;

const MIN_WIDTH: u16 = 28;
pub(super) const MIN_HEIGHT: u16 = 4;
const MAX_WIDTH: u16 = 112;

pub(super) fn has_preview_space(width: u16, height: u16) -> bool {
    width >= 80 && height >= 18
}

pub(super) fn render(frame: &mut Frame, app: &mut App) {
    let mut area = frame.area();
    let preview = has_preview_space(area.width, area.height);
    if preview {
        area = area.inner(Margin::new(2, 1));
    }
    let lines = picker_lines(app, area.width, area.height, preview);
    frame.render_widget(Paragraph::new(lines), area);
}

/// The inline picker and the full-screen canvas share the same rows and key hints.
pub(super) fn picker_lines(
    app: &mut App,
    width: u16,
    height: u16,
    preview: bool,
) -> Vec<Line<'static>> {
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        app.list_view.set_viewport_rows(0);
        let message = if matches!(app.phase, ScanPhase::Failed(_)) {
            "Scan failed. q quit".to_owned()
        } else {
            format!("Resize {MIN_WIDTH}×{MIN_HEIGHT}  q quit")
        };
        return vec![Line::styled(message, theme::warn())];
    }
    // The inline writer leaves the last cell empty to avoid terminal autowrap.
    let width = if preview { width } else { width - 1 }.min(MAX_WIDTH);
    let height = usize::from(height);
    let mut lines = vec![];
    match &app.phase {
        ScanPhase::Scanning => {
            lines.push(Line::from(vec![
                Span::styled(app.spinner().to_string(), theme::accent()),
                Span::styled("  scanning workflows", theme::info()),
            ]));
        }
        ScanPhase::Failed(error) => {
            lines.push(Line::styled("Scan failed", theme::error()));
            lines.extend(
                wrap_text(&error.to_string(), width, height - 2)
                    .into_iter()
                    .map(Line::raw),
            );
        }
        ScanPhase::Ready(report) => {
            lines = scan_heading(app, &report.stats, width, height, preview);
            if !app.groups.is_empty() {
                let details = if preview {
                    focused_preview(app, width)
                } else {
                    Vec::new()
                };
                if preview {
                    lines.push(Line::default());
                }
                // Reserve the footer and a gap on each side of the diff.
                let reserved = lines.len() + 1 + details.len() + if preview { 2 } else { 0 };
                app.list_view
                    .set_viewport_rows(height.saturating_sub(reserved));
                let columns = Columns::new(&app.list_view, width);
                for (row, focused) in app.list_view.visible_rows() {
                    lines.push(list_row(app, row, focused, &columns, width));
                }
                if preview {
                    lines.push(Line::default());
                    lines.extend(details);
                    lines.push(Line::default());
                }
            }
        }
    }
    lines.push(footer(app, width));
    lines
}

fn scan_heading(
    app: &App,
    stats: &ScanStats,
    width: u16,
    height: usize,
    preview: bool,
) -> Vec<Line<'static>> {
    let empty = app.groups.is_empty();
    let mut lines = if empty {
        let counts = format!(
            "Workflows: {}  References: {}",
            stats.workflows, stats.references
        );
        vec![
            Line::styled("No updates planned.", theme::info()),
            Line::styled(fit_name(&counts, width), theme::muted()),
        ]
    } else {
        vec![header(app, stats.planned, width, preview)]
    };
    let mut warnings = Vec::new();
    if stats.blocked > 0 {
        warnings.push(format!("{} blocked by audit rules", stats.blocked));
    }
    if stats.config_blocked > 0 {
        warnings.push(format!(
            "{} above {} limit",
            stats.config_blocked, app.config.update
        ));
    }
    if app.unresolved > 0 {
        warnings.push(format!("{} unresolved", app.unresolved));
    }
    if warnings.is_empty() {
        return lines;
    }
    let combined = warnings.join("  ·  ");
    let cells = Span::raw(&combined).width();
    if !empty && lines[0].width() + 4 + cells <= usize::from(width) {
        lines[0].push_span(Span::styled(format!("    {combined}"), theme::warn()));
    } else if cells > usize::from(width) && warnings.len() + 3 <= height {
        lines.extend(warnings.into_iter().map(|s| Line::styled(s, theme::warn())));
    } else {
        lines.push(Line::styled(fit_name(&combined, width), theme::warn()));
    }
    lines
}

fn header(app: &App, total: usize, width: u16, preview: bool) -> Line<'static> {
    let mut title = Line::from(Span::styled("actioneer", theme::bold_brand()));
    let selected = if preview {
        let files = app.groups.len();
        let updates = if total == 1 { "update" } else { "updates" };
        let noun = if files == 1 { "file" } else { "files" };
        title.push_span(Span::styled(
            format!("   {total} {updates} · {files} {noun}"),
            theme::info(),
        ));
        format!("{} selected", app.selected_count)
    } else {
        format!("{}/{total} selected", app.selected_count)
    };
    if preview {
        title.push_span("    ");
    } else {
        let width = usize::from(width.min(62));
        if let Some(DisplayRow::Action { group, item }) = app.list_view.focused_row() {
            let workflow = &app.groups[group];
            let location = format!("{}:{}", workflow.workflow_name(), workflow.items[item].line);
            let space = width.saturating_sub(selected.len() + 2);
            if space >= 27 {
                title.push_span("   ");
            } else {
                title = Line::default();
            }
            let room = space.saturating_sub(title.width());
            title.push_span(Span::styled(
                fit_name(&location, room as u16),
                theme::workflow(),
            ));
        }
        title.push_span(" ".repeat(width.saturating_sub(title.width() + selected.len())));
    }
    let style = if app.selected_count > 0 {
        theme::success()
    } else {
        theme::muted()
    };
    title.push_span(Span::styled(selected, style));
    title
}

fn footer(app: &App, width: u16) -> Line<'static> {
    if let Some(banner) = app.status_banner {
        return Line::styled(fit_name(banner, width), theme::warn());
    }
    let mut keys = Vec::new();
    if !app.groups.is_empty() {
        keys.push(if width >= 51 {
            ("↑↓/jk", "move")
        } else {
            ("↑↓", "")
        });
        match app.list_view.focused_row() {
            Some(DisplayRow::GroupHeader(i)) => {
                let label = if app.groups[i].collapsed {
                    "open"
                } else {
                    "fold"
                };
                keys.push(("Enter", label));
            }
            Some(DisplayRow::Action { group, item }) => {
                let label = if width < 40 {
                    ""
                } else if app.groups[group].items[item].selected {
                    "clear"
                } else {
                    "select"
                };
                keys.extend([("Space", label), ("Enter", "apply")]);
            }
            _ => {}
        }
        if width >= 65 {
            keys.extend([("a", "all"), ("n", "none")]);
        }
    }
    keys.push(("q", "quit"));
    let mut line = Line::default();
    let gap = if width >= 76 {
        "   "
    } else if width >= 30 {
        "  "
    } else {
        " "
    };
    for (key, label) in keys {
        if !line.spans.is_empty() {
            line.push_span(gap);
        }
        line.push_span(Span::styled(key, theme::key()));
        if !label.is_empty() {
            line.push_span(Span::styled(format!(" {label}"), theme::key_label()));
        }
    }
    line
}

struct Columns {
    indent: u16,
    action: u16,
    gap: u16,
    from: u16,
    to: u16,
    hint: bool,
}

impl Columns {
    fn new(view: &ListView, width: u16) -> Self {
        let indent = if width >= 50 { 4 } else { 2 };
        let gap = if width >= 50 { 3 } else { 1 };
        let hint = view.has_pin_hint && width >= 31;
        // Two cells for the checkbox, three for the arrow, and four for the pin style.
        let available = width - indent - 2 - gap - 3 - if hint { 4 } else { 0 };
        let (from, to) = view.pin_widths(available);
        let action = view.action_width.min(available - from - to);
        Self {
            indent,
            action,
            gap,
            from,
            to,
            hint,
        }
    }
}

fn list_row(
    app: &App,
    row: DisplayRow,
    focused: bool,
    columns: &Columns,
    width: u16,
) -> Line<'static> {
    let mut line = if focused {
        Line::styled("› ", theme::bold_accent())
    } else {
        Line::raw("  ")
    };
    match row {
        DisplayRow::Spacer => return Line::default(),
        DisplayRow::GroupHeader(index) => {
            let group = &app.groups[index];
            let (chevron, count) = if group.collapsed {
                ("▸ ", format!(" ({})", group.items.len()))
            } else {
                ("▾ ", String::new())
            };
            let room = width.saturating_sub(4 + count.len() as u16);
            let name = fit_name(group.workflow_name(), room);
            line.push_span(Span::styled(chevron, theme::muted()));
            line.push_span(Span::styled(name, theme::workflow()));
            line.push_span(Span::styled(count, theme::muted()));
        }
        DisplayRow::Action { group, item } => {
            let entry = &app.groups[group].items[item];
            let mark = if entry.selected { "✓ " } else { "□ " };
            line.push_span(" ".repeat(usize::from(columns.indent - 2)));
            line.push_span(Span::styled(mark, theme::checkbox(entry.selected)));
            let action = fit_name(&entry.action, columns.action);
            let from = fit_name(&entry.from_label, columns.from);
            let to = fit_name(&entry.to_label, columns.to);
            let gap = usize::from(columns.action + columns.gap + columns.from)
                - Span::raw(&action).width()
                - Span::raw(&from).width();
            line.push_span(Span::styled(action, theme::action_ref()));
            line.push_span(" ".repeat(gap));
            line.push_span(Span::styled(from, theme::from_ref()));
            line.push_span(Span::styled(" → ", theme::muted()));
            line.push_span(Span::styled(to, theme::to_ref()));
            if columns.hint && !entry.pin_hint.is_empty() {
                line.push_span(Span::styled(format!(" {}", entry.pin_hint), theme::muted()));
            }
        }
    }
    if focused {
        line.patch_style(theme::selection_row())
    } else {
        line
    }
}

fn focused_preview(app: &App, width: u16) -> Vec<Line<'static>> {
    let (workflow, focus) = match app.list_view.focused_row() {
        Some(DisplayRow::Action { group, item }) => (&app.groups[group], Some(item)),
        Some(DisplayRow::GroupHeader(group)) => (&app.groups[group], None),
        _ => return Vec::new(),
    };
    let mut path = workflow.workflow_path.display().to_string();
    let entry = focus.map(|i| &workflow.items[i]);
    if let Some(item) = entry {
        path.push_str(&format!(":{}", item.line));
    }
    let path = fit_name(&path, width - 6);
    let rule = "─".repeat(usize::from(width) - Span::raw(&path).width() - 4);
    let mut details = vec![Line::from(vec![
        Span::styled("── ", theme::border()),
        Span::styled(path, theme::workflow()),
        Span::styled(format!(" {rule}"), theme::border()),
    ])];
    if let Some(item) = entry {
        if let Some(diff) = &item.preview {
            for (sign, text, style) in [
                ("- ", &diff.before, theme::error()),
                ("+ ", &diff.after, theme::to_ref()),
            ] {
                for (i, part) in wrap_text(text, width - 2, 2).into_iter().enumerate() {
                    let prefix = if i == 0 { sign } else { "  " };
                    details.push(Line::styled(format!("{prefix}{part}"), style));
                }
            }
        } else {
            details.push(Line::styled("Source line unavailable.", theme::muted()));
        }
    } else {
        let selected = workflow.items.iter().filter(|item| item.selected).count();
        details.push(Line::styled(
            format!(
                "{selected} of {} selected in this file",
                workflow.items.len()
            ),
            theme::info(),
        ));
    }
    details.resize_with(details.len().max(3), Line::default);
    details
}

/// Keep indentation, quotes and comment spacing in a wrapped source line.
fn wrap_text(text: &str, width: u16, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let text = text.replace('\t', "  ").replace(char::is_control, " ");
    let mut rest = text.as_str();
    while lines.len() + 1 < max_lines && Span::raw(rest).width() > usize::from(width) {
        let mut cells = 0;
        let mut end = 0;
        for grapheme in Span::raw(rest).styled_graphemes(Style::default()) {
            cells += Span::raw(grapheme.symbol).width();
            if cells > usize::from(width) {
                break;
            }
            end += grapheme.symbol.len();
        }
        // Prefer a space near the edge to a break inside a version or comment.
        if let Some(space) = rest[..end].rfind(' ')
            && space > end / 2
        {
            end = space + 1;
        }
        lines.push(rest[..end].to_owned());
        rest = &rest[end..];
    }
    lines.push(fit_name(rest, width));
    lines
}

/// Keep the owner and the distinguishing filename or subpath. Measure terminal
/// cells, not UTF-8 bytes, and never split a grapheme across columns.
fn fit_name(name: &str, width: u16) -> String {
    if width == 0 {
        return String::new();
    }
    let span = Span::raw(name);
    let width = usize::from(width);
    let cells = span.width();
    if cells <= width {
        return name.to_owned();
    }
    let mut head = (width - 1) / 2;
    if let Some((_, name)) = name.rsplit_once('/') {
        // A whole checkout or setup-node is easier to distinguish than acti…ckout.
        let last = Span::raw(name).width();
        if last < width {
            head = head.min(width.saturating_sub(last + 2));
        }
    }
    let tail = cells - (width - 1 - head);
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut column = 0;
    for grapheme in span.styled_graphemes(Style::default()) {
        let next = column + Span::raw(grapheme.symbol).width();
        if next <= head {
            prefix.push_str(grapheme.symbol);
        } else if column >= tail {
            suffix.push_str(grapheme.symbol);
        }
        column = next;
    }
    format!("{prefix}…{suffix}")
}

#[cfg(test)]
mod tests {
    use std::io;

    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::scan::{ApplyTarget, AuditIssue, ScanError, ScanReport};
    use crate::tui::{TuiError, app::Exit, finish_update, selection::tests::sample_report};

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..height {
            for x in 0..width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    fn fleet(size: usize) -> ScanReport {
        let mut report = sample_report();
        let template = report.workflows.pop().unwrap();
        for i in 0..size {
            let mut workflow = template.clone();
            workflow.path = format!("ci-{i:03}.yml").into();
            let located = &mut workflow.references[0].resolved.located;
            located.workflow_path = workflow.path.clone();
            located.reference.raw = format!("org/run-{i:03}@v4");
            report.workflows.push(workflow);
        }
        report.stats.workflows = size;
        report.stats.references = size;
        report.stats.planned = size;
        report
    }

    fn ready(report: ScanReport) -> App {
        let mut app = App::new(Default::default());
        app.finish_scan(Ok((report, Default::default())));
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn press(app: &mut App, code: KeyCode) {
        assert_eq!(app.handle_key(key(code)), None);
    }

    #[test]
    fn rich_preview_follows_focus_and_preserves_the_yaml_edit() {
        let mut report = sample_report();
        let first = &mut report.workflows[0].references[0];
        first.resolved.located.reference.line_comment = Some("v4  keep note".into());
        let mut next = first.clone();
        next.resolved.located.reference.line = Some(11);
        next.resolved.located.reference.line_comment = None;
        let plan = next.planned.as_mut().unwrap();
        plan.to_ref = "b".repeat(40);
        plan.to_comment = Some("v4.2.0".into());
        report.workflows[0].references.push(next);
        report.stats.planned = 2;
        let before = "    - uses: 'actions/checkout@v4'   # v4  keep note";
        let sources = crate::scan::SourceLines::from([(
            report.workflows[0].path.clone(),
            [
                (10, before.to_owned()),
                (11, "    - { uses: actions/checkout@v4 }".into()),
            ]
            .into(),
        )]);
        let mut app = App::new(Default::default());
        app.finish_scan(Ok((report, sources)));
        let first = screen(&mut app, 120, 25);
        assert!(first.contains(".github/workflows/ci.yml:10"));
        assert!(first.contains(&format!("- {before}")));
        assert!(first.contains("+     - uses: 'actions/checkout@v4.2.0'   # v4.2.0  keep note"));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Down);
        let moved = screen(&mut app, 120, 25);
        let pinned = format!(
            "+     - {{ uses: actions/checkout@{} }} # v4.2.0",
            "b".repeat(40)
        );
        assert!(moved.contains(".github/workflows/ci.yml:11") && moved.contains(&pinned));
        assert!(!moved.contains("keep note"));
        assert!(moved.contains("1 selected"));
        let small = screen(&mut app, 79, 24);
        assert!(!small.contains("uses:") && small.contains("ci.yml:11"));
        assert!(screen(&mut app, 120, 25).contains(&pinned));
        assert_eq!(app.selected_count, 1);
    }

    #[test]
    fn compact_rows_fit_short_panes_and_keep_quit_and_apply_visible() {
        let mut app = App::new(crate::config::ActioneerConfig {
            tui: crate::config::TuiMode::Compact,
            ..Default::default()
        });
        let mut report = fleet(20);
        report.stats.config_blocked = 1;
        app.finish_scan(Ok((report, Default::default())));
        for width in MIN_WIDTH..=120 {
            for height in [4, 7, 10] {
                let lines = picker_lines(&mut app, width, height, false);
                assert!(lines.len() <= usize::from(height));
                assert!(
                    lines.iter().all(|l| l.width() < usize::from(width)),
                    "{width}: {lines:?}"
                );
                let footer = lines.last().unwrap().to_string();
                assert!(footer.contains("Enter apply") && footer.contains("q quit"));
                assert!(lines.iter().any(|line| line.to_string().contains('›')));
            }
        }
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::End);
        let lines = picker_lines(&mut app, 48, 6, false);
        assert!(lines[0].to_string().contains("ci-019.yml:10"));
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            Some(Exit::Apply(vec![ApplyTarget {
                workflow_path: "ci-000.yml".into(),
                line: 10,
            }]))
        );
    }

    #[test]
    fn display_limits_respect_cell_width_and_prefer_complete_action_names() {
        assert_eq!(fit_name("actions/checkout", 10), "…/checkout");
        // An ellipsis always marks the omitted owner.
        assert_eq!(fit_name("actions/setup-node", 11), "…setup-node");
        assert_eq!(fit_name("actions/setup-node", 10), "acti…-node");
        assert_eq!(fit_name("aws-actions/setup-node", 10), "aws-…-node");
        assert_eq!(wrap_text("ab部署cdef", 5, 2), ["ab部", "署…ef"]);
        assert!(!has_preview_space(79, 24));
        assert!(!has_preview_space(120, 17));
        assert!(has_preview_space(80, 18));
    }

    #[test]
    fn long_workflow_and_action_names_leave_room_for_both_pins() {
        let mut report = sample_report();
        let workflow = &mut report.workflows[0];
        workflow.path = "release-部署-very-long-production-workflow.yaml".into();
        let reference = &mut workflow.references[0];
        reference.resolved.located.reference.raw =
            "owner/project/.github/workflows/部署-production-deploy.yml@v4".into();
        let plan = reference.planned.as_mut().unwrap();
        plan.to_ref = "b".repeat(40);
        plan.to_comment = Some("v4.2.0".into());
        let mut app = ready(report);
        for (width, height) in [(32, 7), (40, 12), (60, 10), (80, 24), (150, 45)] {
            let text = screen(&mut app, width, height);
            for label in [
                if height >= 18 {
                    "0 selected"
                } else {
                    "0/1 selected"
                },
                " → ",
                "release-",
                ".yaml",
                "q quit",
            ] {
                assert!(text.contains(label), "{width}×{height}: {text}");
            }
            let action = text.lines().find(|line| line.contains('□')).unwrap();
            assert!(
                action.contains("owner") && action.contains(".yml"),
                "{action}"
            );
            assert!(
                action.contains("v4 ") && action.contains("v4.2.0"),
                "{action}"
            );
            assert!(!action.contains('@'));
            assert!(action.contains('…'));
            assert!(action.contains("SHA"));
            assert!(!action.contains("bbbb"));
        }
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        assert!(screen(&mut app, 32, 7).contains(".yaml (1)"));
    }

    #[test]
    fn page_and_end_navigation_keep_focus_visible_across_resizes() {
        let mut app = ready(fleet(512));
        screen(&mut app, 48, 9);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::PageDown);
        assert!(screen(&mut app, 48, 9).contains("› □ org/run-002"));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.list_view.focus, 0);
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        for (width, height) in [(120, 40), (32, 7), (80, 24)] {
            let text = screen(&mut app, width, height);
            assert!(
                text.lines()
                    .any(|line| line.contains("›") && line.contains("✓ org/run-511")),
                "{text}"
            );
            assert!(text.contains("ci-511.yml:10"));
            assert_eq!(
                app.list_view.visible_rows().count(),
                app.list_view.viewport_rows
            );
        }
        for (width, height) in [(20, 24), (80, 3)] {
            assert!(screen(&mut app, width, height).contains("Resize"));
            press(&mut app, KeyCode::Enter);
            press(&mut app, KeyCode::Char('n'));
        }
        assert!(screen(&mut app, 45, 8).contains("› ✓ org/run-511"));
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Up);
        assert!(screen(&mut app, 80, 24).contains("› ▾ ci-000.yml"));
    }

    #[test]
    fn selection_survives_collapse_and_apply_only_targets_checked_rows() {
        let mut app = ready(fleet(3));
        screen(&mut app, 60, 10);
        press(&mut app, KeyCode::Enter);
        assert!(screen(&mut app, 60, 10).contains("Select at least one update"));
        press(&mut app, KeyCode::Char(' '));
        for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
            let mut event = key(KeyCode::Char(' '));
            event.kind = kind;
            assert_eq!(app.handle_key(event), None);
        }
        assert!(app.status_banner.is_none());
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Enter);
        let collapsed = screen(&mut app, 60, 10);
        assert!(collapsed.contains("› ▸ ci-000.yml (1)"));
        assert!(!collapsed.contains("org/run-000"));
        assert!(collapsed.contains("1/3 selected"));
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.selected_count, 3);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.selected_count, 0);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::End);
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            Some(Exit::Apply(vec![ApplyTarget {
                workflow_path: "ci-000.yml".into(),
                line: 10,
            }]))
        );
    }

    #[test]
    fn empty_and_partial_reports_show_all_blockers_without_a_success_mark() {
        for planned in [0, 1] {
            let mut report = fleet(planned + 3);
            for workflow in &mut report.workflows[..3] {
                workflow.references[0].planned = None;
            }
            let reference = &mut report.workflows[0].references[0];
            reference.issues.push(AuditIssue::ResolutionFailed {
                message: "not found".into(),
            });
            report.stats.planned = planned;
            report.stats.blocked = 1;
            report.stats.config_blocked = 2;
            let mut app = ready(report);
            let text = screen(&mut app, 32, 7);
            assert!(text.contains("1 blocked by audit rules"));
            assert!(text.contains("2 above minor limit"));
            assert!(text.contains("1 unresolved"));
            assert!(!text.contains('✓'));
            assert_eq!(text.contains("No updates planned."), planned == 0);
            if planned == 0 {
                press(&mut app, KeyCode::Enter);
                assert!(!text.contains("Enter"));
                assert!(app.status_banner.is_none());
            } else {
                press(&mut app, KeyCode::Down);
                press(&mut app, KeyCode::Enter);
                assert!(screen(&mut app, 32, 7).contains("› □ org/run-003"));
            }
        }
    }

    #[test]
    fn quitting_a_clean_empty_scan_does_not_apply() {
        let mut app = ready(fleet(0));
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("Workflows: 0  References: 0"));
        assert!(!text.contains("blocked") && !text.contains("apply"));
        let exit = app.handle_key(key(KeyCode::Esc)).unwrap();
        let outcome = finish_update(app, exit).unwrap();
        assert!(outcome.apply_report.is_none() && outcome.apply_error.is_none());
    }

    #[test]
    fn dismissing_a_failed_scan_returns_the_error_instead_of_an_empty_outcome() {
        let mut app = App::new(Default::default());
        assert!(screen(&mut app, 40, 8).contains("scanning workflows"));
        press(&mut app, KeyCode::Enter);
        app.finish_scan(Err(ScanError::Io(io::Error::other("bad workflow"))));
        let text = screen(&mut app, 40, 8);
        assert!(text.contains("Scan failed") && text.contains("bad workflow"));
        assert!(!text.contains("No updates") && !text.contains("apply"));
        let exit = app.handle_key(key(KeyCode::Char('q'))).unwrap();
        let error = finish_update(app, exit).unwrap_err();
        assert!(matches!(error, TuiError::Scan(_)));
        assert!(error.to_string().contains("bad workflow"));
    }
}
