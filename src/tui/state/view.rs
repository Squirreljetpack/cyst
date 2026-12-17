//! Render-thread-owned view state: active scope, sorting, footer mode,
//! unit filters, and the runtime-fetch debounce generation.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;

use crate::backend::model::{ScopeFilter, UnitKind, UnitOrigin, UnitRecord};
use crate::config::{
    AppConfig, DefaultBoot, DefaultPreview, DefaultPriority, DefaultScope, DefaultSort, FooterMode,
    LogColorLevel, LogOrder,
};

/// Which inspector view the preview pane renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, strum::Display, strum::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum PreviewMode {
    Unit,
    #[default]
    Status,
    Logs,
    Deps,
    Props,
}

impl PreviewMode {
    pub fn next(self) -> Self {
        match self {
            Self::Unit => Self::Status,
            Self::Status => Self::Logs,
            Self::Logs => Self::Deps,
            Self::Deps => Self::Props,
            Self::Props => Self::Unit,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Unit => Self::Props,
            Self::Props => Self::Deps,
            Self::Deps => Self::Logs,
            Self::Logs => Self::Status,
            Self::Status => Self::Unit,
        }
    }

    pub fn from_default_preview(value: DefaultPreview) -> Self {
        match value {
            DefaultPreview::Unit => Self::Unit,
            DefaultPreview::Status => Self::Status,
            DefaultPreview::Logs => Self::Logs,
            DefaultPreview::Deps => Self::Deps,
            DefaultPreview::Props => Self::Props,
        }
    }
}

/// Journal source selected by a one-off logs pager action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JournalSourceMode {
    #[default]
    Unit,
    All,
    Kernel,
}

/// Relative age for the `logs after:` / `logs before:` controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogAge {
    Hours(u32),
    Days(u32),
    Months(u32),
    Years(u32),
}

impl LogAge {
    pub fn next(self) -> Self {
        match self {
            Self::Hours(h) if h >= 23 => Self::Days(1),
            Self::Hours(h) => Self::Hours(h + 1),
            Self::Days(d) if d >= 29 => Self::Months(1),
            Self::Days(d) => Self::Days(d + 1),
            Self::Months(m) if m >= 11 => Self::Years(1),
            Self::Months(m) => Self::Months(m + 1),
            Self::Years(y) => Self::Years(y + 1),
        }
    }

    pub fn prev(self) -> Option<Self> {
        match self {
            Self::Hours(h) if h <= 1 => None,
            Self::Hours(h) => Some(Self::Hours(h - 1)),
            Self::Days(d) if d <= 1 => Some(Self::Hours(23)),
            Self::Days(d) => Some(Self::Days(d - 1)),
            Self::Months(m) if m <= 1 => Some(Self::Days(29)),
            Self::Months(m) => Some(Self::Months(m - 1)),
            Self::Years(y) if y <= 1 => Some(Self::Months(11)),
            Self::Years(y) => Some(Self::Years(y - 1)),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Hours(h) => format!("{h}h ago"),
            Self::Days(d) => format!("{d}d ago"),
            Self::Months(m) => format!("{m}mo ago"),
            Self::Years(y) => format!("{y}y ago"),
        }
    }

    pub fn journal_arg(self) -> String {
        match self {
            Self::Hours(h) => format!("-{h}h"),
            Self::Days(d) => format!("-{d}d"),
            Self::Months(m) => format!("-{m}M"),
            Self::Years(y) => format!("-{y}y"),
        }
    }
}

/// Visual-state option cycled by a bind or preview-menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display, strum::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum CycleOption {
    Footer,
    LogOrder,
    LogLines,
    LogAfter,
    LogBefore,
    LogBoot,
    LogPriority,
    LogColor,
}

/// Direction for a cycled option (`Enter` / `Shift-Enter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogTurn {
    Next,
    Prev,
}

const LOG_LINE_PRESETS: [Option<usize>; 9] = [
    None,
    Some(100),
    Some(500),
    Some(1000),
    Some(5000),
    Some(10_000),
    Some(50_000),
    Some(100_000),
    Some(500_000),
];

fn step_log_age(age: Option<LogAge>, turn: LogTurn) -> Option<LogAge> {
    match turn {
        LogTurn::Next => Some(age.map_or(LogAge::Hours(1), LogAge::next)),
        LogTurn::Prev => age.and_then(LogAge::prev),
    }
}

/// Boot selection used by the `logs` preview and the logs pager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JournalBoot {
    #[default]
    All,
    Current,
    Previous,
}

impl JournalBoot {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Current,
            Self::Current => Self::Previous,
            Self::Previous => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Current => "boot",
            Self::Previous => "boot -1",
        }
    }

    pub fn from_default_boot(value: DefaultBoot) -> Self {
        match value {
            DefaultBoot::All => Self::All,
            DefaultBoot::Current => Self::Current,
        }
    }

    pub fn journal_value(self) -> Option<i32> {
        match self {
            Self::All => None,
            Self::Current => Some(0),
            Self::Previous => Some(-1),
        }
    }
}

