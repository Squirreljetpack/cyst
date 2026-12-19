use cba::{birs, expr_as_path_fn};

pub const BINARY_FULL: &str = "cyst";
pub const BINARY_SHORT: &str = "cyst";

fn env_var_name(suffix: &str) -> String {
    format!(
        "{}_{}",
        BINARY_FULL.to_uppercase().replace('-', "_"),
        suffix
    )
}

/// Environment variable honored by `cba::birs` to override the config directory.
pub fn config_dir_env_var() -> String {
    env_var_name("CONFIG_DIR")
}

/// Environment variable honored by `cba::birs` to override the state directory.
pub fn state_dir_env_var() -> String {
    env_var_name("STATE_DIR")
}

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
