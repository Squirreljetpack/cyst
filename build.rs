use std::path::PathBuf;

use clap::CommandFactory;
use clap_complete::{Shell, generate_to};

#[allow(dead_code)]
mod paths {
    use std::path::Path;

    pub const BINARY_SHORT: &str = "cyst";

    pub fn default_config_path() -> &'static Path {
        Path::new("config.toml")
    }

    pub fn mm_config_path() -> &'static Path {
        Path::new("mm.toml")
    }
}

#[allow(dead_code)]
mod cli {
    include!("src/cli/args.rs");
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/cli/args.rs");
    println!("cargo::rerun-if-env-changed=SKIP_COMPLETIONS");

    if std::env::var_os("SKIP_COMPLETIONS").is_some() {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = manifest_dir.join("assets").join("completions");
    std::fs::create_dir_all(&out_dir).unwrap();

    let mut cmd = cli::Cli::command();
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        generate_to(shell, &mut cmd, paths::BINARY_SHORT, &out_dir).unwrap();
    }
}
