//! Clap argument types shared by the actioneer binary and tests.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::config::{OutputMode, PinMode, RelativeDuration, TuiMode, UpdateLevel};

#[derive(Debug, Args, Default)]
/// Positional workflow files or flat directories supplied to a command.
pub struct WorkflowPathArgs {
    /// Workflow or action files and flat directories (default: workflows and composite actions)
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,

    /// Action selectors supplied after the subcommand.
    #[command(flatten)]
    pub selectors: SelectorArgs,
}

#[derive(Debug, Parser)]
#[command(
    name = "actioneer",
    version,
    about = "Audit and update GitHub Actions workflow pins",
    subcommand_precedence_over_arg = true
)]
/// Parsed command line for actioneer.
pub struct Cli {
    /// Explicit subcommand, or `None` for the default update command.
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Workflow or action files and flat directories (default: workflows and composite actions)
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,

    /// Top-level options. Use [`Cli::config_args`] for all command-line overrides.
    #[command(flatten)]
    pub config: ConfigArgs,
}

impl Cli {
    /// Resolved workflow targets for the active command.
    pub fn workflow_paths(&self) -> &[PathBuf] {
        match &self.command {
            Some(Command::Audit { workflow_paths }) => &workflow_paths.paths,
            Some(Command::Update { workflow_paths }) => &workflow_paths.paths,
            Some(Command::Version) => &[],
            None => &self.paths,
        }
    }

    /// Combine selectors on both sides of the subcommand before replacing TOML lists.
    pub fn config_args(&self) -> ConfigArgs {
        let mut args = self.config.clone();
        let selectors = match &self.command {
            Some(Command::Audit { workflow_paths } | Command::Update { workflow_paths }) => {
                &workflow_paths.selectors
            }
            Some(Command::Version) | None => return args,
        };
        args.selectors.include.extend_from_slice(&selectors.include);
        args.selectors.exclude.extend_from_slice(&selectors.exclude);
        args
    }
}

#[derive(Debug, Subcommand)]
/// Commands supported by the actioneer binary.
pub enum Command {
    /// Audit workflow references and return a failing status when issues exist.
    Audit {
        /// Explicit workflows or directories to audit.
        #[command(flatten)]
        workflow_paths: WorkflowPathArgs,
    },
    /// Plan, display, or apply workflow-reference updates.
    Update {
        /// Explicit workflows or directories to update.
        #[command(flatten)]
        workflow_paths: WorkflowPathArgs,
    },
    /// Print the compiled package version.
    Version,
}

/// CLI overrides for config-file settings.
///
/// Any value provided here takes precedence over the loaded `actioneer.toml`.
#[derive(Debug, Clone, Default, Args)]
pub struct ConfigArgs {
    /// Pin by commit (sha), by tag (tag), or keep each reference’s style (auto)
    #[arg(long, global = true, value_name = "MODE")]
    pub pin: Option<PinMode>,

    /// Update level: major, minor (default), patch, or compatible (stricter before 1.0)
    #[arg(long, global = true, value_name = "LEVEL")]
    pub update: Option<UpdateLevel>,

    /// Skip processing branches (pass --skip-branches=false to explicitly disable)
    #[arg(long, global = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub skip_branches: Option<bool>,

    /// Minimum release age before considering an update (e.g. 7d, 4h, 30m)
    #[arg(long = "min-release-age", global = true, value_name = "DURATION")]
    pub min_release_age: Option<RelativeDuration>,

    /// Never perform network requests; use the local cache only
    #[arg(long, global = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub offline: Option<bool>,

    /// Bypass cache reads/writes; always fetch fresh data from the network
    #[arg(long = "no-cache", global = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub no_cache: Option<bool>,

    /// Output mode: "plain" or "json" (update uses TUI unless overridden)
    #[arg(long, global = true, value_name = "MODE")]
    pub mode: Option<OutputMode>,

    /// Interactive update layout: auto (terminal size), compact (inline), or rich (full screen with a focused diff)
    #[arg(long, global = true, value_name = "LAYOUT")]
    pub tui: Option<TuiMode>,

    /// Write planned updates to workflow files
    #[arg(long, global = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub apply: Option<bool>,

    /// Preview file writes without modifying workflows (implies --apply)
    #[arg(long, global = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub dry_run: Option<bool>,

    /// Patterns for remote actions and reusable workflows.
    #[command(flatten)]
    pub selectors: SelectorArgs,
}

/// Repeatable scan options. Clap's `global = true` keeps only the subcommand's
/// values when the same flag occurs on both sides, so parse each side separately.
#[derive(Debug, Clone, Default, Args)]
pub struct SelectorArgs {
    /// Select owner/repo or owner/repo/subpath (repeatable, supports '*')
    #[arg(long, value_name = "PATTERN")]
    pub include: Vec<crate::config::ActionSelector>,

    /// Exclude matching references even if included (repeatable, supports '*')
    #[arg(long, value_name = "PATTERN")]
    pub exclude: Vec<crate::config::ActionSelector>,
}
