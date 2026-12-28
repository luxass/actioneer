//! Parse and rank each repository's releases once for the whole scan.

use std::collections::{HashMap, HashSet};

use semver::Version;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::config::{RelativeDuration, UpdateLevel};
use crate::github::Release;

use super::pin::{VersionLine, VersionPin, classify_tag};

#[derive(Default)]
pub(super) struct ReleaseCatalog {
    published_at: HashMap<String, String>,
    ineligible: HashSet<String>,
    stable: Vec<StableRelease>,
}

struct StableRelease {
    tag: String,
    version: Version,
}

/// The selected release and the largest component that actually changed.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Upgrade<'a> {
    pub(super) tag: &'a str,
    pub(super) level: UpdateLevel,
}

impl StableRelease {
    fn upgrade_from(&self, current: VersionLine) -> Upgrade<'_> {
        let level = if self.version.major != current.major {
            UpdateLevel::Major
        } else if current
            .minor
            .is_some_and(|minor| self.version.minor != minor)
        {
            UpdateLevel::Minor
        } else {
            UpdateLevel::Patch
        };
        Upgrade {
            tag: &self.tag,
            level,
        }
    }
}

impl ReleaseCatalog {
    pub(super) fn new(releases: Vec<Release>, min_age: Option<RelativeDuration>) -> Self {
        let now = OffsetDateTime::now_utc();
        let mut catalog = Self::default();
        for release in releases {
            let old_enough = min_age.is_none_or(|age| {
                OffsetDateTime::parse(&release.published_at, &Rfc3339)
                    .is_ok_and(|published| now - published >= age.duration())
            });
            if release.prerelease || !old_enough {
                catalog.ineligible.insert(release.tag_name.clone());
            }
            if !release.prerelease {
                catalog.add(&release.tag_name);
            }
            catalog
                .published_at
                .insert(release.tag_name, release.published_at);
        }
        catalog.ranked()
    }

    pub(super) fn from_tags<'a>(tags: impl Iterator<Item = &'a String>) -> Self {
        let mut catalog = Self::default();
        for tag in tags {
            catalog.add(tag);
        }
        catalog.ranked()
    }

    fn add(&mut self, tag: &str) {
        if let VersionPin::Exact(version) = classify_tag(tag) {
            self.stable.push(StableRelease {
                tag: tag.to_owned(),
                version,
            });
        }
    }

    fn ranked(mut self) -> Self {
        self.stable.sort_by(|a, b| b.version.cmp(&a.version));
        self
    }

    pub(super) fn published_at(&self, tag: &str) -> Option<&String> {
        self.published_at.get(tag)
    }

    pub(super) fn exact(&self, tag: &str) -> Option<&str> {
        self.eligible()
            .find(|r| r.tag == tag)
            .map(|r| r.tag.as_str())
    }

    pub(super) fn latest_on_line(&self, line: VersionLine) -> Option<&str> {
        self.eligible()
            .find(|r| line.contains(&r.version))
            .map(|r| r.tag.as_str())
    }

    /// A tag kept at its original precision changes only when its line changes.
    pub(super) fn next_line(
        &self,
        line: VersionLine,
        level: UpdateLevel,
    ) -> Option<(Upgrade<'_>, String)> {
        // Before v1, moving to another minor line is not caret-compatible.
        if level == UpdateLevel::Compatible && line.major == 0 {
            return None;
        }
        let target = self.eligible().find(|r| {
            let version = &r.version;
            if version.major != line.major {
                return level == UpdateLevel::Major && version.major > line.major;
            }
            level != UpdateLevel::Patch && line.minor.is_some_and(|m| version.minor > m)
        })?;
        let mut alias = format!("v{}", target.version.major);
        if line.minor.is_some() {
            alias.push_str(&format!(".{}", target.version.minor));
        }
        Some((target.upgrade_from(line), alias))
    }

    pub(super) fn newer(&self, current: &Version, level: UpdateLevel) -> Option<Upgrade<'_>> {
        let line = VersionLine {
            major: current.major,
            minor: Some(current.minor),
        };
        self.eligible()
            .take_while(|r| r.version.cmp_precedence(current).is_gt())
            .find(|r| match level {
                UpdateLevel::Compatible if current.major == 0 => {
                    current.minor != 0 && line.contains(&r.version)
                }
                UpdateLevel::Compatible | UpdateLevel::Minor => r.version.major == current.major,
                UpdateLevel::Patch => line.contains(&r.version),
                UpdateLevel::Major => true,
            })
            .map(|r| r.upgrade_from(line))
    }

    /// A floating alias can have its own publication date or prerelease flag.
    pub(super) fn is_eligible(&self, tag: &str) -> bool {
        !self.ineligible.contains(tag)
    }

    fn eligible(&self) -> impl Iterator<Item = &StableRelease> {
        self.stable.iter().filter(|r| self.is_eligible(&r.tag))
    }

    /// A major pin can point at a release that is too young to be an update target.
    /// Keep such versions for baseline inference so we never move the pin backwards.
    pub(super) fn versions_on_line(
        &self,
        line: VersionLine,
    ) -> impl Iterator<Item = (&Version, &str)> {
        self.stable
            .iter()
            .filter(move |r| line.contains(&r.version))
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
            assert_eq!(
                catalog.newer(&Version::new(4, 1, 0), level),
                Some(Upgrade {
                    tag: expected,
                    level
                })
            );
        }
    }

    #[test]
    fn compatible_follows_the_first_nonzero_version_component() {
        let catalog = ReleaseCatalog::new(
            ["v0.0.2", "v0.1.1", "v0.2.0", "v1.5.0", "v2.0.0"]
                .into_iter()
                .map(release)
                .collect(),
            None,
        );
        for (current, expected) in [
            (Version::new(0, 0, 0), None),
            (Version::new(0, 0, 1), None),
            (Version::new(0, 1, 0), Some("v0.1.1")),
            (Version::new(1, 1, 0), Some("v1.5.0")),
        ] {
            let chosen = catalog.newer(&current, UpdateLevel::Compatible);
            assert_eq!(chosen.map(|upgrade| upgrade.tag), expected, "{current}");
        }
        // From v1 onward, a floating minor tag moves as it does with `minor`.
        let line = |major| VersionLine {
            major,
            minor: Some(1),
        };
        let alias = |major| catalog.next_line(line(major), UpdateLevel::Compatible);
        assert_eq!(alias(1).map(|(_, alias)| alias).as_deref(), Some("v1.5"));
        assert!(alias(0).is_none());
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
        let line = VersionLine {
            major: 4,
            minor: None,
        };
        assert_eq!(catalog.latest_on_line(line), Some("v4.1.0"));
        assert_eq!(
            catalog.latest_on_line(VersionLine {
                major: 5,
                minor: None
            }),
            None
        );
        assert_eq!(catalog.exact("v4.2.0"), None);
        assert_eq!(catalog.versions_on_line(line).next().unwrap().1, "v4.2.0");
    }
}
