use std::ffi::OsString;

use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser, Clone, PartialEq, Eq)]
#[command(
    name = "cyst",
    version,
    about = "Systemd TUI and CLI",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(flatten)]
    pub opts: GlobalOpts,

    #[command(subcommand)]
    pub subcommand: Option<SubCmd>,
}

/// Systemd unit types accepted by `--type` and generated into help/completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UnitType {
    #[value(alias = "svc")]
    Service,
    #[value(alias = "tmr")]
    Timer,
    #[value(alias = "sock")]
    Socket,
    Path,
    #[value(alias = "mnt")]
    Mount,
    #[value(alias = "amnt")]
    Automount,
    #[value(alias = "tgt")]
    Target,
    #[value(alias = "slc")]
    Slice,
    #[value(alias = "scp")]
    Scope,
    #[value(alias = "dev")]
    Device,
    #[value(alias = "swp")]
    Swap,
}

impl UnitType {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Timer => "timer",
            Self::Socket => "socket",
            Self::Path => "path",
            Self::Mount => "mount",
            Self::Automount => "automount",
            Self::Target => "target",
            Self::Slice => "slice",
            Self::Scope => "scope",
            Self::Device => "device",
            Self::Swap => "swap",
        }
    }
}

/// Fullscreen/layout mode accepted by `--fullscreen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum Fullscreen {
    True,
    False,
    Reverse,
    #[default]
    Auto,
}

/// Unit state filters accepted by `--state` and generated into help/completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UnitState {
    Active,
    Inactive,
    Failed,
    Enabled,
    Disabled,
    Static,
    Masked,
    Loaded,
    NotFound,
}

impl UnitState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::Failed => "failed",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Static => "static",
            Self::Masked => "masked",
            Self::Loaded => "loaded",
            Self::NotFound => "not-found",
        }
    }
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct GlobalOpts {
    /// User scope only.
    #[arg(short, long, conflicts_with = "system")]
    pub user: bool,

    /// System scope only (default: both).
    #[arg(short, long)]
    pub system: bool,

    /// Manage a remote host over SSH.
    #[arg(short = 'H', long, value_name = "USER@HOST")]
    pub host: Option<String>,

    /// Fuzzy-pick a remote host from ~/.ssh/config before running.
    #[arg(short = 'R', long)]
    pub remote: bool,

    /// Limit to these unit types.
    #[arg(short = 't', long = "type", value_name = "TYPE", value_delimiter = ',')]
    pub types: Vec<UnitType>,

    /// Initial state filter.
    #[arg(long, value_name = "STATE", value_delimiter = ',')]
    pub state: Vec<UnitState>,

    /// Fullscreen mode.
    #[arg(
        short = 'F',
        long,
        value_name = "MODE",
        value_enum,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value_t = Fullscreen::Auto
    )]
    pub fullscreen: Fullscreen,

    /// Machine-readable JSON output for query subcommands.
    #[arg(long)]
    pub json: bool,

    /// Reduce the verbosity level.
    #[arg(short, conflicts_with = "verbose", action = ArgAction::Count)]
    pub quiet: u8,

    /// Increase the verbosity level.
    #[arg(short, conflicts_with = "quiet", action = ArgAction::Count)]
    pub verbose: u8,
}

impl GlobalOpts {
    pub const DEFAULT_VERBOSITY: u8 = 4;

    pub fn verbosity(&self) -> u8 {
        (Self::DEFAULT_VERBOSITY + self.verbose).saturating_sub(self.quiet)
    }
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum ConfigCmd {
    /// Print the active configuration paths.
    Path,
    /// Validate config.toml and mm.toml.
    Check,
    /// List configured aliases.
    Aliases,
    /// Render the live merged keybindings.
    Showbinds,
    /// Write default templates (TTY) or print resolved config (piped).
    Dump,
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum SubCmd {
    /// Show journalctl output or follow logs.
    Logs {
        #[arg(value_name = "UNIT")]
        unit: Option<String>,
        #[arg(short = 'n', long, value_name = "LINES")]
        lines: Option<usize>,
        #[arg(short = 'f', long)]
        follow: bool,
        #[arg(
            short = 'b',
            long,
            value_name = "BOOT",
            num_args = 0..=1,
            default_missing_value = "0",
            allow_hyphen_values = true
        )]
        boot: Option<i32>,
        #[arg(short = 'p', long, value_name = "PRIORITY")]
        priority: Option<String>,
        #[arg(short = 'g', long, value_name = "PATTERN")]
        grep: Option<String>,
        #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
        since: Option<String>,
        #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
        until: Option<String>,
        /// All journal messages (not just one unit).
        #[arg(short = 'a', long, conflicts_with = "kernel")]
        all: bool,
        /// Kernel messages only.
        #[arg(short = 'k', long, conflicts_with = "all")]
        kernel: bool,
        #[arg(last = true, allow_hyphen_values = true)]
        extra_args: Vec<String>,
    },

    /// Pick unit(s) and print their names.
    Print {
        #[arg(value_name = "UNIT")]
        units: Vec<String>,
    },

    /// Config and keybind inspection.
    Config {
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },

    /// Any systemctl verb or compound alias.
    #[command(external_subcommand)]
    Exec(Vec<OsString>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_subcommands_and_external_exec() {
        let cli = Cli::try_parse_from(["cyst", "-u", "print", "nginx"]).unwrap();
        assert!(cli.opts.user);
        assert!(matches!(cli.subcommand, Some(SubCmd::Print { .. })));

        let cli = Cli::try_parse_from(["cyst", "-t", "service,automount,svc"]).unwrap();
        assert_eq!(
            cli.opts.types,
            vec![UnitType::Service, UnitType::Automount, UnitType::Service]
        );
        assert!(Cli::try_parse_from(["cyst", "-t", "bogus"]).is_err());

        let cli = Cli::try_parse_from(["cyst", "--state", "failed,not-found"]).unwrap();
        assert_eq!(cli.opts.state, vec![UnitState::Failed, UnitState::NotFound]);
        assert!(Cli::try_parse_from(["cyst", "--state", "bogus"]).is_err());

        let cli = Cli::try_parse_from(["cyst", "logs", "-b", "-1", "-k"]).unwrap();
        assert!(matches!(
            cli.subcommand,
            Some(SubCmd::Logs {
                boot: Some(-1),
                kernel: true,
                ..
            })
        ));

        let cli = Cli::try_parse_from(["cyst", "start", "--now", "nginx"]).unwrap();
        assert!(matches!(cli.subcommand, Some(SubCmd::Exec(_))));
    }
}
