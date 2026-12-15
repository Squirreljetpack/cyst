pub mod backend;
pub mod cli;
pub mod clipboard;
pub mod config;
pub mod logger;
pub mod pager;
pub mod paths;
pub mod tui;
pub mod utils;

use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
};

use cba::{
    bo::write_str,
    bog::{self, BogOkExt},
};

use config::AppConfig;

pub async fn run() -> anyhow::Result<i32> {
    bog::init_bogger(true, true);

    #[cfg(debug_assertions)]
    sync_debug_configs();

    let cfg: AppConfig = config::load_config(paths::default_config_path());
    let raw_args: Vec<OsString> = std::env::args_os().collect();
    let cli = cli::parse_args_with_aliases(raw_args, &cfg);
    logger::init_logger([cli.opts.quiet, cli.opts.verbose], paths::log_path());

    log::debug!("{cfg:?}");

    cli::execute(cli, cfg).await
}

#[cfg(debug_assertions)]
fn sync_debug_configs() {
    let _ = write_str(paths::default_config_path(), config::DEV_CONFIG_TOML);
    let _ = write_str(paths::mm_config_path(), config::DEFAULT_MM_DEV_CONFIG);
}

pub(crate) fn dump_config(cfg: &AppConfig) {
    if io::stdout().is_terminal() {
        #[cfg(debug_assertions)]
        let templates = [
            (paths::default_config_path(), config::DEV_CONFIG_TOML),
            (paths::mm_config_path(), config::DEFAULT_MM_DEV_CONFIG),
        ];
        #[cfg(not(debug_assertions))]
        let templates = [
            (paths::default_config_path(), config::CONFIG_TOML),
            (paths::mm_config_path(), config::DEFAULT_MM_CONFIG),
        ];
        for (path, contents) in templates {
            if !path.exists() && write_str(path, contents)._ebog().is_some() {
                eprintln!("Wrote config to {}", path.display());
            }
        }
    } else {
        let contents = toml::to_string_pretty(cfg).expect("failed to serialize config to TOML");
        let _ = io::stdout().write_all(contents.as_bytes());
    }
}
