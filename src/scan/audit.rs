//! Audit rules applied to resolved references.

use crate::config::{ActioneerConfig, PinMode, RelativeDuration, UpdateLevel};
use crate::engine::{AuditTier, CommentMatch, PinKind, ReferenceKind};
use crate::github::ResolvedRef;

use super::CommentTagResolution;
use super::pin::{VersionLine, VersionPin, classify_tag, written_version_tag};
use super::releases::ReleaseCatalog;
use super::types::{AuditIssue, ResolvedReference};

/// Evaluate audit rules for one reference.
pub(super) fn evaluate(
    resolved: &ResolvedReference,
    releases: &ReleaseCatalog,
    config: &ActioneerConfig,
    comment_tag_resolution: &CommentTagResolution,
) -> Vec<AuditIssue> {
    let reference = &resolved.located.reference;
    let mut issues = Vec::new();

    if reference.is_local_reusable_workflow() {
        return issues;
    }

    if reference.kind.audit_tier() == AuditTier::Secondary {
        issues.push(AuditIssue::SecondaryReference {
            reference_kind: reference.kind.to_string(),
        });
        return issues;
    }

    if reference.pin_kind == PinKind::Branch {
        if config.skip_branches {
            issues.push(AuditIssue::SkippedBranch);
        } else {
            issues.push(AuditIssue::MutableBranch);
        }
    }

    if reference.pin_kind == PinKind::ShortSha {
        issues.push(AuditIssue::ShortSha);
    }

    if config.pin == PinMode::Sha
        && !matches!(reference.pin_kind, PinKind::FullSha)
        && matches!(
            reference.kind,
            ReferenceKind::Action | ReferenceKind::ReusableWorkflow
        )
    {
        issues.push(AuditIssue::NotShaPinned);
    }

    if reference.pin_kind == PinKind::Tag
        && let Some(git_ref) = reference.git_ref.as_deref()
        && matches!(
            classify_tag(git_ref),
            VersionPin::Floating(VersionLine { minor: None, .. })
        )
    {
        issues.push(AuditIssue::FloatingMajorPin {
            pin: git_ref.to_string(),
        });
    }

    check_sha_provenance(resolved, comment_tag_resolution, &mut issues);
    check_comment_semantics(resolved, &mut issues);

    if let Some(min_age) = config.min_release_age
        && let Some(too_young) = check_release_age(&resolved.current, min_age)
    {
        issues.push(too_young);
    }

    if reference.is_updatable() {
        check_update_blocked_by_config(resolved, releases, config, &mut issues);
    }

    issues
}

fn check_sha_provenance(
    resolved: &ResolvedReference,
    comment_tag_resolution: &CommentTagResolution,
    issues: &mut Vec<AuditIssue>,
) {
    if !matches!(
        resolved.located.reference.pin_kind,
        PinKind::FullSha | PinKind::ShortSha
    ) {
        return;
    }

    let current_sha = &resolved.current.sha;
    match comment_tag_resolution {
        CommentTagResolution::Failed { message } => {
            issues.push(AuditIssue::ResolutionFailed {
                message: format!("failed to resolve SHA provenance comment {message}"),
            });
        }
        _ if current_sha.is_empty() => {}
        CommentTagResolution::Resolved { tag, sha } if !sha.eq_ignore_ascii_case(current_sha) => {
            issues.push(AuditIssue::ShaCommentMismatch {
                comment: tag.clone(),
                expected_sha: sha.clone(),
            });
        }
        CommentTagResolution::Resolved { .. } => {}
        CommentTagResolution::NotApplicable => {
            issues.push(AuditIssue::ShaProvenanceUnverifiable {
                sha: current_sha.clone(),
            });
        }
    }
}

