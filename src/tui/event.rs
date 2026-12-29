use std::io;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossterm::event::{self, Event as CxEvent, KeyEvent};

use crate::cache::cache_dir;
use crate::config::{ActioneerConfig, TuiMode};
use crate::github::GitHubClient;
use crate::scan::{ScanError, ScanReport, SourceLines, scan_with_source_lines};

pub(super) type PickerScan = (ScanReport, SourceLines);

pub(super) enum Event {
    Tick,
    Key(KeyEvent),
    Resize,
    ScanFinished(Result<PickerScan, ScanError>),
}

pub(super) struct EventHandler {
    scan: Option<JoinHandle<Result<PickerScan, ScanError>>>,
}

impl EventHandler {
    pub(super) fn new(config: ActioneerConfig, workflow_paths: Vec<PathBuf>) -> Self {
        let scan = thread::spawn(move || {
            let client = GitHubClient::new(&config, cache_dir());
            let mut sources = SourceLines::new();
            let report = scan_with_source_lines(
                Path::new("."),
                &workflow_paths,
                &config,
                &client,
                (config.tui == TuiMode::Rich).then_some(&mut sources),
            )?;
            Ok((report, sources))
        });
        Self { scan: Some(scan) }
    }

    /// Only the spinner needs ticks. Once the scan finishes, wait for input
    /// instead of redrawing the same list ten times a second.
    pub(super) fn next(&mut self) -> io::Result<Event> {
        loop {
            if self.scan.is_some() {
                let input = event::poll(Duration::from_millis(100))?;
                // Deliver a completed scan before consuming a queued quit key.
                if let Some(scan) = self.scan.take_if(|worker| worker.is_finished()) {
                    let result = scan.join().unwrap_or_else(|_| {
                        Err(ScanError::Io(io::Error::other(
                            "scan worker exited unexpectedly",
                        )))
                    });
                    return Ok(Event::ScanFinished(result));
                }
                if !input {
                    return Ok(Event::Tick);
                }
            }
            match event::read()? {
                CxEvent::Key(key) => return Ok(Event::Key(key)),
                CxEvent::Resize(_, _) => return Ok(Event::Resize),
                _ => {}
            }
        }
    }
}
