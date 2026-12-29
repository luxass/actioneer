//! Update planning from GitHub releases and config.

use semver::Version;

use crate::config::{ActioneerConfig, PinMode, UpdateLevel};
use crate::engine::PinKind;

use super::audit::blocks_update;
use super::pin::{VersionLine, VersionPin, version_baseline, would_change, written_version_tag};
use super::releases::{ReleaseCatalog, Upgrade};
use super::repository::{LookupFailure, Repository};
use super::types::{AuditIssue, PlanReason, PlannedChange, ResolvedReference};

pub(super) fn propose(
    resolved: &ResolvedReference,
    releases: &ReleaseCatalog,
    config: &ActioneerConfig,
    repository: &mut Repository<'_>,
    issues: &[AuditIssue],
) -> Result<Option<PlannedChange>, LookupFailure> {
    let reference = &resolved.located.reference;
    if !reference.is_updatable() || resolved.current.sha.is_empty() || blocks_update(issues) {
        return Ok(None);
    }

    let mismatch = issues.iter().find_map(|issue| match issue {
        AuditIssue::ShaCommentMismatch { comment, .. } => Some(comment.as_str()),
        _ => None,
    });
    let pin_sha = match config.pin {
        PinMode::Sha => true,
        PinMode::Tag => false,
        PinMode::Auto => matches!(reference.pin_kind, PinKind::FullSha | PinKind::ShortSha),
    };
    let candidate = match (mismatch, version_baseline(reference)) {
        // Never use an incorrect provenance comment as a baseline for a bump.
        (Some(comment), _) => releases.exact(comment).map(|tag| (tag.to_owned(), None)),
        (_, VersionPin::Unknown) => None,
        (_, VersionPin::Exact(current)) => releases
            .newer(&current, config.update)
            .map(bump_target)
            .or_else(|| {
                // A current tag or abbreviated commit may still need a full SHA.
                if pin_sha && reference.pin_kind != PinKind::FullSha {
                    let tag = releases.exact(written_version_tag(reference)?)?;
                    Some((tag.to_owned(), None))
                } else {
                    None
                }
            }),
        (_, VersionPin::Floating(line)) if config.pin == PinMode::Auto && !pin_sha => {
            let Some((upgrade, alias)) = releases.next_line(line, config.update) else {
                return Ok(None);
            };
            let tag = verified_alias(repository, releases, upgrade.tag, alias)?;
            Some((tag, Some(upgrade.level)))
        }
        (_, VersionPin::Floating(line)) => line_target(
            &resolved.current.sha,
            releases,
            config.update,
            repository,
            line,
        )?,
    };
    let Some((tag, bump)) = candidate else {
        return Ok(None);
    };
    let target = repository.resolve(&tag)?;
    let (to_ref, to_comment) = if pin_sha {
        (target.sha.clone(), Some(tag))
    } else {
        (tag, None)
    };
    let same_commit = target.sha.eq_ignore_ascii_case(&resolved.current.sha);
    let reason = if mismatch.is_some() {
        PlanReason::RePinSha
    } else if let Some(level) = bump
        && !same_commit
    {
        PlanReason::SemverBump {
            level: level.to_string(),
        }
    } else if pin_sha && reference.pin_kind != PinKind::FullSha {
        PlanReason::PinToSha
    } else {
        PlanReason::AlreadyUpToDate
    };
    let planned = PlannedChange {
        from_ref: reference.git_ref.clone().unwrap_or_default(),
        to_ref,
        from_version: written_version_tag(reference).map(str::to_owned),
        to_sha: target.sha,
        to_comment,
        reason,
    };
    Ok(would_change(reference, &planned).then_some(planned))
}

fn bump_target(upgrade: Upgrade<'_>) -> (String, Option<UpdateLevel>) {
    (upgrade.tag.to_owned(), Some(upgrade.level))
}

/// Keep the original precision only when the alias points to the chosen release.
fn verified_alias(
    repository: &mut Repository<'_>,
    releases: &ReleaseCatalog,
    tag: &str,
    alias: String,
) -> Result<String, LookupFailure> {
    if !releases.is_eligible(&alias) {
        return Ok(tag.to_owned());
    }
    let target = repository.resolve(tag)?;
    match repository.resolve(&alias) {
        Ok(actual) if actual.sha.eq_ignore_ascii_case(&target.sha) => Ok(alias),
        Ok(_) | Err(LookupFailure::Unavailable(_)) => Ok(tag.to_owned()),
        Err(error) => Err(error),
    }
}

