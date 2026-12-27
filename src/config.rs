//! Configuration values, file loading, CLI overrides, and validation.

use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::Deserialize;

mod selector;
pub use selector::ActionSelector;

/// How to pin an action reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinMode {
    /// Write a full commit SHA and, when known, a human-readable tag comment.
    #[default]
    Sha,
    /// Write the selected release tag directly.
    Tag,
    /// Keep each reference pinned by tag or by commit, as written.
    Auto,
}

impl fmt::Display for PinMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sha => write!(f, "sha"),
            Self::Tag => write!(f, "tag"),
            Self::Auto => write!(f, "auto"),
        }
    }
}

impl FromStr for PinMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "sha" => Ok(Self::Sha),
            "tag" => Ok(Self::Tag),
            "auto" => Ok(Self::Auto),
            _ => Err(format!(
                "unknown pin mode {s:?}; expected \"sha\", \"tag\", or \"auto\""
            )),
        }
    }
}

/// Which version changes to allow when updating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateLevel {
    /// Allow updates across major versions.
    Major,
    /// Allow updates within the current major version.
    #[default]
    Minor,
    /// Allow updates within the current major and minor version.
    Patch,
    /// Keep the first nonzero version component fixed, as in a semver caret requirement.
    Compatible,
}

impl fmt::Display for UpdateLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Major => write!(f, "major"),
            Self::Minor => write!(f, "minor"),
            Self::Patch => write!(f, "patch"),
            Self::Compatible => write!(f, "compatible"),
        }
    }
}

impl FromStr for UpdateLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "major" => Ok(Self::Major),
            "minor" => Ok(Self::Minor),
            "patch" => Ok(Self::Patch),
            "compatible" => Ok(Self::Compatible),
            _ => Err(format!(
                "unknown update level {s:?}; expected \"major\", \"minor\", \"patch\", or \"compatible\""
            )),
        }
    }
}

/// A duration with a unit suffix: `d` (days), `h` (hours), `m` (minutes).
///
/// Parsed from strings like `"7d"`, `"4h"`, `"30m"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelativeDuration {
    /// Number of duration units. Zero is accepted and represents no delay.
    pub amount: u64,
    /// Unit applied to [`Self::amount`].
    pub unit: DurationUnit,
}

/// Units accepted by [`RelativeDuration`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationUnit {
    /// Calendar-independent 24-hour periods.
    Days,
    /// Hours.
    Hours,
    /// Minutes.
    Minutes,
}

impl RelativeDuration {
    pub(crate) fn duration(self) -> time::Duration {
        let seconds = match self.unit {
            DurationUnit::Days => 86_400,
            DurationUnit::Hours => 3_600,
            DurationUnit::Minutes => 60,
        };
        let total = self.amount.saturating_mul(seconds);
        time::Duration::seconds(i64::try_from(total).unwrap_or(i64::MAX))
    }
}

impl fmt::Display for RelativeDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let suffix = match self.unit {
            DurationUnit::Days => 'd',
            DurationUnit::Hours => 'h',
            DurationUnit::Minutes => 'm',
        };
        write!(f, "{}{suffix}", self.amount)
    }
}

impl FromStr for RelativeDuration {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let unit_char = s
            .chars()
            .last()
            .ok_or_else(|| "duration cannot be empty".to_string())?;

        let num_part = &s[..s.len() - unit_char.len_utf8()];

        let unit = match unit_char {
            'd' => DurationUnit::Days,
            'h' => DurationUnit::Hours,
            'm' => DurationUnit::Minutes,
            _ => {
                return Err(format!(
                    "unknown duration unit {unit_char:?} in {s:?}; expected 'd', 'h', or 'm'"
                ));
            }
        };

        let amount = num_part.parse::<u64>().map_err(|_| {
            format!("invalid duration amount in {s:?}: expected a positive integer before the unit")
        })?;

        Ok(Self { amount, unit })
    }
}

impl<'de> Deserialize<'de> for RelativeDuration {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Output format for actioneer commands.
///
/// When absent, `update` launches the TUI. Set to `plain` or `json` to use
/// non-interactive output instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    /// Human-readable non-interactive output.
    Plain,
    /// Machine-readable JSON output.
    Json,
}

impl fmt::Display for OutputMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plain => write!(f, "plain"),
            Self::Json => write!(f, "json"),
        }
    }
}

impl FromStr for OutputMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "plain" => Ok(Self::Plain),
            "json" => Ok(Self::Json),
            _ => Err(format!(
                "unknown output mode {s:?}; expected \"plain\" or \"json\""
            )),
        }
    }
}

/// Layout for interactive updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TuiMode {
    /// Choose a layout based on the terminal size at launch.
    #[default]
    Auto,
    /// Show updates inline in the terminal.
    Compact,
    /// Use the full screen and show a diff for the focused update.
    Rich,
}

impl fmt::Display for TuiMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => write!(f, "auto"),
            Self::Compact => write!(f, "compact"),
            Self::Rich => write!(f, "rich"),
        }
    }
}

