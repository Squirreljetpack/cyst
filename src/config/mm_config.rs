use std::path::Path;

use cba::bo::load_type_or_default;
use matchmaker::{
    binds::BindMap,
    collections::HiddenColumns,
    config::{HelpDisplayConfig, OverlayConfig, RenderConfig, TerminalConfig},
};
use serde::{Deserialize, Serialize};

use super::StateDisplay;
use crate::tui::action::CystAction;

pub const DEFAULT_MM_CONFIG: &str = include_str!("../../assets/config/mm.toml");
pub const DEFAULT_MM_DEV_CONFIG: &str = include_str!("../../assets/config/mm.dev.toml");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MMConfig {
    #[serde(default, flatten)]
    pub render: RenderConfig,
    #[serde(default)]
    pub binds: BindMap<CystAction>,
    #[serde(default)]
    pub tui: TerminalConfig,
    #[serde(default)]
    pub overlay: OverlayConfig,
    #[serde(default)]
    pub help: HelpDisplayConfig,
}

impl Default for MMConfig {
    fn default() -> Self {
        let cfg: MMConfig = toml::from_str(DEFAULT_MM_CONFIG)
            .expect("bundled assets/config/mm.toml must parse into MMConfig");
        cfg.normalized(StateDisplay::default())
    }
}

impl MMConfig {
    /// Apply the matchmaker defaults that cannot be expressed in `mm.toml`
    /// (hidden columns are skipped by matchmaker's serde layer).
    pub fn normalized(mut self, _state_display: StateDisplay) -> Self {
        self.render.results.multi = true;

        let mut hidden = HiddenColumns::default();
        hidden.resize(4);
        hidden.set(0);
        hidden.set(3);

        // matchmaker indexes `width_overrides` by visible column, while the
        // config lists widths per logical column. Map once after hiding.
        let visible = hidden.visible_count();
        if self.render.results.width_overrides.len() != visible {
            let logical = &self.render.results.width_overrides;
            self.render.results.width_overrides = hidden
                .iter()
                .filter(|(_, hidden)| !hidden)
                .map(|(idx, _)| logical.get(idx).copied().unwrap_or(0))
                .collect();
        }
        self.render.results.hidden_columns = hidden;

        self
    }
}

pub fn load_mm_config(path: &Path) -> MMConfig {
    load_type_or_default(path, None, |s| toml::from_str(s))
}

pub fn get_mm_cfg(path: &Path, state_display: StateDisplay) -> MMConfig {
    load_mm_config(path).normalized(state_display)
}
