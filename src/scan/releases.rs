//! Parse and rank each repository's releases once for the whole scan.

use std::collections::HashMap;

use semver::Version;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::config::{RelativeDuration, UpdateLevel};
use crate::github::Release;

use super::pin::{TagShape, classify_tag};

#[derive(Default)]
pub(super) struct ReleaseCatalog {
    published_at: HashMap<String, String>,
    stable: Vec<StableRelease>,
}

struct StableRelease {
    tag: String,
    version: Version,
    old_enough: bool,
}

impl ReleaseCatalog {
    pub(super) fn new(releases: Vec<Release>, min_age: Option<RelativeDuration>) -> Self {
        let now = OffsetDateTime::now_utc();
        let mut catalog = Self::default();
        for release in releases {
            if !release.prerelease
                && let TagShape::FullSemver(version) = classify_tag(&release.tag_name)
            {
                let old_enough = min_age.is_none_or(|age| {
                    OffsetDateTime::parse(&release.published_at, &Rfc3339)
                        .is_ok_and(|published| now - published >= age.duration())
                });
                catalog.stable.push(StableRelease {
                    tag: release.tag_name.clone(),
                    version,
                    old_enough,
                });
            }
            catalog
                .published_at
                .insert(release.tag_name, release.published_at);
        }
        catalog
            .stable
            .sort_by(|a, b| b.version.cmp_precedence(&a.version));
        catalog
    }

    pub(super) fn published_at(&self, tag: &str) -> Option<&String> {
        self.published_at.get(tag)
    }

    pub(super) fn exact(&self, tag: &str) -> Option<&str> {
        self.eligible()
            .find(|r| r.tag == tag)
            .map(|r| r.tag.as_str())
    }

    pub(super) fn latest_on_major(&self, major: u64) -> Option<&str> {
        self.eligible()
            .find(|r| r.version.major == major)
            .map(|r| r.tag.as_str())
    }

    pub(super) fn newer(&self, current: &Version, level: UpdateLevel) -> Option<&str> {
        self.eligible()
            .take_while(|r| r.version.cmp_precedence(current).is_gt())
            .find(|r| match level {
                UpdateLevel::Patch => {
                    r.version.major == current.major && r.version.minor == current.minor
                }
                UpdateLevel::Minor => r.version.major == current.major,
                UpdateLevel::Major => true,
            })
            .map(|r| r.tag.as_str())
    }

    fn eligible(&self) -> impl Iterator<Item = &StableRelease> {
        self.stable.iter().filter(|r| r.old_enough)
    }

    /// A major pin can point at a release that is too young to be an update target.
    /// Keep such versions for baseline inference so we never move the pin backwards.
    pub(super) fn versions_on_major(&self, major: u64) -> impl Iterator<Item = (&Version, &str)> {
        self.stable
            .iter()
            .filter(move |r| r.version.major == major)
            .map(|r| (&r.version, r.tag.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            published_at: "2020-06-01T00:00:00Z".into(),
            prerelease: false,
        }
    }

    #[test]
    fn update_levels_pick_the_highest_eligible_release_independent_of_api_order() {
        let mut releases: Vec<_> = [
            "v4.2.1",
            "v5.0.0",
            "v4.1.1",
            "v6.0.0-rc.1",
            "v4.1.2",
            "v4.0.0",
            "v4",
            "6.1.2",
        ]
        .into_iter()
        .map(release)
        .collect();
        releases.push(Release {
            prerelease: true,
            ..release("v4.2.2")
        });
        let catalog = ReleaseCatalog::new(releases, None);
        for (level, expected) in [
            (UpdateLevel::Patch, "v4.1.2"),
            (UpdateLevel::Minor, "v4.2.1"),
            (UpdateLevel::Major, "v5.0.0"),
        ] {
            assert_eq!(catalog.newer(&Version::new(4, 1, 0), level), Some(expected));
        }
    }

    #[test]
    fn build_metadata_is_not_a_version_bump() {
        let catalog = ReleaseCatalog::new(vec![release("v4.1.0+build")], None);
        assert_eq!(
            catalog.newer(&Version::new(4, 1, 0), UpdateLevel::Patch),
            None
        );
    }

    #[test]
    fn young_releases_can_identify_a_major_pin_but_never_become_targets() {
        let young = |tag| Release {
            published_at: "9999-06-01T00:00:00Z".into(),
            ..release(tag)
        };
        let catalog = ReleaseCatalog::new(
            vec![release("v4.1.0"), young("v4.2.0"), young("v5.1.0")],
            Some("7d".parse().unwrap()),
        );
        assert_eq!(catalog.latest_on_major(4), Some("v4.1.0"));
        assert_eq!(catalog.latest_on_major(5), None);
        assert_eq!(catalog.exact("v4.2.0"), None);
        assert_eq!(catalog.versions_on_major(4).next().unwrap().1, "v4.2.0");
    }
}
