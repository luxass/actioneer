//! A short picker on the shell's normal screen. Keep the cursor at the first
//! row between draws so resizes never require a cursor query or a screen clear.

use std::io::{self, BufWriter, Write, stdout};

use crossterm::{
    cursor::{MoveToColumn, MoveUp},
    queue,
    style::{ContentStyle, Print, PrintStyledContent},
    terminal::{Clear, ClearType, size},
};
use ratatui::{
    prelude::IntoCrossterm,
    text::{Line, Span},
};

use super::{app::App, ui};

const MAX_ROWS: u16 = 10;

pub(super) fn draw(app: &mut App) -> io::Result<()> {
    let (columns, rows) = size()?;
    // Leave the last cell empty so a terminal that wraps immediately cannot scroll twice.
    let width = columns.saturating_sub(1);
    let height = if rows > ui::MIN_HEIGHT {
        (rows - 1).min(MAX_ROWS)
    } else {
        rows
    };
    let lines = ui::picker_lines(app, columns, height, false);
    let mut out = BufWriter::new(stdout().lock());
    write_lines(&mut out, &lines, width)?;
    out.flush()
}

fn write_lines(out: &mut impl Write, lines: &[Line<'_>], width: u16) -> io::Result<()> {
    queue!(out, MoveToColumn(0))?;
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            queue!(out, Print("\r\n"))?;
        }
        let mut room = usize::from(width);
        for span in &line.spans {
            let style: ContentStyle = line.style.patch(span.style).into_crossterm();
            // Match ratatui: drop control and zero-width characters, and never split a wide glyph.
            let mut text = String::new();
            for glyph in span.styled_graphemes(line.style) {
                let cells = Span::raw(glyph.symbol).width();
                if cells == 0 {
                    continue;
                }
                if cells > room {
                    room = 0;
                    break;
                }
                text.push_str(glyph.symbol);
                room -= cells;
            }
            queue!(out, PrintStyledContent(style.apply(text)))?;
            if room == 0 {
                break;
            }
        }
        queue!(out, Clear(ClearType::UntilNewLine))?;
    }
    queue!(out, Clear(ClearType::FromCursorDown), MoveToColumn(0))?;
    if lines.len() > 1 {
        queue!(out, MoveUp((lines.len() - 1) as u16))?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn inline_output_stays_in_its_rows_and_filters_control_characters() {
        let mut output = Vec::new();
        let lines = [Line::raw("abc\x1b[2J\u{202e}"), Line::raw("12345部署!")];
        write_lines(&mut output, &lines, 6).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert_eq!(text.matches("\r\n").count(), 1);
        assert!(text.contains("12345") && !text.contains('部'));
        assert!(!text.contains("\x1b[2J") && !text.contains("\x1b[6n"));
        assert!(!text.contains('\u{202e}'));
        assert!(text.ends_with("\x1b[1A"));
    }
}
