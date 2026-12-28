//! Interactive terminal interface for selecting and applying planned updates.

use std::path::{Path, PathBuf};
use std::{
    io::{self, stdout},
    panic,
};

use crossterm::{
    cursor::{Hide, MoveToColumn, Show},
    execute,
    terminal::{
        Clear, ClearType, DisableLineWrap, EnableLineWrap, EnterAlternateScreen,
        LeaveAlternateScreen, disable_raw_mode, enable_raw_mode, size,
    },
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::config::{ActioneerConfig, TuiMode};
use crate::scan::{ApplyReport, ScanError, apply};

use self::app::{App, Exit, ScanPhase};
use self::event::{Event, EventHandler};

mod app;
mod event;
mod inline;
mod selection;
mod theme;
mod ui;
mod view;

trait TerminalOps {
    fn enable_raw_mode(&mut self) -> io::Result<()>;
    fn enter_picker(&mut self) -> io::Result<()>;
    fn leave_picker(&mut self) -> io::Result<()>;
    fn disable_raw_mode(&mut self) -> io::Result<()>;
}

#[derive(Clone, Copy)]
struct CrosstermTerminalOps {
    compact: bool,
}

impl TerminalOps for CrosstermTerminalOps {
    fn enable_raw_mode(&mut self) -> io::Result<()> {
        enable_raw_mode()
    }

    fn enter_picker(&mut self) -> io::Result<()> {
        if self.compact {
            // A terminal can draw a symbol wider than measured. Without wrapping,
            // that clips one row instead of shifting every row below it.
            execute!(stdout(), Hide, DisableLineWrap)
        } else {
            execute!(stdout(), EnterAlternateScreen)
        }
    }

    fn leave_picker(&mut self) -> io::Result<()> {
        if self.compact {
            execute!(
                stdout(),
                EnableLineWrap,
                Show,
                MoveToColumn(0),
                Clear(ClearType::FromCursorDown)
            )
        } else {
            execute!(stdout(), LeaveAlternateScreen)
        }
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        disable_raw_mode()
    }
}

struct TerminalSession<O: TerminalOps> {
    ops: O,
    raw_mode: bool,
    picker_active: bool,
}

impl<O: TerminalOps> TerminalSession<O> {
    fn enter(ops: O) -> io::Result<Self> {
        let mut session = Self {
            ops,
            raw_mode: false,
            picker_active: false,
        };

        session.ops.enable_raw_mode()?;
        session.raw_mode = true;
        session.ops.enter_picker()?;
        session.picker_active = true;
        Ok(session)
    }

    fn restore(&mut self) -> io::Result<()> {
        let mut first_error = None;

        if self.picker_active {
            if let Err(error) = self.ops.leave_picker() {
                first_error = Some(error);
            }
            self.picker_active = false;
        }

        if self.raw_mode {
            if let Err(error) = self.ops.disable_raw_mode()
                && first_error.is_none()
            {
                first_error = Some(error);
            }
            self.raw_mode = false;
        }

        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl<O: TerminalOps> Drop for TerminalSession<O> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Terminal or workspace scan failures during an interactive update.
#[derive(Debug)]
pub enum TuiError {
    /// Terminal input, drawing, setup, or cleanup failed.
    Io(io::Error),
    /// The background scan failed before it produced a report.
    Scan(ScanError),
}

impl std::fmt::Display for TuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "terminal I/O error: {e}"),
            Self::Scan(e) => write!(f, "scan failed: {e}"),
        }
    }
}

impl std::error::Error for TuiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Scan(e) => Some(e),
        }
    }
}

impl From<io::Error> for TuiError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Outcome after the TUI closes.
///
/// Both fields are `None` when the user quits without applying. Apply success
/// and failure are mutually exclusive, so at most one field is populated.
#[derive(Debug, Default)]
pub struct TuiOutcome {
    /// Apply result when the user selected updates and apply produced a report.
    pub apply_report: Option<ApplyReport>,
    /// Apply error when selected updates could not produce a report.
    pub apply_error: Option<String>,
}

/// Enter the update TUI, run until the user quits or applies, then restore the terminal.
///
/// Terminal state (raw mode, cursor, and screen) is restored on exit,
/// including panics. Callers should print [`TuiOutcome::apply_report`] after return.
/// Relative workflow paths are resolved from the process current directory.
///
/// # Side effects
///
/// Scanning reads workflow files and may use the GitHub cache or network.
/// Applying selected rows rewrites their workflow files before the TUI exits.
///
/// # Errors
///
/// Returns [`TuiError::Scan`] when the user dismisses a failed scan, or
/// [`TuiError::Io`] if terminal setup, input, drawing, or restoration fails.
/// A guard attempts cleanup even if setup only partially succeeded.
pub fn run_app(
    mut config: ActioneerConfig,
    workflow_paths: Vec<PathBuf>,
) -> Result<TuiOutcome, TuiError> {
    if config.tui == TuiMode::Auto {
        let (width, height) = size()?;
        config.tui = if ui::has_preview_space(width, height) {
            TuiMode::Rich
        } else {
            TuiMode::Compact
        };
    }
    let ops = CrosstermTerminalOps {
        compact: config.tui == TuiMode::Compact,
    };
    install_panic_hook(ops);
    let mut session = TerminalSession::enter(ops)?;
    let outcome = if ops.compact {
        event_loop(config, workflow_paths, inline::draw)
    } else {
        let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
        event_loop(config, workflow_paths, |app| {
            terminal.draw(|frame| ui::render(frame, app))?;
            Ok(())
        })
    };
    session.restore()?;
    outcome
}