/// Sort order for the unit table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, strum::Display, strum::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum SortMode {
    #[default]
    Kind,
    State,
    Alpha,
    Scope,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            Self::Kind => Self::State,
            Self::State => Self::Alpha,
            Self::Alpha => Self::Scope,
            Self::Scope => Self::Kind,
        }
    }

    pub fn from_default_sort(sort: DefaultSort) -> Self {
        match sort {
            DefaultSort::Kind => Self::Kind,
            DefaultSort::State => Self::State,
            DefaultSort::Alpha => Self::Alpha,
            DefaultSort::Scope => Self::Scope,
        }
    }
}

/// Map a configured unit type name (extension or short tag) to a [`UnitKind`].
pub fn parse_unit_kind(value: &str) -> Option<UnitKind> {
    let value = value.trim().trim_start_matches('.').to_ascii_lowercase();
    let kind = match value.as_str() {
        "service" | "svc" => UnitKind::Service,
        "timer" | "tmr" => UnitKind::Timer,
        "socket" | "sock" => UnitKind::Socket,
        "path" => UnitKind::Path,
        "mount" | "mnt" => UnitKind::Mount,
        "automount" | "amnt" => UnitKind::Automount,
        "target" | "tgt" => UnitKind::Target,
        "slice" | "slc" => UnitKind::Slice,
        "scope" | "scp" => UnitKind::Scope,
        "device" | "dev" => UnitKind::Device,
        "swap" | "swp" => UnitKind::Swap,
        "other" | "unit" => UnitKind::Other,
        _ => return None,
    };
    Some(kind)
}

pub fn all_unit_kinds() -> BTreeSet<UnitKind> {
    [
        UnitKind::Service,
        UnitKind::Timer,
        UnitKind::Socket,
        UnitKind::Path,
        UnitKind::Mount,
        UnitKind::Automount,
        UnitKind::Target,
        UnitKind::Slice,
        UnitKind::Scope,
        UnitKind::Swap,
        UnitKind::Device,
        UnitKind::Other,
    ]
    .into()
}

/// Activation state filter bucket.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, strum::Display, strum::EnumString,
)]
#[strum(serialize_all = "snake_case")]
pub enum ActivationFilter {
    Active,
    Inactive,
    Failed,
    Pending,
}

impl ActivationFilter {
    pub fn matches(self, record: &UnitRecord) -> bool {
        match self {
            Self::Active => matches!(
                record.active_state.as_str(),
                "active" | "active_entering" | "reloading"
            ),
            Self::Inactive => matches!(
                record.active_state.as_str(),
                "inactive" | "deactivating" | "masked" | "masked-runtime"
            ),
            Self::Failed => record.active_state == "failed",
            Self::Pending => matches!(
                record.active_state.as_str(),
                "activating" | "deactivating" | "reloading"
            ),
        }
    }
}

/// Unit-file enablement filter bucket.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, strum::Display, strum::EnumString,
)]
#[strum(serialize_all = "snake_case")]
pub enum EnablementFilter {
    Enabled,
    Disabled,
    Static,
    Masked,
}

impl EnablementFilter {
    pub fn matches(self, record: &UnitRecord) -> bool {
        let enablement = record.enablement_state.as_deref();
        let masked = record.active_state == "masked"
            || matches!(enablement, Some("masked" | "masked-runtime"));
        match self {
            Self::Masked => masked,
            Self::Enabled => !masked && matches!(enablement, Some("enabled" | "enabled-runtime")),
            Self::Disabled => !masked && matches!(enablement, Some("disabled")),
            Self::Static => !masked && matches!(enablement, Some("static") | None),
        }
    }
}

/// Unit load-state filter bucket.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, strum::Display, strum::EnumString,
)]
#[strum(serialize_all = "snake_case")]
pub enum LoadFilter {
    Loaded,
    NotFound,
}

impl LoadFilter {
    pub fn matches(self, record: &UnitRecord) -> bool {
        let not_found = record.load_state == "not-found" || record.active_state == "not-found";
        match self {
            Self::NotFound => not_found,
            Self::Loaded => !not_found,
        }
    }
}

/// Unit provenance filter bucket (`extended` means drop-in overrides are
/// present).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, strum::Display, strum::EnumString,
)]
#[strum(serialize_all = "snake_case")]
pub enum OriginFilter {
    Local,
    Extended,
    Generated,
    Vendor,
    Transient,
}

impl OriginFilter {
    pub const ALL: [Self; 5] = [
        Self::Local,
        Self::Extended,
        Self::Generated,
        Self::Vendor,
        Self::Transient,
    ];

    pub fn matches(self, record: &UnitRecord) -> bool {
        let origin = record
            .runtime
            .as_ref()
            .map(|runtime| runtime.origin)
            .filter(|origin| *origin != UnitOrigin::Unknown)
            .unwrap_or(record.origin);
        match self {
            Self::Local => matches!(origin, UnitOrigin::Local | UnitOrigin::User),
            Self::Vendor => origin == UnitOrigin::Vendor,
            Self::Generated => origin == UnitOrigin::Generated,
            Self::Transient => origin == UnitOrigin::Transient,
            Self::Extended => record
                .runtime
                .as_ref()
                .is_some_and(|runtime| !runtime.drop_in_paths.is_empty()),
        }
    }
}

