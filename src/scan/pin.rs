//! Pin classification and target-line construction for audit and plan.

use crate::engine::{ActionReference, PinKind};

use super::types::PlannedChange;

pub(super) use crate::engine::{VersionLine, VersionPin, classify_tag};

/// Human notes after a version are not part of the Git ref.
pub(super) fn written_version_tag(reference: &ActionReference) -> Option<&str> {
    match reference.pin_kind {
        PinKind::Tag => reference.git_ref.as_deref(),
        PinKind::FullSha | PinKind::ShortSha => reference.comment_version(),
        _ => None,
    }
}

pub(super) fn version_baseline(reference: &ActionReference) -> VersionPin {
    written_version_tag(reference).map_or(VersionPin::Unknown, classify_tag)
}

/// Replace only a leading version. A note without a version stays verbatim.
pub(super) fn target_comment(
    reference: &ActionReference,
    planned: &PlannedChange,
) -> Option<String> {
    let note = reference.line_comment.as_deref().unwrap_or_default();
    if let Some(old) = reference.comment_version() {
        let tag = planned.to_comment.as_ref().unwrap_or(&planned.to_ref);
        return Some(format!("{tag}{}", &note[old.len()..]));
    }
    let tag = planned.to_comment.as_ref()?;
    Some(if note.is_empty() {
        tag.clone()
    } else {
        format!("{tag} {note}")
    })
}

pub(super) fn would_change(reference: &ActionReference, planned: &PlannedChange) -> bool {
    reference.git_ref.as_deref() != Some(&planned.to_ref)
        || target_comment(reference, planned)
            .is_some_and(|text| Some(&text) != reference.line_comment.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;

    #[test]
    fn classify_major_only_and_full_semver() {
        assert_eq!(
            classify_tag("v4"),
            VersionPin::Floating(VersionLine {
                major: 4,
                minor: None
            })
        );
        assert_eq!(
            classify_tag("v4.1"),
            VersionPin::Floating(VersionLine {
                major: 4,
                minor: Some(1)
            })
        );
        for invalid in ["v4.", "v4.1.0-rc.2", "4.1.0", "v4.1.2.3", "vnext"] {
            assert_eq!(classify_tag(invalid), VersionPin::Unknown);
        }
        assert_eq!(
            classify_tag("v4.2.0"),
            VersionPin::Exact(Version::new(4, 2, 0))
        );
    }

    #[test]
    fn baseline_from_written_pin() {
        let reference = ActionReference {
            raw: "actions/checkout@v4.1.0".into(),
            kind: crate::engine::ReferenceKind::Action,
            pin_kind: PinKind::Tag,
            owner: Some("actions".into()),
            repo: Some("checkout".into()),
            subpath: None,
            git_ref: Some("v4.1.0".into()),
            step_name: None,
            job_id: "build".into(),
            job_name: None,
            step_index: Some(0),
            line: Some(10),
            line_comment: None,
        };
        assert_eq!(
            version_baseline(&reference),
            VersionPin::Exact(Version::new(4, 1, 0))
        );
    }

    #[test]
    fn would_change_normalizes_major_only_tag() {
        let reference = ActionReference {
            raw: "actions/checkout@v4".into(),
            kind: crate::engine::ReferenceKind::Action,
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
        };
        let planned = PlannedChange {
            from_ref: "v4".into(),
            to_ref: "v4.2.0".into(),
            from_version: Some("v4".into()),
            to_sha: "b".repeat(40),
            to_comment: None,
            reason: super::super::types::PlanReason::SemverBump {
                level: "minor".into(),
            },
        };
        assert!(would_change(&reference, &planned));
    }
}
