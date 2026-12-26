use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use super::app::{App, ScanPhase};
use super::theme;
use super::view::DisplayRow;
use crate::scan::ScanStats;

const MIN_WIDTH: u16 = 32;
const MIN_HEIGHT: u16 = 7;

pub(super) fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        app.list_view.set_viewport_rows(0);
        let message = if matches!(app.phase, ScanPhase::Failed(_)) {
            "Scan failed. q quit".to_owned()
        } else {
            format!("Resize {MIN_WIDTH}×{MIN_HEIGHT}  q quit")
        };
        frame.render_widget(Paragraph::new(message).style(theme::warn()), area);
        return;
    }

    let framed = area.width >= 64 && area.height >= 16;
    let bar_height = if framed { 3 } else { 1 };
    let [mut header, mut body, mut footer] = Layout::vertical([
        Constraint::Length(bar_height),
        Constraint::Min(0),
        Constraint::Length(bar_height),
    ])
    .areas(area);
    if framed {
        header = render_border(frame, header, "");
        body = render_border(frame, body.inner(Margin::new(2, 0)), " planned changes ");
        footer = render_border(frame, footer, "");
    }
    render_header(frame, header, app);
    render_footer(frame, footer, app);

    match &app.phase {
        ScanPhase::Scanning => render_scanning_panel(frame, body, app),
        ScanPhase::Failed(error) => {
            let message = Line::from(vec![
                Span::styled("Scan failed: ", theme::error()),
                Span::styled(error.to_string(), theme::value()),
            ]);
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), body);
        }
        ScanPhase::Ready(report) => {
            let lines = status_lines(app, &report.stats, body.width);
            let height = lines.len() as u16;
            frame.render_widget(Paragraph::new(lines), body);
            if !app.groups.is_empty() {
                body.y += height;
                body.height -= height;
                render_grouped_rows(frame, body, app);
            }
        }
    }
}

fn status_lines(app: &App, stats: &ScanStats, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if app.groups.is_empty() {
        lines.push(Line::styled("No updates planned.", theme::info()));
        lines.push(Line::styled(
            format!(
                "Workflows: {}  References: {}",
                stats.workflows, stats.references
            ),
            theme::muted(),
        ));
    }
    let mut warnings = Vec::new();
    if stats.blocked > 0 {
        warnings.push(format!("{} blocked by audit rules", stats.blocked));
    }
    if stats.config_blocked > 0 {
        warnings.push(format!(
            "{} blocked by {} level",
            stats.config_blocked, app.config.update
        ));
    }
    if app.unresolved > 0 {
        warnings.push(format!("{} unresolved", app.unresolved));
    }
    let combined = warnings.join("  ");
    if combined.len() > usize::from(width) {
        lines.extend(warnings.into_iter().map(|s| Line::styled(s, theme::warn())));
    } else if !combined.is_empty() {
        lines.push(Line::styled(combined, theme::warn()));
    }
    if let Some(banner) = app.status_banner {
        lines.push(Line::styled(banner, theme::info()));
    }
    lines
}

fn render_border(frame: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::new()
        .title(Span::styled(title, theme::panel_title()))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let mut title = vec![Span::styled("actioneer", theme::bold_brand())];
    if area.width >= 44 {
        title.push(Span::styled(" / ", theme::muted()));
        title.push(Span::styled("update", theme::bold_accent()));
    }
    if area.width >= 60 {
        title.push(Span::styled(
            format!("  v{}", crate::VERSION),
            theme::muted(),
        ));
    }
    frame.render_widget(Line::from(title), area);
    if let ScanPhase::Ready(report) = &app.phase
        && !app.groups.is_empty()
    {
        let count = format!("{}/{} selected", app.selected_count, report.stats.planned);
        frame.render_widget(
            Line::styled(count, theme::success()).alignment(Alignment::Right),
            area,
        );
    }
}

fn render_footer(frame: &mut Frame, area: Rect, app: &App) {
    let mut keys = Vec::new();
    if app.groups.is_empty() {
        keys.extend([("Esc", " quit  "), ("Ctrl-C", " quit  ")]);
    } else {
        let enter = match app.list_view.focused_row() {
            Some(DisplayRow::GroupHeader(i)) if app.groups[i].collapsed => " open  ",
            Some(DisplayRow::GroupHeader(_)) => " fold  ",
            _ => " apply  ",
        };
        if area.width >= 62 {
            keys.push(("↑↓/jk", " move  "));
            if area.width >= 84 {
                keys.extend([("PgUp/PgDn", "  "), ("Home/End", "  ")]);
            }
            keys.push(("Space", " toggle  "));
        } else {
            keys.extend([("↑↓", "  "), ("Space", "  ")]);
        }
        keys.push(("Enter", enter));
        if area.width >= 46 {
            keys.extend([("a", " all  "), ("n", " none  ")]);
        }
    }
    keys.push(("q", " quit"));
    let spans: Vec<_> = keys
        .into_iter()
        .flat_map(|(key, label)| {
            [
                Span::styled(key, theme::key()),
                Span::styled(label, theme::key_label()),
            ]
        })
        .collect();
    frame.render_widget(Line::from(spans), area);
}