fn line_target(
    current_sha: &str,
    releases: &ReleaseCatalog,
    update: UpdateLevel,
    repository: &mut Repository<'_>,
    line: VersionLine,
) -> Result<Option<(String, Option<UpdateLevel>)>, LookupFailure> {
    let Some(latest) = releases.latest_on_line(line) else {
        return Ok(None);
    };
    if current_sha.eq_ignore_ascii_case(&repository.resolve(latest)?.sha) {
        return Ok(Some((latest.to_owned(), None)));
    }
    let Some(current) = infer_version_on_line(current_sha, releases, line, repository)? else {
        // The major-line ref may be ahead of every published release. Never
        // invent a baseline and accidentally downgrade it to an older commit.
        return Ok(None);
    };
    // Respect both the written line and the policy for the inferred version.
    let level = match update {
        UpdateLevel::Compatible if current.major == 0 => UpdateLevel::Compatible,
        UpdateLevel::Patch => UpdateLevel::Patch,
        _ if line.minor.is_some() => UpdateLevel::Patch,
        _ => UpdateLevel::Minor,
    };
    let newer = releases.newer(&current, level).map(bump_target);
    // Without an allowed update, still expand the pin to the release it points to.
    Ok(newer.or_else(|| Some((releases.exact(&format!("v{current}"))?.to_owned(), None))))
}