fn event_loop(
    config: ActioneerConfig,
    workflow_paths: Vec<PathBuf>,
    mut draw: impl FnMut(&mut App) -> io::Result<()>,
) -> Result<TuiOutcome, TuiError> {
    let mut events = EventHandler::new(config.clone(), workflow_paths);
    let mut app = App::new(config);
    loop {
        draw(&mut app)?;
        match events.next()? {
            Event::Tick => app.on_tick(),
            Event::Resize => {}
            Event::ScanFinished(result) => app.finish_scan(result),
            Event::Key(key) => {
                if let Some(exit) = app.handle_key(key) {
                    return finish_update(app, exit);
                }
            }
        }
    }
}

fn finish_update(app: App, exit: Exit) -> Result<TuiOutcome, TuiError> {
    match (app.phase, exit) {
        (ScanPhase::Failed(error), _) => Err(TuiError::Scan(error)),
        (ScanPhase::Ready(report), Exit::Apply(targets)) => {
            let mut outcome = TuiOutcome::default();
            match apply(Path::new("."), &report, &targets, &app.config, false) {
                Ok(result) => outcome.apply_report = Some(result),
                Err(error) => outcome.apply_error = Some(error.to_string()),
            }
            Ok(outcome)
        }
        _ => Ok(TuiOutcome::default()),
    }
}

/// Install a panic hook that restores the terminal before printing the panic
/// message. Without this, a panic leaves the terminal in raw/alternate-screen
/// mode, which is disorienting for the user.
fn install_panic_hook(ops: CrosstermTerminalOps) {
    let original = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let mut terminal = ops;
        let _ = terminal.leave_picker();
        let _ = disable_raw_mode();
        original(info);
    }));
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io, rc::Rc};

    use super::{TerminalOps, TerminalSession};

    #[derive(Clone)]
    struct FakeTerminalOps {
        calls: Rc<RefCell<Vec<&'static str>>>,
        fail_enter_alternate: bool,
        fail_leave_alternate: bool,
    }

    impl TerminalOps for FakeTerminalOps {
        fn enable_raw_mode(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("enable-raw");
            Ok(())
        }

        fn enter_picker(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("enter-alternate");
            if self.fail_enter_alternate {
                Err(io::Error::other("enter failed"))
            } else {
                Ok(())
            }
        }

        fn leave_picker(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("leave-alternate");
            if self.fail_leave_alternate {
                Err(io::Error::other("leave failed"))
            } else {
                Ok(())
            }
        }

        fn disable_raw_mode(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("disable-raw");
            Ok(())
        }
    }

    #[test]
    fn alternate_screen_setup_failure_restores_raw_mode() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let ops = FakeTerminalOps {
            calls: Rc::clone(&calls),
            fail_enter_alternate: true,
            fail_leave_alternate: false,
        };

        let result = TerminalSession::enter(ops);

        assert!(result.is_err());
        assert_eq!(
            *calls.borrow(),
            ["enable-raw", "enter-alternate", "disable-raw"]
        );
    }

    #[test]
    fn explicit_restore_is_not_repeated_on_drop() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let ops = FakeTerminalOps {
            calls: Rc::clone(&calls),
            fail_enter_alternate: false,
            fail_leave_alternate: false,
        };
        let mut session = TerminalSession::enter(ops).unwrap();

        session.restore().unwrap();
        drop(session);

        assert_eq!(
            *calls.borrow(),
            [
                "enable-raw",
                "enter-alternate",
                "leave-alternate",
                "disable-raw"
            ]
        );
    }

    #[test]
    fn restore_attempts_raw_cleanup_after_alternate_screen_error() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let ops = FakeTerminalOps {
            calls: Rc::clone(&calls),
            fail_enter_alternate: false,
            fail_leave_alternate: true,
        };
        let mut session = TerminalSession::enter(ops).unwrap();

        let error = session.restore().unwrap_err();

        assert_eq!(error.to_string(), "leave failed");
        assert_eq!(
            *calls.borrow(),
            [
                "enable-raw",
                "enter-alternate",
                "leave-alternate",
                "disable-raw"
            ]
        );
    }
}