fn render_scanning_panel(frame: &mut Frame, area: Rect, app: &App) {
    let lines = vec![
        Line::from(vec![
            Span::styled(app.spinner().to_string(), theme::accent()),
            Span::styled("  scanning workflows", theme::info()),
        ]),
        Line::styled("Resolving action versions...", theme::muted()),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_grouped_rows(frame: &mut Frame, mut area: Rect, app: &mut App) {
    // Leave room for the cursor, checkbox and two gaps between columns.
    let available = area.width - 7;
    let (from_width, to_width) = app.list_view.pin_widths(available);
    let action_width = available - from_width - to_width;
    let to_x = area.right() - to_width;
    let from_x = to_x - from_width - 1;
    let buf = frame.buffer_mut();
    if area.height > 1 {
        if let Some(DisplayRow::Action { group, item }) = app.list_view.focused_row() {
            // The workflow header can scroll out of view in a long group.
            let workflow = &app.groups[group];
            let location = format!("{}:{}", workflow.workflow_name(), workflow.items[item].line);
            buf.set_string(
                area.x,
                area.y,
                fit_name(&location, action_width + 5),
                theme::workflow(),
            );
        }
        buf.set_string(from_x, area.y, "From", theme::column_from());
        buf.set_string(to_x, area.y, "To", theme::column_to());
        area.y += 1;
        area.height -= 1;
    }
    app.list_view.set_viewport_rows(usize::from(area.height));
    for (line, (row, focused)) in area.rows().zip(app.list_view.visible_rows()) {
        let (x, y) = (line.x, line.y);
        if focused {
            buf.set_style(line, theme::selection_row());
            buf.set_string(x, y, "›", theme::bold_accent());
        }
        match row {
            DisplayRow::Spacer => {}
            DisplayRow::GroupHeader(index) => {
                let group = &app.groups[index];
                let (chevron, count) = if group.collapsed {
                    ("▸", format!(" ({})", group.items.len()))
                } else {
                    ("▾", String::new())
                };
                let name = fit_name(group.workflow_name(), area.width - 3 - count.len() as u16);
                let mut style = theme::workflow();
                if focused {
                    style = style.add_modifier(Modifier::BOLD);
                }
                buf.set_string(x + 1, y, format!("{chevron} {name}{count}"), style);
            }
            DisplayRow::Action { group, item } => {
                let entry = &app.groups[group].items[item];
                let mark = if entry.selected { "[✓]" } else { "[ ]" };
                buf.set_string(x + 1, y, mark, theme::checkbox(entry.selected));
                let name = fit_name(&entry.action, action_width);
                let from = fit_pin(&entry.from_label, from_width);
                let to = fit_pin(&entry.to_label, to_width);
                buf.set_string(x + 5, y, name, theme::action_ref());
                buf.set_string(from_x, y, from, theme::from_ref());
                buf.set_string(to_x, y, to, theme::to_ref());
            }
        }
    }
}

fn fit_pin(label: &str, width: u16) -> String {
    if Span::raw(label).width() <= usize::from(width) {
        return label.to_owned();
    }
    if let Some((version, sha)) = label.split_once(" (") {
        let room = usize::from(width).saturating_sub(Span::raw(version).width() + 4);
        if room > 0 {
            let prefix: String = sha.chars().take(room).collect();
            return format!("{version} ({prefix}…)");
        }
        return fit_name(version, width);
    }
    fit_name(label, width)
}

/// Keep the owner and the distinguishing filename or subpath. Measure terminal
/// cells, not UTF-8 bytes, and never split a grapheme across columns.
fn fit_name(name: &str, width: u16) -> String {
    let span = Span::raw(name);
    let width = usize::from(width);
    let cells = span.width();
    if cells <= width {
        return name.to_owned();
    }
    let head = (width - 1) / 2;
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
        app.finish_scan(Ok(report));
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn press(app: &mut App, code: KeyCode) {
        assert_eq!(app.handle_key(key(code)), None);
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
            for label in ["0/1 selected", "From", "To", "release-", ".yaml", "q quit"] {
                assert!(text.contains(label), "{width}×{height}: {text}");
            }
            let action = text.lines().find(|line| line.contains("[ ]")).unwrap();
            assert!(
                action.contains("owner") && action.contains(".yml"),
                "{action}"
            );
            assert!(
                action.contains("v4 ") && action.contains("v4.2.0"),
                "{action}"
            );
            assert!(!action.contains('@'));
            if width == 150 {
                assert!(action.contains("/.github/workflows/"));
                assert!(action.contains("v4.2.0 (bbbb"));
            } else {
                assert!(action.contains('…'));
            }
        }
        press(&mut app, KeyCode::Enter);
        assert!(screen(&mut app, 32, 7).contains(".yaml (1)"));
    }

    #[test]
    fn page_and_end_navigation_keep_focus_visible_across_resizes() {
        let mut app = ready(fleet(512));
        screen(&mut app, 48, 9);
        press(&mut app, KeyCode::PageDown);
        assert!(screen(&mut app, 48, 9).contains("›▾ ci-002.yml"));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.list_view.focus, 0);
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        for (width, height) in [(120, 40), (32, 7), (80, 24)] {
            let text = screen(&mut app, width, height);
            assert!(text.contains("›[✓] org/run-511"), "{text}");
            assert!(text.contains("ci-511.yml:10"));
            assert_eq!(
                app.list_view.visible_rows().count(),
                app.list_view.viewport_rows
            );
        }
        for (width, height) in [(20, 24), (80, 4)] {
            assert!(screen(&mut app, width, height).contains("Resize"));
            press(&mut app, KeyCode::Enter);
            press(&mut app, KeyCode::Char('n'));
        }
        assert!(screen(&mut app, 45, 8).contains("›[✓] org/run-511"));
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Up);
        assert!(screen(&mut app, 80, 24).contains("›▾ ci-000.yml"));
    }

    #[test]
    fn selection_survives_collapse_and_apply_only_targets_checked_rows() {
        let mut app = ready(fleet(3));
        screen(&mut app, 60, 10);
        press(&mut app, KeyCode::Char('j'));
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
        assert!(collapsed.contains("›▸ ci-000.yml (1)"));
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
            assert!(text.contains("2 blocked by minor level"));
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
                assert!(screen(&mut app, 32, 7).contains("›[ ] org/run-003"));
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