impl FromStr for TuiMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(Self::Auto),
            "compact" => Ok(Self::Compact),
            "rich" => Ok(Self::Rich),
            _ => Err(format!(
                "unknown TUI mode {s:?}; expected \"auto\", \"compact\", or \"rich\""
            )),
        }
    }
}

/// Top-level configuration for actioneer.
///
/// All fields have sensible defaults so the config file is entirely optional.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActioneerConfig {
    /// Output pin representation used when applying updates.
    pub pin: PinMode,
    /// Version policy for routine updates.
    pub update: UpdateLevel,
    /// Whether branch-pinned references are excluded from processing.
    pub skip_branches: bool,
    /// Minimum age required before a release is eligible.
    #[serde(rename = "min-release-age")]
    pub min_release_age: Option<RelativeDuration>,
    /// Whether network access is disabled in favor of cached data.
    pub offline: bool,
    /// Whether cache reads and writes are bypassed.
    pub no_cache: bool,
    /// Non-interactive output mode; `None` selects the update TUI.
    pub mode: Option<OutputMode>,
    /// Layout to use only when running the update TUI.
    pub tui: TuiMode,
    /// Whether all planned changes should be applied.
    #[serde(default)]
    pub apply: bool,
    /// Whether apply results should be previewed without writing files.
    #[serde(default)]
    pub dry_run: bool,
    /// Require a match from this list when it is nonempty.
    #[serde(deserialize_with = "selector::deserialize_selectors")]
    pub include: Vec<ActionSelector>,
    /// Omit matching references even if an include pattern matches.
    #[serde(deserialize_with = "selector::deserialize_selectors")]
    pub exclude: Vec<ActionSelector>,
}

impl ActioneerConfig {
    /// Apply CLI overrides on top of this config.
    ///
    /// Only supplied options replace their values. Each selector list overrides independently.
    pub fn apply_overrides(&mut self, args: &crate::cli::ConfigArgs) {
        if let Some(pin) = args.pin {
            self.pin = pin;
        }
        if let Some(update) = args.update {
            self.update = update;
        }
        if let Some(skip_branches) = args.skip_branches {
            self.skip_branches = skip_branches;
        }
        if let Some(min_release_age) = args.min_release_age {
            self.min_release_age = Some(min_release_age);
        }
        if let Some(offline) = args.offline {
            self.offline = offline;
        }
        if let Some(no_cache) = args.no_cache {
            self.no_cache = no_cache;
        }
        if args.mode.is_some() {
            self.mode = args.mode;
        }
        if let Some(tui) = args.tui {
            self.tui = tui;
        }
        if let Some(apply) = args.apply {
            self.apply = apply;
        }
        if let Some(dry_run) = args.dry_run {
            self.dry_run = dry_run;
        }
        if !args.selectors.include.is_empty() {
            self.include.clone_from(&args.selectors.include);
        }
        if !args.selectors.exclude.is_empty() {
            self.exclude.clone_from(&args.selectors.exclude);
        }
    }

    /// Validate the resolved configuration.
    ///
    /// Returns an error if any combination of settings is logically contradictory.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.offline && self.no_cache {
            return Err(ConfigError::Conflict(
                "offline and no_cache are mutually exclusive: offline mode relies on the cache, \
                 but no_cache disables it entirely"
                    .to_string(),
            ));
        }
        Ok(())
    }
}

/// Errors that can occur when loading or validating the configuration.
#[derive(Debug)]
pub enum ConfigError {
    /// The configuration file could not be read.
    Io(std::io::Error),
    /// The configuration file is not valid actioneer TOML.
    Parse(toml::de::Error),
    /// Two or more resolved settings cannot be used together.
    Conflict(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error reading config: {e}"),
            Self::Parse(e) => write!(f, "invalid config: {e}"),
            Self::Conflict(msg) => write!(f, "conflicting options: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Parse(e) => Some(e),
            Self::Conflict(_) => None,
        }
    }
}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(e: toml::de::Error) -> Self {
        Self::Parse(e)
    }
}

/// Look for `.github/actioneer.toml` directly under `root`.
///
/// Returns `Some(path)` when the file exists, `None` otherwise.
pub fn find_config(root: &Path) -> Option<PathBuf> {
    let candidate = root.join(".github").join("actioneer.toml");
    candidate.is_file().then_some(candidate)
}

/// Parse a config file at `path`.
pub fn load_config(path: &Path) -> Result<ActioneerConfig, ConfigError> {
    let contents = std::fs::read_to_string(path)?;
    let config = toml::from_str(&contents)?;
    Ok(config)
}

/// Locate and load the config from `root`, falling back to defaults if not found.
pub fn load(root: &Path) -> Result<ActioneerConfig, ConfigError> {
    match find_config(root) {
        Some(path) => load_config(&path),
        None => Ok(ActioneerConfig::default()),
    }
}