/// Quick filter presets exposed by the filter overlay (`[1]`..`[6]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterPreset {
    Default,
    ServicesTimers,
    AllTypes,
    Failed,
    Active,
    ModifiedGenerated,
}

impl FilterPreset {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::ServicesTimers,
        Self::AllTypes,
        Self::Failed,
        Self::Active,
        Self::ModifiedGenerated,
    ];

    pub fn hotkey(self) -> char {
        match self {
            Self::Default => '1',
            Self::ServicesTimers => '2',
            Self::AllTypes => '3',
            Self::Failed => '4',
            Self::Active => '5',
            Self::ModifiedGenerated => '6',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::ServicesTimers => "Services+Timers",
            Self::AllTypes => "All 11 types",
            Self::Failed => "Failed",
            Self::Active => "Active",
            Self::ModifiedGenerated => "Modified/Generated",
        }
    }
}

fn systemd_kinds() -> BTreeSet<UnitKind> {
    [
        UnitKind::Service,
        UnitKind::Timer,
        UnitKind::Socket,
        UnitKind::Path,
        UnitKind::Mount,
        UnitKind::Automount,
        UnitKind::Target,
        UnitKind::Slice,
        UnitKind::Scope,
        UnitKind::Swap,
        UnitKind::Device,
    ]
    .into()
}

/// Active unit filter state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterState {
    pub visible_types: BTreeSet<UnitKind>,
    pub show_templates: bool,
    pub show_not_found: bool,
    pub failed_only: bool,
    pub activation: BTreeSet<ActivationFilter>,
    pub enablement: BTreeSet<EnablementFilter>,
    pub load: BTreeSet<LoadFilter>,
    pub origin: BTreeSet<OriginFilter>,
}

impl Default for FilterState {
    fn default() -> Self {
        Self::from_config(&AppConfig::default())
    }
}

impl FilterState {
    pub fn from_config(cfg: &AppConfig) -> Self {
        let mut visible_types = BTreeSet::new();
        for name in &cfg.units.default_types {
            if let Some(kind) = parse_unit_kind(name) {
                visible_types.insert(kind);
            }
        }
        if visible_types.is_empty() {
            for name in &crate::config::UnitsConfig::default().default_types {
                if let Some(kind) = parse_unit_kind(name) {
                    visible_types.insert(kind);
                }
            }
        }
        let mut load = BTreeSet::new();
        load.insert(LoadFilter::Loaded);
        if cfg.units.show_not_found {
            load.insert(LoadFilter::NotFound);
        }
        Self {
            visible_types,
            show_templates: cfg.units.show_templates,
            show_not_found: cfg.units.show_not_found,
            failed_only: false,
            activation: BTreeSet::new(),
            enablement: BTreeSet::new(),
            load,
            origin: BTreeSet::new(),
        }
    }

    pub fn set_types_from_names<I, S>(&mut self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut types = BTreeSet::new();
        for name in names {
            if let Some(kind) = parse_unit_kind(name.as_ref()) {
                types.insert(kind);
            }
        }

        if !types.is_empty() {
            self.visible_types = types;
        }
    }

    pub fn toggle_type(&mut self, kind: UnitKind) {
        if !self.visible_types.remove(&kind) {
            self.visible_types.insert(kind);
        }
    }

    pub fn toggle_activation(&mut self, filter: ActivationFilter) {
        if filter == ActivationFilter::Failed && self.failed_only {
            self.failed_only = false;
            self.activation.remove(&ActivationFilter::Failed);
            self.activation.remove(&ActivationFilter::Pending);
            return;
        }
        self.failed_only = false;
        if !self.activation.remove(&filter) {
            self.activation.insert(filter);
        }
    }

    pub fn toggle_enablement(&mut self, filter: EnablementFilter) {
        if !self.enablement.remove(&filter) {
            self.enablement.insert(filter);
        }
    }

    pub fn toggle_load(&mut self, filter: LoadFilter) {
        if !self.load.remove(&filter) {
            self.load.insert(filter);
        }
        self.show_not_found = self.load.contains(&LoadFilter::NotFound);
    }

    pub fn toggle_origin(&mut self, filter: OriginFilter) {
        if !self.origin.remove(&filter) {
            self.origin.insert(filter);
        }
    }

