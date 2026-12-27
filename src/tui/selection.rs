use std::path::{Path, PathBuf};

use crate::engine::{PinKind, split_source_line};
use crate::scan::{
    ApplyTarget, ScanReport, SourceLines, plan_from_label, rewrite_uses_line, workflow_label,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LinePreview {
    pub(super) before: String,
    pub(super) after: String,
}

/// One planned update within a workflow group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SelectableItem {
    pub(super) line: u32,
    pub(super) action: String,
    pub(super) from_label: String,
    pub(super) to_label: String,
    pub(super) pin_hint: &'static str,
    pub(super) preview: Option<LinePreview>,
    pub(super) selected: bool,
}

/// Planned updates for one workflow file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowGroup {
    pub(super) workflow_path: PathBuf,
    pub(super) collapsed: bool,
    pub(super) items: Vec<SelectableItem>,
}

impl WorkflowGroup {
    pub(super) fn workflow_name(&self) -> &str {
        workflow_label(&self.workflow_path)
    }
}

impl SelectableItem {
    pub(super) fn apply_target(&self, workflow_path: &Path) -> ApplyTarget {
        ApplyTarget {
            workflow_path: workflow_path.to_path_buf(),
            line: self.line,
        }
    }
}

/// Build collapsible workflow groups from a scan report (items start unselected).
pub(super) fn from_report(report: &ScanReport, mut sources: SourceLines) -> Vec<WorkflowGroup> {
    let mut groups: Vec<WorkflowGroup> = Vec::new();

    for (path, reference) in report.planned_changes() {
        let planned = reference.planned.as_ref().unwrap();
        let source = &reference.resolved.located.reference;
        let action = source
            .raw
            .split_once('@')
            .map_or(source.raw.as_str(), |(name, _)| name);
        let line = source.line.unwrap_or(0);
        let preview = sources.get_mut(path).and_then(|lines| {
            let before = lines.remove(&line)?;
            let uses = split_source_line(&before)?;
            let after = rewrite_uses_line(&before, &uses, source, planned);
            Some(LinePreview { before, after })
        });
        let from_sha = matches!(source.pin_kind, PinKind::FullSha | PinKind::ShortSha);
        let pin_hint = if planned.to_comment.is_some() {
            "SHA"
        } else if from_sha {
            "tag"
        } else {
            ""
        };
        let mut from_label = planned
            .from_version
            .clone()
            .unwrap_or_else(|| plan_from_label(&reference.resolved, planned));
        let mut to_label = planned
            .to_comment
            .as_ref()
            .unwrap_or(&planned.to_ref)
            .clone();
        // A re-pin can change the commit without changing the release number.
        if from_label == to_label {
            if from_sha {
                from_label = planned.from_ref.chars().take(8).collect();
            }
            if planned.to_comment.is_some() {
                to_label = planned.to_ref.chars().take(8).collect();
            }
        }
        let item = SelectableItem {
            line,
            action: action.to_owned(),
            from_label,
            to_label,
            pin_hint,
            preview,
            selected: false,
        };

        if let Some(group) = groups.last_mut()
            && group.workflow_path == *path
        {
            group.items.push(item);
        } else {
            groups.push(WorkflowGroup {
                workflow_path: path.clone(),
                collapsed: false,
                items: vec![item],
            });
        }
    }

    groups
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::PathBuf;

    use crate::engine::{ActionReference, CommentMatch, PinKind, ReferenceKind};
    use crate::github::{RefKind, ResolvedRef};
    use crate::scan::{
        LocatedReference, PlanReason, PlannedChange, ReferenceReport, ResolvedReference,
        ScanReport, ScanStats, WorkflowReport,
    };

    use super::*;

    pub(in crate::tui) fn sample_report() -> ScanReport {
        ScanReport {
            workflows: vec![WorkflowReport {
                path: PathBuf::from(".github/workflows/ci.yml"),
                name: Some("CI".into()),
                references: vec![ReferenceReport {
                    resolved: ResolvedReference {
                        located: LocatedReference {
                            workflow_path: PathBuf::from(".github/workflows/ci.yml"),
                            reference: ActionReference {
                                raw: "actions/checkout@v4".into(),
                                kind: ReferenceKind::Action,
                                pin_kind: PinKind::Tag,
                                owner: Some("actions".into()),
                                repo: Some("checkout".into()),
                                subpath: None,
                                git_ref: Some("v4".into()),
                                step_name: None,
                                job_id: "build".into(),
                                job_name: None,
                                step_index: Some(0),
                                line: Some(10),
                                line_comment: None,
                            },
                        },
                        current: ResolvedRef {
                            sha: "a".repeat(40),
                            ref_kind: RefKind::Tag,
                            published_at: None,
                        },
                        comment_match: CommentMatch::NoComment,
                    },
                    issues: vec![],
                    planned: Some(PlannedChange {
                        from_ref: "v4".into(),
                        to_ref: "v4.2.0".into(),
                        from_version: Some("v4".into()),
                        to_sha: "b".repeat(40),
                        to_comment: None,
                        reason: PlanReason::SemverBump {
                            level: "minor".into(),
                        },
                    }),
                }],
            }],
            stats: ScanStats {
                workflows: 1,
                references: 1,
                planned: 1,
                ..Default::default()
            },
        }
    }

    #[test]
    fn from_report_starts_unselected() {
        let groups = from_report(&sample_report(), SourceLines::new());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 1);
        assert!(!groups[0].items[0].selected);
        assert_eq!(groups[0].items[0].action, "actions/checkout");
        assert_eq!(groups[0].items[0].to_label, "v4.2.0");
    }

    #[test]
    fn a_repin_shows_two_distinct_commits_instead_of_the_same_version_twice() {
        let mut report = sample_report();
        let reference = &mut report.workflows[0].references[0];
        reference.resolved.located.reference.pin_kind = PinKind::FullSha;
        let plan = reference.planned.as_mut().unwrap();
        plan.from_ref = "a".repeat(40);
        plan.from_version = Some("v4.2.0".into());
        plan.to_ref = "b".repeat(40);
        plan.to_comment = Some("v4.2.0".into());
        let groups = from_report(&report, SourceLines::new());
        let item = &groups[0].items[0];
        assert_eq!(item.from_label, "aaaaaaaa");
        assert_eq!(item.to_label, "bbbbbbbb");
        assert_eq!(item.pin_hint, "SHA");
    }

    #[test]
    fn from_report_merges_items_in_same_workflow() {
        let mut report = sample_report();
        report.workflows[0].references.push(ReferenceReport {
            resolved: ResolvedReference {
                located: LocatedReference {
                    workflow_path: PathBuf::from(".github/workflows/ci.yml"),
                    reference: ActionReference {
                        raw: "actions/setup-node@v3".into(),
                        kind: ReferenceKind::Action,
                        pin_kind: PinKind::Tag,
                        owner: Some("actions".into()),
                        repo: Some("setup-node".into()),
                        subpath: None,
                        git_ref: Some("v3".into()),
                        step_name: None,
                        job_id: "lint".into(),
                        job_name: None,
                        step_index: Some(1),
                        line: Some(12),
                        line_comment: None,
                    },
                },
                current: ResolvedRef {
                    sha: "c".repeat(40),
                    ref_kind: RefKind::Tag,
                    published_at: None,
                },
                comment_match: CommentMatch::NoComment,
            },
            issues: vec![],
            planned: Some(PlannedChange {
                from_ref: "v3".into(),
                to_ref: "v4.2.0".into(),
                from_version: Some("v3".into()),
                to_sha: "d".repeat(40),
                to_comment: None,
                reason: PlanReason::SemverBump {
                    level: "major".into(),
                },
            }),
        });
        report.stats.planned = 2;

        let groups = from_report(&report, SourceLines::new());

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
    }

    #[test]
    fn from_report_splits_different_workflows() {
        let mut report = sample_report();
        report.workflows.push(WorkflowReport {
            path: PathBuf::from(".github/workflows/lint.yml"),
            name: Some("Lint".into()),
            references: vec![ReferenceReport {
                resolved: ResolvedReference {
                    located: LocatedReference {
                        workflow_path: PathBuf::from(".github/workflows/lint.yml"),
                        reference: ActionReference {
                            raw: "actions/setup-node@v3".into(),
                            kind: ReferenceKind::Action,
                            pin_kind: PinKind::Tag,
                            owner: Some("actions".into()),
                            repo: Some("setup-node".into()),
                            subpath: None,
                            git_ref: Some("v3".into()),
                            step_name: None,
                            job_id: "lint".into(),
                            job_name: None,
                            step_index: Some(0),
                            line: Some(5),
                            line_comment: None,
                        },
                    },
                    current: ResolvedRef {
                        sha: "c".repeat(40),
                        ref_kind: RefKind::Tag,
                        published_at: None,
                    },
                    comment_match: CommentMatch::NoComment,
                },
                issues: vec![],
                planned: Some(PlannedChange {
                    from_ref: "v3".into(),
                    to_ref: "v4.2.0".into(),
                    from_version: Some("v3".into()),
                    to_sha: "d".repeat(40),
                    to_comment: None,
                    reason: PlanReason::SemverBump {
                        level: "major".into(),
                    },
                }),
            }],
        });
        report.stats.planned = 2;

        let groups = from_report(&report, SourceLines::new());

        assert_eq!(groups.len(), 2);
    }
}
