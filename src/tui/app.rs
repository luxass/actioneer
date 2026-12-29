use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::config::{ActioneerConfig, TuiMode};
use crate::scan::{ApplyTarget, ScanError, ScanReport};

use super::event::PickerScan;
use super::selection::{WorkflowGroup, from_report};
use super::view::{DisplayRow, ListView};

pub(super) enum ScanPhase {
    Scanning,
    Ready(ScanReport),
    Failed(ScanError),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exit {
    Quit,
    Apply(Vec<ApplyTarget>),
}

pub(super) struct App {
    pub(super) config: ActioneerConfig,
    pub(super) phase: ScanPhase,
    pub(super) groups: Vec<WorkflowGroup>,
    pub(super) list_view: ListView,
    pub(super) selected_count: usize,
    pub(super) unresolved: usize,
    pub(super) status_banner: Option<&'static str>,
    tick: u64,
}

impl App {
    pub(super) fn new(config: ActioneerConfig) -> Self {
        Self {
            config,
            phase: ScanPhase::Scanning,
            groups: Vec::new(),
            list_view: ListView::default(),
            selected_count: 0,
            unresolved: 0,
            status_banner: None,
            tick: 0,
        }
    }

    pub(super) fn finish_scan(&mut self, result: Result<PickerScan, ScanError>) {
        self.phase = match result {
            Ok((report, sources)) => {
                self.unresolved = report.unresolved_references().count();
                self.groups = from_report(&report, sources);
                self.list_view = ListView::new(&self.groups, self.config.tui != TuiMode::Compact);
                ScanPhase::Ready(report)
            }
            Err(error) => ScanPhase::Failed(error),
        };
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> Option<Exit> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL)
        {
            return Some(Exit::Quit);
        }

        let list = &mut self.list_view;
        if list.viewport_rows == 0 || !key.modifiers.is_empty() {
            return None;
        }
        let row = list.focused_row()?;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => list.focus_row(list.focus.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => list.focus_row(list.focus + 1),
            KeyCode::PageUp => list.focus_row(list.focus.saturating_sub(list.viewport_rows)),
            KeyCode::PageDown => list.focus_row(list.focus + list.viewport_rows),
            KeyCode::Home => list.focus_row(0),
            KeyCode::End => list.focus_row(usize::MAX),
            // Holding a movement key is useful. Repeating a toggle or apply is not.
            _ if key.kind == KeyEventKind::Repeat => return None,
            KeyCode::Char('a') => self.select_all(true),
            KeyCode::Char('n') => self.select_all(false),
            KeyCode::Enter if matches!(row, DisplayRow::Action { .. }) => {
                if self.selected_count == 0 {
                    self.status_banner = Some("Select at least one update.");
                    return None;
                }
                return Some(Exit::Apply(self.selected_targets()));
            }
            KeyCode::Char(' ') | KeyCode::Enter => self.toggle(row),
            _ => return None,
        }
        self.status_banner = None;
        None
    }

    fn toggle(&mut self, row: DisplayRow) {
        match row {
            DisplayRow::GroupHeader(index) => {
                let group = &mut self.groups[index];
                group.collapsed = !group.collapsed;
                self.list_view.rebuild(&self.groups);
            }
            DisplayRow::Action { group, item } => {
                let entry = &mut self.groups[group].items[item];
                entry.selected = !entry.selected;
                if entry.selected {
                    self.selected_count += 1;
                } else {
                    self.selected_count -= 1;
                }
            }
            DisplayRow::Spacer => {}
        }
    }

    fn select_all(&mut self, selected: bool) {
        self.selected_count = 0;
        for group in &mut self.groups {
            for item in &mut group.items {
                item.selected = selected;
            }
            if selected {
                self.selected_count += group.items.len();
            }
        }
    }

    fn selected_targets(&self) -> Vec<ApplyTarget> {
        self.groups
            .iter()
            .flat_map(|group| {
                group
                    .items
                    .iter()
                    .filter(|item| item.selected)
                    .map(|item| item.apply_target(&group.workflow_path))
            })
            .collect()
    }

    pub(super) fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    pub(super) fn spinner(&self) -> char {
        const FRAMES: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[(self.tick as usize) % FRAMES.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_keys_work_before_the_scan_finishes() {
        let mut app = App::new(ActioneerConfig::default());
        for key in [
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(app.handle_key(key), Some(Exit::Quit));
        }
    }

    #[test]
    fn spinner_cycles() {
        let mut app = App::new(ActioneerConfig::default());
        let first = app.spinner();
        for _ in 0..10 {
            app.on_tick();
        }
        assert_eq!(app.spinner(), first);
    }
}
