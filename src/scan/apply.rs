//! Apply planned updates to workflow files on disk.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::Path;

use crate::atomic_write::write_atomic;
use crate::config::ActioneerConfig;
use crate::engine::{join_uses_line as join, parse_workflow, split_uses_line as split};

use super::ScanError;
use super::display::{plan_from_label, plan_to_label};
use super::pin::target_comment;
use super::types::{
    AppliedChange, ApplyFailure, ApplyReport, ApplyTarget, PlannedChange, ReferenceReport,
    ScanReport,
};

#[derive(Default)]
struct FileUpdates<'a> {
    targets: Vec<&'a ApplyTarget>,
    // None marks a line claimed by more than one scanned reference.
    by_line: HashMap<u32, Option<&'a ReferenceReport>>,
}

/// Apply selected planned updates to workflow files.
///
/// When `dry_run` is true, files are not modified but [`ApplyReport`] still lists
/// the changes that would have been written in [`ApplyReport::applied`].
///
/// Callers must inspect [`ApplyReport::failures`] even when this function returns
/// `Ok`: stale or invalid individual targets are reported there. Valid targets
/// in the same workflow are still written. File replacement uses a temporary
/// file and rename, but applying multiple workflows is not one atomic operation
/// and earlier files are not rolled back after a later failure.
///
/// # Errors
///
/// Operation-wide failures may be returned as [`ScanError`]. File and target
/// failures that can be associated with requested targets are collected in the
/// returned report instead.
///
/// # Side effects
///
/// Unless `dry_run` is set, this function rewrites workflow files below `root`.
/// It verifies that each source line still matches the scanned reference before
/// replacing it.
pub fn apply(
    root: &Path,
    report: &ScanReport,
    targets: &[ApplyTarget],
    config: &ActioneerConfig,
    dry_run: bool,
) -> Result<ApplyReport, ScanError> {
    let mut result = ApplyReport::default();

    if targets.is_empty() {
        return Ok(result);
    }

    let mut by_file: BTreeMap<&Path, FileUpdates<'_>> = BTreeMap::new();
    for target in targets {
        by_file
            .entry(target.workflow_path.as_path())
            .or_default()
            .targets
            .push(target);
    }
    for workflow in &report.workflows {
        let Some(updates) = by_file.get_mut(workflow.path.as_path()) else {
            continue;
        };
        for reference in &workflow.references {
            if let Some(line) = reference.resolved.located.reference.line {
                updates
                    .by_line
                    .entry(line)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(reference));
            }
        }
    }

    for (workflow_path, updates) in by_file {
        let path = root.join(workflow_path);
        match apply_file(&path, &updates, config, dry_run) {
            Ok((applied, failures)) => {
                result.applied.extend(applied);
                result.failures.extend(failures);
            }
            Err(e) => {
                for target in updates.targets {
                    result.failures.push(ApplyFailure {
                        workflow_path: target.workflow_path.clone(),
                        line: target.line,
                        message: e.to_string(),
                    });
                }
            }
        }
    }

    Ok(result)
}

/// All planned rows as apply targets.
pub fn all_planned_targets(report: &ScanReport) -> Vec<ApplyTarget> {
    report
        .planned_changes()
        .filter_map(|(path, reference)| {
            let line = reference.resolved.located.reference.line?;
            Some(ApplyTarget {
                workflow_path: path.clone(),
                line,
            })
        })
        .collect()
}

fn apply_file(
    path: &Path,
    updates: &FileUpdates<'_>,
    config: &ActioneerConfig,
    dry_run: bool,
) -> Result<(Vec<AppliedChange>, Vec<ApplyFailure>), ScanError> {
    let content = fs::read_to_string(path)?;
    // The text can be unchanged but now belong to a run script or another job.
    let document = parse_workflow(&content).map_err(|error| ScanError::Parse {
        path: path.to_path_buf(),
        error,
    })?;
    let jobs_by_line: HashMap<_, _> = document
        .references
        .into_iter()
        .filter_map(|r| r.line.map(|line| (line, r.job_id)))
        .collect();
    let mut lines: Vec<_> = content.split_inclusive('\n').map(Cow::Borrowed).collect();

    let mut applied = Vec::new();
    let mut failures = Vec::new();

    for target in &updates.targets {
        match apply_one_line(updates, target, &jobs_by_line, &mut lines, config) {
            Ok(change) => applied.push(change),
            Err(message) => failures.push(ApplyFailure {
                workflow_path: target.workflow_path.clone(),
                line: target.line,
                message,
            }),
        }
    }

    if !dry_run && !applied.is_empty() {
        let permissions = fs::metadata(path)?.permissions();
        write_atomic(path, lines.concat().as_bytes(), Some(permissions))?;
    }

    Ok((applied, failures))
}

fn apply_one_line(
    updates: &FileUpdates<'_>,
    target: &ApplyTarget,
    jobs_by_line: &HashMap<u32, String>,
    lines: &mut [Cow<'_, str>],
    config: &ActioneerConfig,
) -> Result<AppliedChange, String> {
    let line_no = target.line;
    let reference = match updates.by_line.get(&line_no) {
        Some(Some(reference)) => *reference,
        Some(None) => return Err(format!("multiple references for line {line_no}")),
        None => return Err(format!("no planned update for line {line_no}")),
    };

    let planned = reference
        .planned
        .as_ref()
        .ok_or_else(|| "reference has no planned change".to_string())?;

    let action_ref = &reference.resolved.located.reference;
    let line_index = usize::try_from(line_no)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .ok_or_else(|| format!("invalid line number {line_no}"))?;

    let line = lines
        .get_mut(line_index)
        .ok_or_else(|| format!("line {line_no} no longer exists"))?;

    let body = line.trim_end_matches([' ', '\t', '\r', '\n']);
    let uses = split(body).ok_or_else(|| format!("line {line_no} is not a uses: line"))?;

    if uses.value != action_ref.raw || jobs_by_line.get(&line_no) != Some(&action_ref.job_id) {
        return Err(format!(
            "line {line_no} changed since scan (expected {:?})",
            action_ref.raw
        ));
    }

    if uses.comment != action_ref.line_comment {
        return Err(format!("comment on line {line_no} changed since scan"));
    }

    let new_value = target_value(action_ref.raw.as_str(), planned);
    let new_comment = target_comment(config.pin, planned, action_ref);
    let mut new_line = join(&uses, &new_value, new_comment);
    // Keep this line's trailing whitespace and terminator (CRLF, LF or none).
    new_line.push_str(&line[body.len()..]);
    *line = Cow::Owned(new_line);

    Ok(AppliedChange {
        workflow_path: target.workflow_path.clone(),
        line: line_no,
        action: action_ref.raw.clone(),
        from: plan_from_label(&reference.resolved, planned),
        to: plan_to_label(planned, config.pin),
    })
}

fn target_value(raw: &str, planned: &PlannedChange) -> String {
    let base = raw
        .rsplit_once('@')
        .map(|(prefix, _)| prefix)
        .unwrap_or(raw);
    format!("{base}@{}", planned.to_ref)
}

impl fmt::Display for ApplyReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.applied.is_empty() && self.failures.is_empty() {
            return write!(f, "no updates applied");
        }
        write!(f, "applied {} update(s)", self.applied.len())?;
        if !self.failures.is_empty() {
            write!(f, ", {} failed", self.failures.len())?;
        }
        Ok(())
    }
}
