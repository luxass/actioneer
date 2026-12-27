//! Flat display rows built from collapsible workflow groups.

use ratatui::text::Span;

use super::selection::WorkflowGroup;

/// One rendered line in the planned-changes list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DisplayRow {
    Spacer,
    GroupHeader(usize),
    Action { group: usize, item: usize },
}

/// Scrollable list of display rows derived from workflow groups.
#[derive(Debug, Clone, Default)]
pub(super) struct ListView {
    rows: Vec<DisplayRow>,
    pub(super) focus: usize,
    pub(super) viewport_rows: usize,
    scroll_offset: usize,
    spaced: bool,
    pub(super) action_width: u16,
    pub(super) has_pin_hint: bool,
    from_width: u16,
    to_width: u16,
}

impl ListView {
    pub(super) fn new(groups: &[WorkflowGroup], spaced: bool) -> Self {
        let mut view = Self {
            spaced,
            ..Self::default()
        };
        // Bound the action column so one reusable workflow cannot push every version
        // to the right edge. Measure the whole list once, including collapsed items.
        for entry in groups.iter().flat_map(|group| &group.items) {
            let cells = |s: &str, max| Span::raw(s).width().min(max) as u16;
            view.action_width = view.action_width.max(cells(&entry.action, 35));
            view.from_width = view.from_width.max(cells(&entry.from_label, 16));
            view.to_width = view.to_width.max(cells(&entry.to_label, 16));
            view.has_pin_hint |= !entry.pin_hint.is_empty();
        }
        view.rebuild(groups);
        // Start on an update so Space works without navigating off a heading first.
        view.focus_row(1);
        view
    }

    /// Keep room for both versions in narrow panes. A short label lends its space
    /// to the other pin before the action name gets the remaining cells.
    pub(super) fn pin_widths(&self, available: u16) -> (u16, u16) {
        let budget = available.saturating_sub(14).max(12);
        let from = self.from_width.min(budget / 2);
        let to = self.to_width.min(budget - from);
        (self.from_width.min(budget - to), to)
    }

    /// A collapse only changes rows after the focused header, so its index stays valid.
    pub(super) fn rebuild(&mut self, groups: &[WorkflowGroup]) {
        self.rows.clear();
        for (group, workflow) in groups.iter().enumerate() {
            if self.spaced && group > 0 {
                self.rows.push(DisplayRow::Spacer);
            }
            self.rows.push(DisplayRow::GroupHeader(group));
            if !workflow.collapsed {
                for item in 0..workflow.items.len() {
                    self.rows.push(DisplayRow::Action { group, item });
                }
            }
        }
        self.focus_row(self.focus);
    }

    pub(super) fn focused_row(&self) -> Option<DisplayRow> {
        self.rows.get(self.focus).copied()
    }

    pub(super) fn visible_rows(&self) -> impl Iterator<Item = (DisplayRow, bool)> {
        self.rows
            .iter()
            .enumerate()
            .skip(self.scroll_offset)
            .take(self.viewport_rows)
            .map(move |(i, &row)| (row, i == self.focus))
    }

    /// Use display coordinates for both scrolling and page jumps. Spacers are
    /// single rows between groups, never the first or last row.
    pub(super) fn focus_row(&mut self, row: usize) {
        let mut target = row.min(self.rows.len().saturating_sub(1));
        if self.rows.get(target) == Some(&DisplayRow::Spacer) {
            target = if target > self.focus {
                target + 1
            } else {
                target - 1
            };
        }
        self.focus = target;
        self.keep_focus_visible();
    }

    pub(super) fn set_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows;
        self.keep_focus_visible();
    }

    fn keep_focus_visible(&mut self) {
        if self.viewport_rows == 0 {
            return;
        }
        let first = (self.focus + 1).saturating_sub(self.viewport_rows);
        let last = self.rows.len().saturating_sub(self.viewport_rows);
        self.scroll_offset = self.scroll_offset.clamp(first, self.focus.min(last));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::tui::selection::SelectableItem;

    use super::*;

    fn sample_groups() -> Vec<WorkflowGroup> {
        vec![
            WorkflowGroup {
                workflow_path: PathBuf::from("main.yml"),
                collapsed: false,
                items: vec![
                    SelectableItem {
                        line: 1,
                        action: "actions/checkout".into(),
                        from_label: "v4".into(),
                        to_label: "v4.2.0".into(),
                        pin_hint: "",
                        preview: None,
                        selected: false,
                    },
                    SelectableItem {
                        line: 2,
                        action: "actions/setup-go".into(),
                        from_label: "v5".into(),
                        to_label: "v5.2.0".into(),
                        pin_hint: "",
                        preview: None,
                        selected: false,
                    },
                ],
            },
            WorkflowGroup {
                workflow_path: PathBuf::from("pr.yml"),
                collapsed: true,
                items: vec![SelectableItem {
                    line: 3,
                    action: "azure/setup-helm".into(),
                    from_label: "v4".into(),
                    to_label: "v4.2.0".into(),
                    pin_hint: "",
                    preview: None,
                    selected: false,
                }],
            },
        ]
    }

    #[test]
    fn rebuild_inserts_spacer_and_hides_collapsed_actions() {
        let view = ListView::new(&sample_groups(), true);
        assert_eq!(
            view.rows,
            vec![
                DisplayRow::GroupHeader(0),
                DisplayRow::Action { group: 0, item: 0 },
                DisplayRow::Action { group: 0, item: 1 },
                DisplayRow::Spacer,
                DisplayRow::GroupHeader(1),
            ]
        );
    }

    #[test]
    fn focus_skips_spacers_in_both_directions() {
        let mut view = ListView::new(&sample_groups(), true);
        view.set_viewport_rows(2);
        view.focus_row(3);
        assert_eq!(view.focused_row(), Some(DisplayRow::GroupHeader(1)));
        assert_eq!(view.scroll_offset, 3);
        view.focus_row(3);
        assert_eq!(view.focus, 2);
        assert_eq!(view.scroll_offset, 2);
    }
}