    pub fn apply_preset(&mut self, preset: FilterPreset) {
        let default_types: BTreeSet<UnitKind> = crate::config::UnitsConfig::default()
            .default_types
            .iter()
            .filter_map(|name| parse_unit_kind(name))
            .collect();
        match preset {
            FilterPreset::Default => {
                if let Some(cfg) = crate::tui::state::GLOBAL::try_cfg() {
                    *self = Self::from_config(cfg);
                } else {
                    self.visible_types = default_types;
                    self.show_templates = false;
                    self.failed_only = false;
                    self.activation.clear();
                    self.enablement.clear();
                    self.origin.clear();
                    self.load = [LoadFilter::Loaded].into();
                    self.show_not_found = false;
                }
            }
            FilterPreset::ServicesTimers => {
                self.visible_types = [UnitKind::Service, UnitKind::Timer].into();
                self.show_templates = false;
                self.failed_only = false;
                self.activation.clear();
                self.enablement.clear();
                self.origin.clear();
                self.load = [LoadFilter::Loaded].into();
                self.show_not_found = false;
            }
            FilterPreset::AllTypes => {
                self.visible_types = systemd_kinds();
                self.show_templates = true;
                self.failed_only = false;
                self.activation.clear();
                self.enablement.clear();
                self.origin.clear();
                self.load = [LoadFilter::Loaded, LoadFilter::NotFound].into();
                self.show_not_found = true;
            }
            FilterPreset::Failed => {
                self.visible_types = systemd_kinds();
                self.show_templates = false;
                self.failed_only = true;
                self.activation = [ActivationFilter::Failed, ActivationFilter::Pending].into();
                self.enablement.clear();
                self.origin.clear();
                self.load = [LoadFilter::Loaded, LoadFilter::NotFound].into();
                self.show_not_found = true;
            }
            FilterPreset::Active => {
                self.visible_types = systemd_kinds();
                self.show_templates = false;
                self.failed_only = false;
                self.activation = [ActivationFilter::Active].into();
                self.enablement.clear();
                self.origin.clear();
                self.load = [LoadFilter::Loaded, LoadFilter::NotFound].into();
                self.show_not_found = true;
            }
            FilterPreset::ModifiedGenerated => {
                self.visible_types = systemd_kinds();
                self.show_templates = false;
                self.failed_only = false;
                self.activation.clear();
                self.enablement.clear();
                self.origin = [
                    OriginFilter::Local,
                    OriginFilter::Extended,
                    OriginFilter::Generated,
                ]
                .into();
                self.load = [LoadFilter::Loaded, LoadFilter::NotFound].into();
                self.show_not_found = true;
            }
        }
    }

    pub fn includes(&self, record: &UnitRecord) -> bool {
        if !self.visible_types.contains(&record.kind) {
            return false;
        }
        if record.is_template && !self.show_templates {
            return false;
        }
        let not_found = record.load_state == "not-found" || record.active_state == "not-found";
        if not_found && !self.show_not_found {
            return false;
        }
        if !self.load.is_empty() && !self.load.iter().any(|filter| filter.matches(record)) {
            return false;
        }
        if self.failed_only && !record.is_failed_or_pending() {
            return false;
        }
        if !self.activation.is_empty()
            && !self.activation.iter().any(|filter| filter.matches(record))
        {
            return false;
        }
        if !self.enablement.is_empty()
            && !self.enablement.iter().any(|filter| filter.matches(record))
        {
            return false;
        }
        if !self.origin.is_empty() && !self.origin.iter().any(|filter| filter.matches(record)) {
            return false;
        }
        true
    }

    pub fn toggle_failed(&mut self) {
        self.failed_only = !self.failed_only;
        self.activation.clear();
    }
}

/// Debounce generation for the footer's lazy `UnitRuntimeInfo` fetch.
///
/// Each cursor move bumps the generation and aborts the previous task so a
/// stale completion cannot overwrite the current footer.
#[derive(Default)]
pub struct PendingRuntimeFetch {
    pub unit: Option<crate::backend::model::UnitId>,
    pub generation: u64,
    pub abort: Option<tokio::task::AbortHandle>,
}

impl Clone for PendingRuntimeFetch {
    fn clone(&self) -> Self {
        Self {
            unit: self.unit.clone(),
            generation: self.generation,
            abort: None,
        }
    }
}

impl fmt::Debug for PendingRuntimeFetch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRuntimeFetch")
            .field("unit", &self.unit)
            .field("generation", &self.generation)
            .field("has_abort", &self.abort.is_some())
            .finish()
    }
}

impl PendingRuntimeFetch {
    /// Start a new fetch generation for `unit`, aborting the previous one.
    pub fn begin(&mut self, unit: crate::backend::model::UnitId) -> u64 {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.unit = Some(unit);
        self.generation
    }

    pub fn set_abort(&mut self, generation: u64, abort: tokio::task::AbortHandle) {
        if self.generation == generation && self.unit.is_some() {
            if let Some(old) = self.abort.replace(abort) {
                old.abort();
            }
        } else {
            abort.abort();
        }
    }

