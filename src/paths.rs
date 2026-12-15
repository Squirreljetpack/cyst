use cba::{birs, expr_as_path_fn};
use std::path::PathBuf;

pub const BINARY_FULL: &str = "cyst";
pub const BINARY_SHORT: &str = "cyst";

expr_as_path_fn!(state_dir, birs::state_dir(BINARY_FULL).unwrap_or_default());
expr_as_path_fn!(
    config_dir,
    birs::config_dir(BINARY_FULL).unwrap_or_default()
);

#[cfg(debug_assertions)]
expr_as_path_fn!(
    default_config_path,
    birs::config_dir(BINARY_FULL)
        .unwrap_or_default()
        .join("dev.toml")
);

#[cfg(not(debug_assertions))]
expr_as_path_fn!(
    default_config_path,
    birs::config_dir(BINARY_FULL)
        .unwrap_or_default()
        .join("config.toml")
);

#[cfg(debug_assertions)]
expr_as_path_fn!(
    mm_config_path,
    birs::config_dir(BINARY_FULL)
        .unwrap_or_default()
        .join("mm.dev.toml")
);

#[cfg(not(debug_assertions))]
expr_as_path_fn!(
    mm_config_path,
    birs::config_dir(BINARY_FULL)
        .unwrap_or_default()
        .join("mm.toml")
);

expr_as_path_fn!(log_path, state_dir().join(format!("{BINARY_SHORT}.log")));

fn env_override_var(name: &str, suffix: &str) -> Option<(String, PathBuf)> {
    let var = format!("{}_{}", name.to_uppercase().replace('-', "_"), suffix);
    let path = PathBuf::from(std::env::var_os(&var)?);
    path.exists().then_some((var, path))
}

/// Active `CYST_CONFIG_DIR` override, if set and pointing to an existing directory.
pub fn config_dir_env_override() -> Option<(String, PathBuf)> {
    env_override_var(BINARY_FULL, "CONFIG_DIR")
}

/// Active `CYST_STATE_DIR` override, if set and pointing to an existing directory.
pub fn state_dir_env_override() -> Option<(String, PathBuf)> {
    env_override_var(BINARY_FULL, "STATE_DIR")
}
