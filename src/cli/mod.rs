pub mod aliases;
pub mod args;
pub mod display;
pub mod exec;
pub mod logs;
pub mod remote;

use std::{
    ffi::OsString,
    io::{Write, stdout},
    path::{Path, PathBuf},
};

use clap::{CommandFactory, FromArgMatches};
use matchmaker::binds::BindMapExt;

use crate::{
    backend::{Backend, resolve::ResolveMode},
    config::AppConfig,
};

pub use aliases::{AliasMap, aliases_footer, expand_aliases, normalize_logs_boot};
pub use args::{Cli, ConfigCmd, Fullscreen, GlobalOpts, SubCmd, UnitState, UnitType};
pub use logs::LogsOptions;

/// Expand configured aliases, then parse `argv` with clap.
pub fn parse_args_with_aliases(argv: Vec<OsString>, cfg: &AppConfig) -> Cli {
    let expanded = normalize_logs_boot(expand_aliases(argv, &cfg.aliases));
    let mut cmd = Cli::command();
    let aliases = aliases_footer(&cfg.aliases);
    let mut footer = exec::verbs_footer();
    if !aliases.is_empty() {
        footer.push('\n');
        footer.push_str(&aliases);
    }
    cmd = cmd.after_help(footer);
    let matches = cmd.get_matches_from(expanded);
    Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit())
}

pub async fn execute(cli: Cli, cfg: AppConfig) -> anyhow::Result<i32> {
    let needs_backend = !matches!(cli.subcommand, Some(SubCmd::Config { .. }));
    let backend = if needs_backend {
        Some(remote::create_backend(&cli.opts).await?)
    } else {
        None
    };

    let result = match cli.subcommand {
        Some(SubCmd::Config { cmd }) => Ok(handle_config(cmd, &cfg)),
        Some(SubCmd::Logs {
            unit,
            lines,
            follow,
            boot,
            priority,
            grep,
            since,
            until,
            all,
            kernel,
            extra_args,
        }) => {
            let backend = backend.clone().expect("backend constructed");
            logs::run(
                cli.opts,
                cfg,
                LogsOptions {
                    unit,
                    lines,
                    follow,
                    boot,
                    priority,
                    grep,
                    since,
                    until,
                    all,
                    kernel,
                    extra_args,
                },
                backend,
            )
            .await
        }
        Some(SubCmd::Print { units }) => {
            let backend = backend.clone().expect("backend constructed");
            run_print(units, cli.opts, cfg, backend).await
        }
        Some(SubCmd::Exec(args)) => {
            let backend = backend.clone().expect("backend constructed");
            exec::run(args, cli.opts, cfg, backend).await
        }
        None => {
            let backend = backend.clone().expect("backend constructed");
            let mm_cfg =
                crate::config::get_mm_cfg(crate::paths::mm_config_path(), cfg.ui.state_display);
            crate::tui::run(cli.opts, cfg, mm_cfg, backend).await
        }
    };

    if let Some(backend) = backend {
        backend.shutdown();
    }
    result
}

async fn run_print(
    units: Vec<String>,
    opts: GlobalOpts,
    cfg: AppConfig,
    backend: std::sync::Arc<Backend>,
) -> anyhow::Result<i32> {
    if units.is_empty() {
        let mm_cfg =
            crate::config::get_mm_cfg(crate::paths::mm_config_path(), cfg.ui.state_display);
        if let Some(items) = crate::tui::run_picker(opts, cfg, mm_cfg, None, backend).await? {
            for id in items {
                println!("{}", id.name);
            }
        }
        return Ok(0);
    }

    let scope = exec::scope_filter(&opts, &cfg);
    let records = match exec::fetch_records(&backend, scope).await {
        Ok(records) => records,
        Err(err) => {
            eprintln!("cyst: failed to load units: {err:#}");
            return Ok(1);
        }
    };
    match exec::resolve_queries(&records, &units, scope, ResolveMode::ReadOnly) {
        Ok(ids) => {
            for id in ids {
                println!("{}", id.name);
            }
            Ok(0)
        }
        Err(failure) => Ok(exec::print_resolve_failure(failure)),
    }
}

fn handle_config(cmd: Option<ConfigCmd>, cfg: &AppConfig) -> i32 {
    match cmd.unwrap_or(ConfigCmd::Path) {
        ConfigCmd::Path => {
            let config_env = crate::paths::config_dir_env_override();
            let state_env = crate::paths::state_dir_env_override();
            let tag = |env: &Option<(String, PathBuf)>| match env {
                Some((var, _)) => format!(" (from {var})"),
                None => String::new(),
            };
            println!(
                "config: {}{}",
                crate::paths::default_config_path().display(),
                tag(&config_env)
            );
            println!(
                "mm: {}{}",
                crate::paths::mm_config_path().display(),
                tag(&config_env)
            );
            println!(
                "state: {}{}",
                crate::paths::state_dir().display(),
                tag(&state_env)
            );
            0
        }
        ConfigCmd::Check => check_config(
            crate::paths::default_config_path(),
            crate::paths::mm_config_path(),
        ),
        ConfigCmd::Aliases => {
            print!("{}", aliases_footer(&cfg.aliases));
            let _ = stdout().flush();
            0
        }
        ConfigCmd::Showbinds => {
            let mm_cfg =
                crate::config::get_mm_cfg(crate::paths::mm_config_path(), cfg.ui.state_display);
            let binds = crate::tui::binds::merge_binds(mm_cfg.binds.clone());
            let resolved = binds.resolve_semantics(&[]);
            let help = matchmaker::binds::display_help(&resolved, &mm_cfg.help);
            for line in help.lines {
                let text: String = line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                println!("{text}");
            }
            0
        }
        ConfigCmd::Dump => {
            crate::dump_config(cfg);
            0
        }
    }
}

fn check_config(config_path: &Path, mm_path: &Path) -> i32 {
    let mut errors = Vec::new();

    if config_path.is_file()
        && let Err(err) = cba::bo::load_type(config_path, |s| toml::from_str::<AppConfig>(s))
    {
        errors.push(err.to_string());
    }

    if mm_path.is_file()
        && let Err(err) =
            cba::bo::load_type(mm_path, |s| toml::from_str::<crate::config::MMConfig>(s))
    {
        errors.push(err.to_string());
    }

    if errors.is_empty() {
        println!("check ok: 0 error(s)");
        0
    } else {
        for err in &errors {
            println!("error: {err}");
        }
        println!("check failed: {} error(s)", errors.len());
        1
    }
}