    /// Invalidate the current generation and abort any pending task.
    pub fn cancel(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.unit = None;
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn current_unit(&self) -> Option<&crate::backend::model::UnitId> {
        self.unit.as_ref()
    }
}

/// Actual render-thread view state.
#[derive(Debug, Clone)]
pub struct ViewState {
    pub scope: ScopeFilter,
    pub sort: SortMode,
    pub footer: FooterMode,
    pub is_remote: bool,
    pub host_label: String,
    pub preview_mode: PreviewMode,
    pub journal_boot: JournalBoot,
    pub journal_priority: DefaultPriority,
    pub journal_order: LogOrder,
    pub journal_lines: Option<usize>,
    pub journal_after: Option<LogAge>,
    pub journal_before: Option<LogAge>,
    pub journal_color: bool,
    pub filter: FilterState,
    pub pending_runtime_fetch: PendingRuntimeFetch,
    pub toast_auto_refresh: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self::from_config(&AppConfig::default())
    }
}

impl ViewState {
    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            scope: match cfg.units.default_scope {
                DefaultScope::All => ScopeFilter::All,
                DefaultScope::System => ScopeFilter::System,
                DefaultScope::User => ScopeFilter::User,
            },
            sort: SortMode::from_default_sort(cfg.units.default_sort),
            footer: cfg.ui.footer_mode,
            is_remote: false,
            host_label: "local".to_string(),
            preview_mode: PreviewMode::from_default_preview(cfg.ui.default_preview),
            journal_boot: JournalBoot::from_default_boot(cfg.logs.default_boot),
            journal_priority: cfg.logs.default_priority,
            journal_order: cfg.logs.order,
            journal_lines: (cfg.logs.initial_lines > 0).then_some(cfg.logs.initial_lines),
            journal_after: None,
            journal_before: None,
            journal_color: cfg.logs.color_level == LogColorLevel::Systemd,
            filter: FilterState::from_config(cfg),
            pending_runtime_fetch: PendingRuntimeFetch::default(),
            toast_auto_refresh: true,
        }
    }

    pub fn cycle_scope(&mut self) -> ScopeFilter {
        self.scope = match self.scope {
            ScopeFilter::All => ScopeFilter::System,
            ScopeFilter::System => ScopeFilter::User,
            ScopeFilter::User => ScopeFilter::All,
        };
        self.scope
    }

    pub fn cycle_sort(&mut self) -> SortMode {
        self.sort = self.sort.next();
        self.sort
    }

    pub fn next_preview_mode(&mut self) -> PreviewMode {
        self.preview_mode = self.preview_mode.next();
        self.preview_mode
    }

    pub fn prev_preview_mode(&mut self) -> PreviewMode {
        self.preview_mode = self.preview_mode.prev();
        self.preview_mode
    }

    pub fn set_preview_mode(&mut self, mode: PreviewMode) {
        self.preview_mode = mode;
    }

    pub fn cycle_option(&mut self, option: CycleOption, turn: LogTurn) {
        match option {
            CycleOption::Footer => {
                self.footer =
                    match (self.footer, turn) {
                        (FooterMode::Full, LogTurn::Next)
                        | (FooterMode::Compact, LogTurn::Prev) => FooterMode::Compact,
                        (FooterMode::Compact, LogTurn::Next)
                        | (FooterMode::Hidden, LogTurn::Prev) => FooterMode::Hidden,
                        (FooterMode::Hidden, LogTurn::Next) | (FooterMode::Full, LogTurn::Prev) => {
                            FooterMode::Full
                        }
                    };
            }
            CycleOption::LogOrder => {
                self.journal_order = match (self.journal_order, turn) {
                    (LogOrder::Newest, LogTurn::Next) | (LogOrder::Follow, LogTurn::Prev) => {
                        LogOrder::Oldest
                    }
                    (LogOrder::Oldest, LogTurn::Next) | (LogOrder::Newest, LogTurn::Prev) => {
                        LogOrder::Follow
                    }
                    (LogOrder::Follow, LogTurn::Next) | (LogOrder::Oldest, LogTurn::Prev) => {
                        LogOrder::Newest
                    }
                };
            }
            CycleOption::LogLines => {
                let idx = LOG_LINE_PRESETS
                    .iter()
                    .position(|preset| *preset == self.journal_lines)
                    .unwrap_or(0);
                let next = match turn {
                    LogTurn::Next => (idx + 1) % LOG_LINE_PRESETS.len(),
                    LogTurn::Prev => (idx + LOG_LINE_PRESETS.len() - 1) % LOG_LINE_PRESETS.len(),
                };
                self.journal_lines = LOG_LINE_PRESETS[next];
            }
            CycleOption::LogAfter => self.journal_after = step_log_age(self.journal_after, turn),
            CycleOption::LogBefore => self.journal_before = step_log_age(self.journal_before, turn),
            CycleOption::LogBoot => {
                self.journal_boot =
                    match (self.journal_boot, turn) {
                        (JournalBoot::All, LogTurn::Next)
                        | (JournalBoot::Previous, LogTurn::Prev) => JournalBoot::Current,
                        (JournalBoot::Current, LogTurn::Next)
                        | (JournalBoot::All, LogTurn::Prev) => JournalBoot::Previous,
                        (JournalBoot::Previous, LogTurn::Next)
                        | (JournalBoot::Current, LogTurn::Prev) => JournalBoot::All,
                    };
            }
            CycleOption::LogPriority => {
                self.journal_priority = match (self.journal_priority, turn) {
                    (DefaultPriority::All, LogTurn::Next)
                    | (DefaultPriority::Err, LogTurn::Prev) => DefaultPriority::Warning,
                    (DefaultPriority::Warning, LogTurn::Next)
                    | (DefaultPriority::All, LogTurn::Prev) => DefaultPriority::Err,
                    (DefaultPriority::Err, LogTurn::Next)
                    | (DefaultPriority::Warning, LogTurn::Prev) => DefaultPriority::All,
                };
            }
            CycleOption::LogColor => self.journal_color = !self.journal_color,
        }
    }
}