fn check_comment_semantics(resolved: &ResolvedReference, issues: &mut Vec<AuditIssue>) {
    let reference = &resolved.located.reference;

    if !matches!(reference.pin_kind, PinKind::FullSha | PinKind::ShortSha)
        && reference.comment_version().is_some()
        && let CommentMatch::Mismatch { comment, expected } = &resolved.comment_match
    {
        issues.push(AuditIssue::CommentMismatch {
            comment: comment.clone(),
            expected: expected.clone(),
        });
    }
}

fn check_update_blocked_by_config(
    resolved: &ResolvedReference,
    releases: &ReleaseCatalog,
    config: &ActioneerConfig,
    issues: &mut Vec<AuditIssue>,
) {
    if config.update == UpdateLevel::Major {
        return;
    }
    let reference = &resolved.located.reference;
    let Some(current) = written_version_tag(reference) else {
        return;
    };
    let pin = classify_tag(current);
    let newer = |level| match &pin {
        VersionPin::Exact(version) => releases.newer(version, level),
        VersionPin::Floating(line)
            if config.pin == PinMode::Auto && reference.pin_kind == PinKind::Tag =>
        {
            releases.next_line(*line, level).map(|(upgrade, _)| upgrade)
        }
        _ => None,
    };
    if newer(config.update).is_none()
        && let Some(latest) = newer(UpdateLevel::Major)
    {
        issues.push(AuditIssue::UpdateBlockedByConfig {
            current_version: current.to_owned(),
            available_version: latest.tag.to_owned(),
            update_level: config.update.to_string(),
        });
    }
}

fn check_release_age(current: &ResolvedRef, min_age: RelativeDuration) -> Option<AuditIssue> {
    let published_at = current.published_at.as_deref()?;
    let published =
        time::OffsetDateTime::parse(published_at, &time::format_description::well_known::Rfc3339)
            .ok()?;
    let now = time::OffsetDateTime::now_utc();
    let min_duration = min_age.duration();
    let age = now - published;
    if age < min_duration {
        return Some(AuditIssue::ReleaseTooYoung {
            min_age: min_age.to_string(),
            published_at: published_at.to_string(),
        });
    }
    None
}

