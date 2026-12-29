//! Patterns for remote action and reusable workflow references.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, de::Error};

use super::ActioneerConfig;
use crate::engine::ActionReference;

/// An `owner/repo` or `owner/repo/subpath` pattern without a Git ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSelector {
    owner: String,
    repo: String,
    subpath: Option<String>,
}

impl FromStr for ActionSelector {
    type Err = String;

    fn from_str(pattern: &str) -> Result<Self, Self::Err> {
        let invalid = || {
            format!(
                "invalid action selector {pattern:?}: expected owner/repo or owner/repo/subpath without @ref"
            )
        };
        let (owner, rest) = pattern.split_once('/').ok_or_else(invalid)?;
        // A workflow path such as .github/workflows/ci.yml is not a remote name.
        if owner.starts_with('.')
            || pattern.split('/').any(|part| {
                matches!(part, "" | "." | "..")
                    || !part.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'*')
                    })
            })
        {
            return Err(invalid());
        }
        let (repo, subpath) = rest
            .split_once('/')
            .map_or((rest, None), |(repo, path)| (repo, Some(path.to_owned())));
        Ok(Self {
            owner: owner.to_ascii_lowercase(),
            repo: repo.to_ascii_lowercase(),
            subpath,
        })
    }
}

impl fmt::Display for ActionSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)?;
        match &self.subpath {
            Some(path) => write!(f, "/{path}"),
            None => Ok(()),
        }
    }
}

impl ActionSelector {
    /// Local calls and Docker images have no repository, so they never match.
    pub(crate) fn matches(&self, reference: &ActionReference) -> bool {
        let (Some(owner), Some(repo)) = (&reference.owner, &reference.repo) else {
            return false;
        };
        wildcard_matches(&self.owner, &owner.to_ascii_lowercase())
            && wildcard_matches(&self.repo, &repo.to_ascii_lowercase())
            && match (&self.subpath, &reference.subpath) {
                (None, _) => true,
                (Some(pattern), Some(path)) => {
                    // Compare path components, so `save/` and `./save` match the pattern `save`.
                    let parts: Vec<_> = path
                        .split('/')
                        .filter(|part| !matches!(*part, "" | "."))
                        .collect();
                    wildcard_matches(pattern, &parts.join("/"))
                }
                (Some(_), None) => false,
            }
    }
}

pub(super) fn deserialize_selectors<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ActionSelector>, D::Error> {
    let patterns = Vec::<String>::deserialize(deserializer)?;
    if patterns.is_empty() {
        return Err(D::Error::custom(
            "empty action selector list: omit the key or supply at least one pattern",
        ));
    }
    patterns
        .iter()
        .map(|s| s.parse().map_err(D::Error::custom))
        .collect()
}

impl ActioneerConfig {
    pub(crate) fn selects_reference(&self, reference: &ActionReference) -> bool {
        let matches = |selector: &ActionSelector| selector.matches(reference);
        (self.include.is_empty() || self.include.iter().any(matches))
            && !self.exclude.iter().any(matches)
    }
}

// Anchor both ends and consume the literal parts between stars in order.
fn wildcard_matches(pattern: &str, value: &str) -> bool {
    let Some((prefix, mut pattern)) = pattern.split_once('*') else {
        return pattern == value;
    };
    let Some(mut value) = value.strip_prefix(prefix) else {
        return false;
    };
    while let Some((part, rest)) = pattern.split_once('*') {
        let Some((_, tail)) = value.split_once(part) else {
            return false;
        };
        value = tail;
        pattern = rest;
    }
    value.ends_with(pattern)
}