thread_local! {
    static VIEW_STATE: RefCell<ViewState> = RefCell::new(ViewState::default());
}

pub struct VIEW;

impl VIEW {
    pub fn init(cfg: &AppConfig) {
        VIEW_STATE.with(|cell| {
            *cell.borrow_mut() = ViewState::from_config(cfg);
        });
    }

    pub fn set_state(state: ViewState) {
        VIEW_STATE.with(|cell| {
            *cell.borrow_mut() = state;
        });
    }

    pub fn with<R>(f: impl FnOnce(&ViewState) -> R) -> R {
        VIEW_STATE.with(|cell| f(&cell.borrow()))
    }

    pub fn with_mut<R>(f: impl FnOnce(&mut ViewState) -> R) -> R {
        VIEW_STATE.with(|cell| f(&mut cell.borrow_mut()))
    }

    pub fn scope() -> ScopeFilter {
        Self::with(|v| v.scope)
    }

    pub fn set_scope(scope: ScopeFilter) {
        Self::with_mut(|v| v.scope = scope);
    }

    pub fn sort() -> SortMode {
        Self::with(|v| v.sort)
    }

    pub fn set_sort(sort: SortMode) {
        Self::with_mut(|v| v.sort = sort);
    }

    pub fn footer_mode() -> FooterMode {
        Self::with(|v| v.footer)
    }

    pub fn is_remote() -> bool {
        Self::with(|v| v.is_remote)
    }

    pub fn host_label() -> String {
        Self::with(|v| v.host_label.clone())
    }

    pub fn set_footer_mode(mode: FooterMode) {
        Self::with_mut(|v| v.footer = mode);
    }

    pub fn toast_auto_refresh() -> bool {
        Self::with(|v| v.toast_auto_refresh)
    }

    pub fn set_toast_auto_refresh(enabled: bool) {
        Self::with_mut(|v| v.toast_auto_refresh = enabled);
    }

    pub fn filter() -> FilterState {
        Self::with(|v| v.filter.clone())
    }

    pub fn with_filter<R>(f: impl FnOnce(&FilterState) -> R) -> R {
        Self::with(|v| f(&v.filter))
    }

    pub fn with_filter_mut<R>(f: impl FnOnce(&mut FilterState) -> R) -> R {
        Self::with_mut(|v| f(&mut v.filter))
    }

    pub fn cycle_scope() -> ScopeFilter {
        Self::with_mut(|v| v.cycle_scope())
    }

    pub fn cycle_sort() -> SortMode {
        Self::with_mut(|v| v.cycle_sort())
    }

    pub fn preview_mode() -> PreviewMode {
        Self::with(|v| v.preview_mode)
    }

    pub fn set_preview_mode(mode: PreviewMode) {
        Self::with_mut(|v| v.set_preview_mode(mode));
    }

    pub fn next_preview_mode() -> PreviewMode {
        Self::with_mut(|v| v.next_preview_mode())
    }

    pub fn prev_preview_mode() -> PreviewMode {
        Self::with_mut(|v| v.prev_preview_mode())
    }

    pub fn journal_lines() -> Option<usize> {
        Self::with(|v| v.journal_lines)
    }

    pub fn journal_after() -> Option<LogAge> {
        Self::with(|v| v.journal_after)
    }

    pub fn journal_before() -> Option<LogAge> {
        Self::with(|v| v.journal_before)
    }

    pub fn journal_color() -> bool {
        Self::with(|v| v.journal_color)
    }

    pub fn cycle_option(option: CycleOption, turn: LogTurn) {
        Self::with_mut(|v| v.cycle_option(option, turn));
    }

    pub fn journal_boot() -> JournalBoot {
        Self::with(|v| v.journal_boot)
    }

    pub fn journal_priority() -> DefaultPriority {
        Self::with(|v| v.journal_priority)
    }

    pub fn journal_order() -> LogOrder {
        Self::with(|v| v.journal_order)
    }

    pub fn begin_runtime_fetch(unit: crate::backend::model::UnitId) -> u64 {
        Self::with_mut(|v| v.pending_runtime_fetch.begin(unit))
    }

    pub fn set_runtime_fetch_abort(generation: u64, abort: tokio::task::AbortHandle) {
        Self::with_mut(|v| v.pending_runtime_fetch.set_abort(generation, abort));
    }