/// Resolve newest first and stop as soon as the current SHA is identified.
fn infer_version_on_line(
    sha: &str,
    releases: &ReleaseCatalog,
    line: VersionLine,
    repository: &mut Repository<'_>,
) -> Result<Option<Version>, LookupFailure> {
    let key = (line, sha.to_ascii_lowercase());
    if let Some(cached) = repository.versions.get(&key) {
        return Ok(cached.clone());
    }
    for (version, tag) in releases.versions_on_line(line) {
        let resolved = repository.resolve(tag)?;
        let matches = resolved.sha.eq_ignore_ascii_case(sha);
        repository
            .versions
            .entry((line, resolved.sha.to_ascii_lowercase()))
            .or_insert_with(|| Some(version.clone()));
        if matches {
            return Ok(Some(version.clone()));
        }
    }
    repository.versions.insert(key, None);
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use crate::cache::resolve_cache_dir_with;
    use crate::config::{ActioneerConfig, DurationUnit, PinMode, RelativeDuration, UpdateLevel};
    use crate::engine::{ActionReference, CommentMatch, PinKind, ReferenceKind};
    use crate::github::{CacheEntry, GitHubClient, RefKind, Release, ResolvedRef};
    use crate::scan::types::{LocatedReference, ResolvedReference};

    use super::*;

    fn releases() -> Vec<Release> {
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
        ]
    }

    fn sha_b() -> String {
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()
    }

    fn seed_tag_cache(dir: &TempDir, tag: &str, sha: &str) {
        let cache = resolve_cache_dir_with(Some(dir.path().to_str().unwrap())).unwrap();
        let path = cache
            .path()
            .join("github/actions/checkout/refs/tags")
            .join(format!("{tag}.json"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let entry = CacheEntry {
            sha: sha.to_string(),
            ref_kind: "tag".into(),
            published_at: Some("2020-01-01T00:00:00Z".into()),
            fetched_at: 1_700_000_000,
        };
        fs::write(&path, serde_json::to_vec_pretty(&entry).unwrap()).unwrap();
    }

    fn offline_client(dir: &TempDir) -> GitHubClient {
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        GitHubClient::new(
            &config,
            resolve_cache_dir_with(Some(dir.path().to_str().unwrap())),
        )
    }

    fn tag_ref(git_ref: &str) -> ResolvedReference {
        ResolvedReference {
            located: LocatedReference {
                workflow_path: PathBuf::from(".github/workflows/ci.yml"),
                reference: ActionReference {
                    raw: format!("actions/checkout@{git_ref}"),
                    kind: ReferenceKind::Action,
                    pin_kind: PinKind::Tag,
                    owner: Some("actions".into()),
                    repo: Some("checkout".into()),
                    subpath: None,
                    git_ref: Some(git_ref.into()),
                    step_name: None,
                    job_id: "build".into(),
                    job_name: None,
                    step_index: Some(0),
                    line: Some(10),
                    line_comment: None,
                },
            },
            current: ResolvedRef {
                sha: sha_b(),
                ref_kind: RefKind::Tag,
                published_at: Some("2020-01-01T00:00:00Z".into()),
            },
            comment_match: CommentMatch::NoComment,
        }
    }

    fn sha_ref(sha: &str, comment: &str) -> ResolvedReference {
        let mut resolved = tag_ref(sha);
        resolved.located.reference.raw = format!("actions/checkout@{sha} # {comment}");
        resolved.located.reference.pin_kind = PinKind::FullSha;
        resolved.located.reference.line_comment = Some(comment.into());
        resolved.current.sha = sha.into();
        resolved.current.ref_kind = RefKind::Sha;
        resolved
    }

    #[test]
    fn lagging_major_pin_stays_on_its_line_even_if_a_new_major_exists() {
        let dir = TempDir::new().unwrap();
        seed_tag_cache(&dir, "v4.1.0", &sha_b());
        seed_tag_cache(&dir, "v4.2.0", &"c".repeat(40));
        let mut available = releases();
        available.push(Release {
            tag_name: "v5.0.0".into(),
            published_at: "2022-01-01T00:00:00Z".into(),
            prerelease: false,
        });
        let config = ActioneerConfig {
            pin: PinMode::Tag,
            update: UpdateLevel::Major,
            offline: true,
            ..Default::default()
        };
        let client = offline_client(&dir);
        let resolved = tag_ref("v4");
        let mut ctx = Repository::new(&client, "actions", "checkout");

        let planned = propose(
            &resolved,
            &ReleaseCatalog::new(available, None),
            &config,
            &mut ctx,
            &[],
        )
        .unwrap()
        .unwrap();

        assert_eq!(planned.from_version.as_deref(), Some("v4"));
        assert_eq!(planned.to_ref, "v4.2.0");
    }

    #[test]
    fn major_pin_with_no_matching_release_never_downgrades_to_guessed_version() {
        let dir = TempDir::new().unwrap();
        seed_tag_cache(&dir, "v4.1.0", &"a".repeat(40));
        seed_tag_cache(&dir, "v4.2.0", &"c".repeat(40));
        let config = ActioneerConfig {
            offline: true,
            ..Default::default()
        };
        let client = offline_client(&dir);
        let mut repo = Repository::new(&client, "actions", "checkout");
        assert_eq!(
            propose(
                &tag_ref("v4"),
                &ReleaseCatalog::new(releases(), None),
                &config,
                &mut repo,
                &[]
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn major_only_same_sha_still_plans_normalization() {
        let dir = TempDir::new().unwrap();
        seed_tag_cache(&dir, "v4.2.0", &sha_b());

        let config = ActioneerConfig {
            pin: PinMode::Tag,
            update: UpdateLevel::Minor,
            offline: true,
            ..Default::default()
        };
        let client = offline_client(&dir);
        let resolved = tag_ref("v4");
        let mut ctx = Repository::new(&client, "actions", "checkout");

        assert!(
            propose(
                &resolved,
                &ReleaseCatalog::new(releases(), None),
                &config,
                &mut ctx,
                &[]
            )
            .unwrap()
            .is_some()
        );
    }

    #[test]
    fn mismatch_remediation_respects_release_safety_filters() {
        let dir = TempDir::new().unwrap();
        seed_tag_cache(&dir, "v4.2.0", &sha_b());

        let config = ActioneerConfig {
            offline: true,
            min_release_age: Some(RelativeDuration {
                amount: 1,
                unit: DurationUnit::Days,
            }),
            ..Default::default()
        };
        let client = offline_client(&dir);
        let resolved = sha_ref("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "v4.2.0");
        let issues = vec![AuditIssue::ShaCommentMismatch {
            comment: "v4.2.0".into(),
            expected_sha: sha_b(),
        }];
        let mut ctx = Repository::new(&client, "actions", "checkout");

        let too_young = Release {
            tag_name: "v4.2.0".into(),
            published_at: "2999-01-01T00:00:00Z".into(),
            prerelease: false,
        };
        assert!(
            propose(
                &resolved,
                &ReleaseCatalog::new(vec![too_young], config.min_release_age),
                &config,
                &mut ctx,
                &issues
            )
            .unwrap()
            .is_none()
        );

        let prerelease = Release {
            tag_name: "v4.2.0".into(),
            published_at: "2020-01-01T00:00:00Z".into(),
            prerelease: true,
        };
        assert!(
            propose(
                &resolved,
                &ReleaseCatalog::new(vec![prerelease], config.min_release_age),
                &config,
                &mut ctx,
                &issues
            )
            .unwrap()
            .is_none()
        );
    }
}
