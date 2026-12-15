use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum UnitScope {
    #[default]
    System,
    User,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ScopeFilter {
    #[default]
    All,
    System,
    User,
}

impl ScopeFilter {
    pub fn includes(self, scope: UnitScope) -> bool {
        match self {
            Self::All => true,
            Self::System => scope == UnitScope::System,
            Self::User => scope == UnitScope::User,
        }
    }

    pub fn scopes(self) -> Vec<UnitScope> {
        match self {
            Self::All => vec![UnitScope::System, UnitScope::User],
            Self::System => vec![UnitScope::System],
            Self::User => vec![UnitScope::User],
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum UnitKind {
    Service,
    Timer,
    Socket,
    Path,
    Mount,
    Automount,
    Target,
    Slice,
    Scope,
    Device,
    Swap,
    #[default]
    Other,
}

impl UnitKind {
    pub fn from_unit_name(name: &str) -> Self {
        let Some((_, ext)) = name.rsplit_once('.') else {
            return Self::Other;
        };
        match ext {
            "service" => Self::Service,
            "timer" => Self::Timer,
            "socket" => Self::Socket,
            "path" => Self::Path,
            "mount" => Self::Mount,
            "automount" => Self::Automount,
            "target" => Self::Target,
            "slice" => Self::Slice,
            "scope" => Self::Scope,
            "device" => Self::Device,
            "swap" => Self::Swap,
            _ => Self::Other,
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Service => "svc",
            Self::Timer => "tmr",
            Self::Socket => "sock",
            Self::Path => "path",
            Self::Mount => "mnt",
            Self::Automount => "amnt",
            Self::Target => "tgt",
            Self::Slice => "slc",
            Self::Scope => "scp",
            Self::Device => "dev",
            Self::Swap => "swp",
            Self::Other => "unit",
        }
    }

    pub fn ext(self) -> &'static str {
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
            Self::Other => "",
        }
    }

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Service => 0,
            Self::Timer => 1,
            Self::Socket => 2,
            Self::Path => 3,
            Self::Mount => 4,
            Self::Automount => 5,
            Self::Target => 6,
            Self::Slice => 7,
            Self::Scope => 8,
            Self::Swap => 9,
            Self::Device => 10,
            Self::Other => 11,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnitOrigin {
    Local,
    Vendor,
    Runtime,
    Generated,
    Transient,
    User,
    #[default]
    Unknown,
}

/// Classify a unit using metadata returned by `systemctl show`.
///
/// `source_path` is used when `fragment_path` is empty, which is common for
/// generated compatibility units. This intentionally describes provenance,
/// not enablement state.
pub fn classify_unit_origin(
    scope: UnitScope,
    fragment_path: &str,
    source_path: &str,
    transient: bool,
) -> UnitOrigin {
    if transient {
        return UnitOrigin::Transient;
    }
    if scope == UnitScope::User {
        return UnitOrigin::User;
    }

    let path = if fragment_path.is_empty() {
        source_path
    } else {
        fragment_path
    };
    if path.starts_with("/run/systemd/generator") {
        UnitOrigin::Generated
    } else if path.starts_with("/run/systemd/") {
        UnitOrigin::Runtime
    } else if path.starts_with("/etc/systemd/") || path.starts_with("/etc/init.d/") {
        UnitOrigin::Local
    } else if path.starts_with("/usr/lib/systemd/") || path.starts_with("/lib/systemd/") {
        UnitOrigin::Vendor
    } else {
        UnitOrigin::Unknown
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnitId {
    pub name: String,
    pub scope: UnitScope,
}

impl UnitId {
    pub fn new(name: impl Into<String>, scope: UnitScope) -> Self {
        Self {
            name: name.into(),
            scope,
        }
    }

    /// Whether this identifies a unit template rather than a concrete instance.
    ///
    /// `foo@.service` is a template; `foo@bar.service` is an instance. Checking
    /// for `@.` anywhere would misclassify instances whose name starts with a
    /// dot, like `foo@.hidden.service`.
    pub fn is_template(&self) -> bool {
        unit_name_is_template(&self.name)
    }

    /// Trim the unit extension while preserving the trailing `@` on templates.
    pub fn unit_stem(&self) -> &str {
        let kind = UnitKind::from_unit_name(&self.name);
        if kind == UnitKind::Other {
            return &self.name;
        }
        let Some((stem, _)) = self.name.rsplit_once('.') else {
            return &self.name;
        };
        stem
    }
}

pub fn unit_name_is_template(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, _)| stem.ends_with('@'))
}

pub fn unit_stem(name: &str) -> &str {
    let kind = UnitKind::from_unit_name(name);
    if kind == UnitKind::Other {
        return name;
    }
    name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name)
}

/// Decode systemd's `\xHH` escapes into UTF-8 (e.g. `\x2d` -> `-`, `\x20` -> ` `).
///
/// Invalid sequences are left untouched so display text never loses data born
/// from an unexpected or incomplete escape.
pub fn unescape_systemd_name(s: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    fn flush(out: &mut String, run: &mut Vec<(u8, String)>) {
        let mut idx = 0;
        while idx < run.len() {
            let mut decoded = None;
            for take in 1..=(run.len() - idx).min(4) {
                let bytes: Vec<u8> = run[idx..idx + take].iter().map(|(b, _)| *b).collect();
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    decoded = Some((text.to_string(), take));
                    break;
                }
            }
            if let Some((text, take)) = decoded {
                out.push_str(&text);
                idx += take;
            } else {
                out.push_str(&run[idx].1);
                idx += 1;
            }
        }
        run.clear();
    }

    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut run: Vec<(u8, String)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'x'
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 2]), hex(bytes[i + 3]))
        {
            run.push(((hi << 4) | lo, s[i..i + 4].to_string()));
            i += 4;
            continue;
        }
        if !run.is_empty() {
            flush(&mut out, &mut run);
        }
        let ch = s[i..].chars().next().expect("char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut out, &mut run);
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitRecord {
    pub id: UnitId,
    pub kind: UnitKind,
    pub stem: String,
    pub is_template: bool,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub enablement_state: Option<String>,
    pub file_path: Option<String>,
    pub need_daemon_reload: bool,
    pub origin: UnitOrigin,
    pub runtime: Option<UnitRuntimeInfo>,
}

impl UnitRecord {
    /// Whether the unit belongs in the failed/attention view: failed units plus
    /// units in a pending transition state.
    pub fn is_failed_or_pending(&self) -> bool {
        matches!(
            self.active_state.as_str(),
            "failed" | "activating" | "deactivating" | "reloading"
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitRuntimeInfo {
    pub fragment_path: String,
    pub source_path: String,
    pub drop_in_paths: Vec<String>,
    pub transient: bool,
    pub need_daemon_reload: bool,
    pub unit_file_preset: Option<String>,
    pub active_enter_timestamp: Option<String>,
    pub inactive_enter_timestamp: Option<String>,
    pub can_reload: Option<bool>,
    pub triggers: Vec<String>,
    pub triggered_by: Vec<String>,
    pub origin: UnitOrigin,

    // Service
    pub main_pid: Option<u32>,
    pub memory_current: Option<u64>,
    pub tasks_current: Option<u64>,
    pub cpu_usage_nsec: Option<u64>,
    pub n_restarts: Option<u32>,
    pub result: Option<String>,
    pub exec_main_status: Option<i32>,

    // Timer
    pub next_elapse: Option<String>,
    pub last_trigger: Option<String>,
    pub triggered_unit: Option<String>,
    pub timer_schedules: Vec<String>,
    pub persistent: Option<bool>,
    pub randomized_delay: Option<String>,
    pub accuracy: Option<String>,

    // Socket
    pub listen: Vec<String>,
    pub n_accepted: Option<u64>,
    pub n_connections: Option<u64>,

    // Mount / Automount
    pub where_path: Option<String>,
    pub what_source: Option<String>,
    pub fs_type: Option<String>,
    pub mount_options: Option<String>,

    // Path
    pub paths: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::unescape_systemd_name;

    #[test]
    fn unescapes_valid_systemd_hex_sequences_into_utf8() {
        assert_eq!(
            unescape_systemd_name("foo\\x2dbar\\x20baz.service"),
            "foo-bar baz.service"
        );
        assert_eq!(
            unescape_systemd_name("caf\\xc3\\xa9.service"),
            "café.service"
        );
        assert_eq!(
            unescape_systemd_name("keep\\xzz and \\xff sequences"),
            "keep\\xzz and \\xff sequences"
        );
        assert_eq!(unescape_systemd_name("plain-name"), "plain-name");
    }
}