    pub fn cancel_runtime_fetch() {
        Self::with_mut(|v| v.pending_runtime_fetch.cancel());
    }

    pub fn is_runtime_fetch_current(generation: u64) -> bool {
        Self::with(|v| v.pending_runtime_fetch.is_current(generation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_and_journal_modes_cycle_and_reset_from_config() {
        let mut view = ViewState::from_config(&AppConfig::default());
        assert_eq!(view.preview_mode, PreviewMode::Status);
        assert_eq!(view.next_preview_mode(), PreviewMode::Logs);
        assert_eq!(view.next_preview_mode(), PreviewMode::Deps);
        assert_eq!(view.next_preview_mode(), PreviewMode::Props);
        assert_eq!(view.next_preview_mode(), PreviewMode::Unit);
        assert_eq!(view.next_preview_mode(), PreviewMode::Status);
        assert_eq!(view.prev_preview_mode(), PreviewMode::Unit);
        view.set_preview_mode(PreviewMode::Deps);
        assert_eq!(view.preview_mode, PreviewMode::Deps);

        assert_eq!(view.journal_boot, JournalBoot::All);
        view.cycle_option(CycleOption::LogBoot, LogTurn::Next);
        assert_eq!(view.journal_boot, JournalBoot::Current);
        view.cycle_option(CycleOption::LogBoot, LogTurn::Next);
        assert_eq!(view.journal_boot, JournalBoot::Previous);
        view.cycle_option(CycleOption::LogBoot, LogTurn::Next);
        assert_eq!(view.journal_boot, JournalBoot::All);
        view.cycle_option(CycleOption::LogBoot, LogTurn::Prev);
        assert_eq!(view.journal_boot, JournalBoot::Previous);

        assert_eq!(view.journal_priority, DefaultPriority::All);
        view.cycle_option(CycleOption::LogPriority, LogTurn::Next);
        assert_eq!(view.journal_priority, DefaultPriority::Warning);
        view.cycle_option(CycleOption::LogPriority, LogTurn::Next);
        assert_eq!(view.journal_priority, DefaultPriority::Err);
        view.cycle_option(CycleOption::LogPriority, LogTurn::Next);
        assert_eq!(view.journal_priority, DefaultPriority::All);

        assert_eq!(view.journal_order, LogOrder::Newest);
        view.cycle_option(CycleOption::LogOrder, LogTurn::Next);
        assert_eq!(view.journal_order, LogOrder::Oldest);
        view.cycle_option(CycleOption::LogOrder, LogTurn::Next);
        assert_eq!(view.journal_order, LogOrder::Follow);
        view.cycle_option(CycleOption::LogOrder, LogTurn::Next);
        assert_eq!(view.journal_order, LogOrder::Newest);
        view.cycle_option(CycleOption::LogOrder, LogTurn::Prev);
        assert_eq!(view.journal_order, LogOrder::Follow);

        assert_eq!(view.journal_lines, None);
        view.cycle_option(CycleOption::LogLines, LogTurn::Next);
        assert_eq!(view.journal_lines, Some(100));
        view.cycle_option(CycleOption::LogLines, LogTurn::Prev);
        assert_eq!(view.journal_lines, None);
        view.cycle_option(CycleOption::LogAfter, LogTurn::Next);
        assert_eq!(view.journal_after, Some(LogAge::Hours(1)));
        view.cycle_option(CycleOption::LogAfter, LogTurn::Prev);
        assert_eq!(view.journal_after, None);
    }

    #[test]
    fn log_age_switches_units_after_one_unit() {
        assert_eq!(LogAge::Hours(23).next(), LogAge::Days(1));
        assert_eq!(LogAge::Days(1).next(), LogAge::Days(2));
        assert_eq!(LogAge::Days(1).prev(), Some(LogAge::Hours(23)));
        assert_eq!(LogAge::Days(2).label(), "2d ago");
        assert_eq!(LogAge::Days(2).journal_arg(), "-2d");
        assert_eq!(LogAge::Days(29).next(), LogAge::Months(1));
        assert_eq!(LogAge::Months(1).next(), LogAge::Months(2));
        assert_eq!(LogAge::Months(11).next(), LogAge::Years(1));
        assert_eq!(LogAge::Years(1).next(), LogAge::Years(2));
    }

    fn record(
        name: &str,
        kind: UnitKind,
        active: &str,
        enablement: Option<&str>,
        origin: UnitOrigin,
        drop_ins: &[&str],
    ) -> UnitRecord {
        let mut record = UnitRecord {
            id: crate::backend::model::UnitId::new(name, ScopeFilter::System.scopes()[0]),
            kind,
            stem: name.split('.').next().unwrap_or(name).to_string(),
            is_template: false,
            description: String::new(),
            load_state: "loaded".to_string(),
            active_state: active.to_string(),
            sub_state: "running".to_string(),
            enablement_state: enablement.map(str::to_string),
            file_path: None,
            need_daemon_reload: false,
            origin,
            runtime: None,
        };
        if !drop_ins.is_empty() {
            record.runtime = Some(crate::backend::model::UnitRuntimeInfo {
                origin,
                drop_in_paths: drop_ins.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            });
        }
        record
    }

    #[test]
    fn origin_filter_matches_provenance_and_drop_ins() {
        let local = record(
            "local.service",
            UnitKind::Service,
            "active",
            Some("enabled"),
            UnitOrigin::Local,
            &[],
        );
        let extended = record(
            "extended.service",
            UnitKind::Service,
            "active",
            Some("enabled"),
            UnitOrigin::Vendor,
            &["/etc/systemd/system/extended.service.d/override.conf"],
        );
        let generated = record(
            "generated.service",
            UnitKind::Service,
            "active",
            Some("static"),
            UnitOrigin::Generated,
            &[],
        );
        let vendor = record(
            "vendor.service",
            UnitKind::Service,
            "inactive",
            Some("disabled"),
            UnitOrigin::Vendor,
            &[],
        );
        let transient = record(
            "transient.scope",
            UnitKind::Scope,
            "active",
            None,
            UnitOrigin::Transient,
            &[],
        );

        let mut filter = FilterState {
            visible_types: all_unit_kinds(),
            show_not_found: true,
            load: [LoadFilter::Loaded, LoadFilter::NotFound].into(),
            ..Default::default()
        };

        filter.origin = [OriginFilter::Local].into();
        assert!(filter.includes(&local));
        assert!(!filter.includes(&extended));
        assert!(!filter.includes(&generated));
        assert!(!filter.includes(&vendor));
        assert!(!filter.includes(&transient));

        filter.origin = [OriginFilter::Extended].into();
        assert!(filter.includes(&extended));
        assert!(!filter.includes(&vendor));

        filter.origin = [OriginFilter::Generated].into();
        assert!(filter.includes(&generated));
        assert!(!filter.includes(&vendor));

        filter.origin = [OriginFilter::Vendor].into();
        assert!(filter.includes(&vendor));
        assert!(!filter.includes(&local));
        assert!(!filter.includes(&transient));

        filter.origin = [OriginFilter::Transient].into();
        assert!(filter.includes(&transient));
        assert!(!filter.includes(&local));

        filter.origin = [OriginFilter::Local, OriginFilter::Generated].into();
        assert!(filter.includes(&local));
        assert!(filter.includes(&generated));
        assert!(!filter.includes(&vendor));
    }

    #[test]
    fn presets_set_expected_types_activation_and_origins() {
        let mut filter = FilterState::default();
        filter.apply_preset(FilterPreset::AllTypes);
        assert_eq!(filter.visible_types, systemd_kinds());
        assert!(filter.show_templates);
        assert!(filter.load.contains(&LoadFilter::NotFound));

        filter.apply_preset(FilterPreset::ServicesTimers);
        assert_eq!(
            filter.visible_types,
            [UnitKind::Service, UnitKind::Timer].into()
        );
        assert!(!filter.show_templates);
        assert!(filter.activation.is_empty());

        filter.apply_preset(FilterPreset::Failed);
        assert!(filter.failed_only);
        assert_eq!(
            filter.activation,
            [ActivationFilter::Failed, ActivationFilter::Pending].into()
        );
        let failed = record(
            "failed.service",
            UnitKind::Service,
            "failed",
            None,
            UnitOrigin::Vendor,
            &[],
        );
        let active = record(
            "active.service",
            UnitKind::Service,
            "active",
            Some("enabled"),
            UnitOrigin::Vendor,
            &[],
        );
        assert!(filter.includes(&failed));
        assert!(!filter.includes(&active));

        filter.apply_preset(FilterPreset::Active);
        assert!(!filter.failed_only);
        assert_eq!(filter.activation, [ActivationFilter::Active].into());
        assert!(filter.includes(&active));
        assert!(!filter.includes(&failed));

        filter.apply_preset(FilterPreset::ModifiedGenerated);
        assert_eq!(
            filter.origin,
            [
                OriginFilter::Local,
                OriginFilter::Extended,
                OriginFilter::Generated,
            ]
            .into()
        );
        let local = record(
            "local.service",
            UnitKind::Service,
            "inactive",
            Some("disabled"),
            UnitOrigin::Local,
            &[],
        );
        let vendor = record(
            "vendor.service",
            UnitKind::Service,
            "inactive",
            Some("disabled"),
            UnitOrigin::Vendor,
            &[],
        );
        assert!(filter.includes(&local));
        assert!(!filter.includes(&vendor));

        filter.apply_preset(FilterPreset::Default);
        assert_eq!(filter.visible_types, default_types_for_test());
        assert!(filter.origin.is_empty());
        assert!(filter.activation.is_empty());
        assert!(!filter.failed_only);
    }

    fn default_types_for_test() -> BTreeSet<UnitKind> {
        [
            UnitKind::Service,
            UnitKind::Timer,
            UnitKind::Socket,
            UnitKind::Path,
            UnitKind::Mount,
        ]
        .into()
    }
}
