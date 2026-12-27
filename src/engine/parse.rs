//! YAML deserialization and reference extraction.
//!
//! This module owns the internal `Raw*` types used only for serde deserialization
//! and the line-number scan. None of the `Raw*` types are part of the public API.

use std::borrow::Cow;
use std::collections::HashMap;

use indexmap::IndexMap;
use serde::Deserialize;

use super::{
    ActionReference, ParseError, QuoteStyle, WorkflowDocument, reference::parse_uses,
    split_source_line,
};

/// Parse a GitHub Actions workflow or action manifest from its raw YAML content.
///
/// Returns a [`WorkflowDocument`] with job and step `uses:` references in document
/// order. Composite action steps use `runs` as their job ID.
///
/// # Errors
///
/// Returns [`ParseError::Yaml`] for invalid YAML or a field of the wrong type.
/// The parser ignores unknown keys.
pub fn parse_workflow(content: &str) -> Result<WorkflowDocument, ParseError> {
    let raw: RawWorkflow = serde_yaml::from_str(content)?;
    let composite = raw.runs.and_then(RawRuns::into_composite_job);
    let mut references = Vec::new();

    // serde_yaml borrows plain and unescaped quoted scalars from the input.
    // Match their positions, not their text: an identical string can occur in
    // another step, a run script or a comment. Never guess for owned values.
    let mut positions = HashMap::new();
    for (job_id, job) in raw.jobs.into_iter().chain(composite) {
        let mut push = |uses: RawUses<'_>, step_index, step_name| {
            if let Cow::Borrowed(value) = &uses.0 {
                positions
                    .entry(value.as_ptr().addr())
                    .and_modify(|slot| *slot = None) // More than one use of a YAML anchor.
                    .or_insert(Some(references.len()));
            }
            let parsed = parse_uses(&uses.0);
            references.push(ActionReference {
                raw: uses.0.into_owned(),
                kind: parsed.kind,
                pin_kind: parsed.pin_kind,
                owner: parsed.owner,
                repo: parsed.repo,
                subpath: parsed.subpath,
                git_ref: parsed.git_ref,
                step_name,
                job_id: job_id.clone(),
                job_name: job.name.clone(),
                step_index,
                line: None,
                line_comment: None,
            });
        };
        if let Some(uses) = job.uses {
            push(uses, None, None);
        }
        for (index, step) in job.steps.into_iter().enumerate() {
            if let Some(uses) = step.uses {
                push(uses, Some(index), step.name);
            }
        }
    }

    for (line_no, line) in (1..=u32::MAX).zip(content.lines()) {
        let Some(uses) = split_source_line(line) else {
            continue;
        };
        let start = uses.head.len() + usize::from(uses.quote != QuoteStyle::None);
        let position = line[start..].as_ptr().addr();
        if let Some(&Some(index)) = positions.get(&position) {
            let reference = &mut references[index];
            if reference.raw == uses.value {
                reference.line = Some(line_no);
                reference.line_comment = uses.comment;
            }
        }
    }

    Ok(WorkflowDocument {
        name: raw.name,
        references,
    })
}

#[derive(Deserialize)]
struct RawWorkflow<'a> {
    name: Option<String>,
    #[serde(default, borrow)]
    jobs: IndexMap<String, RawJob<'a>>,
    #[serde(borrow)]
    runs: Option<RawRuns<'a>>,
}

#[derive(Deserialize)]
struct RawRuns<'a> {
    using: Option<String>,
    #[serde(default, borrow)]
    steps: Vec<RawStep<'a>>,
}

impl<'a> RawRuns<'a> {
    fn into_composite_job(self) -> Option<(String, RawJob<'a>)> {
        if self.using.as_deref() != Some("composite") {
            return None;
        }
        let job = RawJob {
            name: None,
            uses: None,
            steps: self.steps,
        };
        Some(("runs".to_owned(), job))
    }
}

#[derive(Deserialize)]
struct RawJob<'a> {
    name: Option<String>,
    #[serde(borrow)]
    uses: Option<RawUses<'a>>,
    #[serde(default, borrow)]
    steps: Vec<RawStep<'a>>,
}

#[derive(Deserialize)]
struct RawStep<'a> {
    name: Option<String>,
    #[serde(borrow)]
    uses: Option<RawUses<'a>>,
}

#[derive(Deserialize)]
#[serde(transparent)]
struct RawUses<'a>(#[serde(borrow)] Cow<'a, str>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlocatable_reference_does_not_hide_later_repeated_uses() {
        let doc = parse_workflow(concat!(
            "jobs:\n  test:\n    steps:\n",
            "      - uses: \"actions/checkout@v\\u0034\"\n",
            "      - uses: actions/checkout@v4 # first\r\n",
            "      - name: Again\n",
            "        uses: 'actions/checkout@v4' # second",
        ))
        .unwrap();
        let refs = doc.references;
        assert_eq!(refs[0].line, None);
        assert_eq!(refs[1].line, Some(5));
        assert_eq!(refs[1].line_comment.as_deref(), Some("first"));
        assert_eq!(refs[2].line, Some(7));
        assert_eq!(refs[2].line_comment.as_deref(), Some("second"));
    }

    #[test]
    fn source_positions_distinguish_flow_mappings_scripts_and_repeated_values() {
        let doc = parse_workflow(concat!(
            "jobs:\n  test:\n    steps:\n",
            "      - { uses: actions/cache@v4 }\n",
            "      - uses: actions/cache@v4 # real\n",
            "      - run: |\n",
            "          uses: actions/checkout@v4\n",
            "      - uses: actions/checkout@v4\n",
            "      - uses: actions/setup-node@v4\n",
        ))
        .unwrap();
        assert_eq!(doc.references[0].line, Some(4));
        assert_eq!(doc.references[1].line, Some(5));
        assert_eq!(doc.references[1].line_comment.as_deref(), Some("real"));
        assert_eq!(doc.references[2].line, Some(8));
        assert_eq!(doc.references[3].line, Some(9));
    }
}