pub fn blocks_update(issues: &[AuditIssue]) -> bool {
    issues.iter().any(|issue| {
        matches!(
            issue,
            AuditIssue::ReleaseTooYoung { .. }
                | AuditIssue::SkippedBranch
                | AuditIssue::ResolutionFailed { .. }
        )
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::{ActioneerConfig, PinMode, UpdateLevel};
    use crate::engine::{ActionReference, CommentMatch, PinKind, ReferenceKind};
    use crate::github::{RefKind, Release, ResolvedRef};
    use crate::scan::types::{LocatedReference, ResolvedReference};

    use super::*;

    fn releases() -> ReleaseCatalog {
        ReleaseCatalog::new(
            vec![
                Release {
                    tag_name: "v4.1.0".into(),
                    published_at: "2020-06-01T00:00:00Z".into(),
                    prerelease: false,
                },
                Release {
                    tag_name: "v4.2.0".into(),
                    published_at: "2021-06-01T00:00:00Z".into(),
                    prerelease: false,
                },
            ],
            None,
        )
    }

    fn action_ref(
        pin_kind: PinKind,
        git_ref: &str,
        line_comment: Option<&str>,
        kind: ReferenceKind,
    ) -> ResolvedReference {
        ResolvedReference {
            located: LocatedReference {
                workflow_path: PathBuf::from(".github/workflows/ci.yml"),
                reference: ActionReference {
                    raw: format!("actions/checkout@{git_ref}"),
                    kind,
                    pin_kind,
                    owner: Some("actions".into()),
                    repo: Some("checkout".into()),
                    subpath: None,
                    git_ref: Some(git_ref.into()),
                    step_name: None,
                    job_id: "build".into(),
                    job_name: None,
                    step_index: Some(0),
                    line: Some(10),
                    line_comment: line_comment.map(str::to_string),
                },
            },
            current: ResolvedRef {
                sha: "a".repeat(40),
                ref_kind: RefKind::Tag,
                published_at: Some("2020-01-01T00:00:00Z".into()),
            },
            comment_match: CommentMatch::NoComment,
        }
    }

    #[test]
    fn branch_pin_is_mutable() {
        let resolved = action_ref(PinKind::Branch, "main", None, ReferenceKind::Action);
        let issues = evaluate(
            &resolved,
            &ReleaseCatalog::default(),
            &ActioneerConfig::default(),
            &CommentTagResolution::NotApplicable,
        );
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, AuditIssue::MutableBranch))
        );
    }

    #[test]
    fn major_only_tag_is_floating() {
        let resolved = action_ref(PinKind::Tag, "v4", None, ReferenceKind::Action);
        let issues = evaluate(
            &resolved,
            &ReleaseCatalog::default(),
            &ActioneerConfig::default(),
            &CommentTagResolution::NotApplicable,
        );
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, AuditIssue::FloatingMajorPin { .. }))
        );
    }

    #[test]
    fn sha_comment_matching_release_has_no_mismatch() {
        let sha = "a".repeat(40);
        let mut resolved = action_ref(
            PinKind::FullSha,
            &sha,
            Some("v4.2.0"),
            ReferenceKind::Action,
        );
        resolved.current.sha = sha.clone();
        resolved.comment_match = CommentMatch::Match;

        let issues = evaluate(
            &resolved,
            &releases(),
            &ActioneerConfig::default(),
            &CommentTagResolution::Resolved {
                tag: "v4.2.0".into(),
                sha: sha.clone(),
            },
        );
        assert!(issues.is_empty());
    }

    #[test]
    fn sha_major_only_comment_has_unverifiable_provenance() {
        let sha = "a".repeat(40);
        let mut resolved = action_ref(PinKind::FullSha, &sha, Some("v4"), ReferenceKind::Action);
        resolved.current.sha = sha;
        resolved.comment_match = CommentMatch::Match;

        let issues = evaluate(
            &resolved,
            &releases(),
            &ActioneerConfig::default(),
            &CommentTagResolution::NotApplicable,
        );
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, AuditIssue::ShaProvenanceUnverifiable { .. }))
        );
    }

    #[test]
    fn sha_comment_mismatch_carries_expected_sha() {
        let sha = "a".repeat(40);
        let other = "b".repeat(40);
        let mut resolved = action_ref(
            PinKind::FullSha,
            &sha,
            Some("v4.2.0"),
            ReferenceKind::Action,
        );
        resolved.current.sha = sha;

        let issues = evaluate(
            &resolved,
            &releases(),
            &ActioneerConfig::default(),
            &CommentTagResolution::Resolved {
                tag: "v4.2.0".into(),
                sha: other.clone(),
            },
        );
        assert!(issues.iter().any(|issue| matches!(
            issue,
            AuditIssue::ShaCommentMismatch {
                comment,
                expected_sha,
            } if comment == "v4.2.0" && expected_sha == &other
        )));
    }

    #[test]
    fn update_blocked_by_config_when_patch_level_blocks_minor() {
        let resolved = action_ref(PinKind::Tag, "v4.1.0", None, ReferenceKind::Action);
        let config = ActioneerConfig {
            update: UpdateLevel::Patch,
            ..Default::default()
        };
        let issues = evaluate(
            &resolved,
            &releases(),
            &config,
            &CommentTagResolution::NotApplicable,
        );
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, AuditIssue::UpdateBlockedByConfig { .. }))
        );
    }

    #[test]
    fn sha_mode_flags_tag_pin() {
        let resolved = action_ref(PinKind::Tag, "v4", None, ReferenceKind::Action);
        let config = ActioneerConfig {
            pin: PinMode::Sha,
            ..Default::default()
        };
        let issues = evaluate(
            &resolved,
            &ReleaseCatalog::default(),
            &config,
            &CommentTagResolution::NotApplicable,
        );
        assert!(issues.iter().any(|i| matches!(i, AuditIssue::NotShaPinned)));
    }
}
