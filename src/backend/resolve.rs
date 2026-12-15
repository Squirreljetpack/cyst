use std::fmt;

use super::model::{ScopeFilter, UnitId, UnitKind, UnitRecord, UnitScope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveMode {
    ReadOnly,
    Mutating,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    NotFound(String),
    Ambiguous(Vec<UnitId>),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(query) => write!(f, "unit not found: {query}"),
            Self::Ambiguous(candidates) => {
                let list = candidates
                    .iter()
                    .map(|id| match id.scope {
                        UnitScope::System => format!("{} [system]", id.name),
                        UnitScope::User => format!("{} [user]", id.name),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "ambiguous unit, matches multiple units: {list}")
            }
        }
    }
}

impl std::error::Error for ResolveError {}

fn template_name_for_instance(query: &str) -> Option<String> {
    let kind = UnitKind::from_unit_name(query);
    if kind == UnitKind::Other {
        return None;
    }
    let suffix = format!(".{}", kind.ext());
    let stem = query.strip_suffix(&suffix)?;
    let (prefix, instance) = stem.split_once('@')?;
    if prefix.is_empty() || instance.is_empty() {
        return None;
    }
    Some(format!("{prefix}@.{}", kind.ext()))
}

/// Resolve a CLI query to one or more concrete unit ids.
///
/// Queries with a known unit extension match only that unit (or instantiate a
/// matching template when the concrete instance is not loaded). Bare names
/// prefer `<name>.service`, then units whose stem equals `<name>`. Read-only
/// queries may return multiple matches; mutating queries reject any query that
/// matches more than one unit.
pub fn resolve_units(
    records: &[UnitRecord],
    query: &str,
    scope_filter: ScopeFilter,
    mode: ResolveMode,
) -> Result<Vec<UnitId>, ResolveError> {
    let candidates: Vec<&UnitRecord> = records
        .iter()
        .filter(|record| scope_filter.includes(record.id.scope))
        .collect();

    let mut ids: Vec<UnitId> = if UnitKind::from_unit_name(query) != UnitKind::Other {
        let exact: Vec<UnitId> = candidates
            .iter()
            .filter(|record| record.id.name == query)
            .map(|record| record.id.clone())
            .collect();
        if !exact.is_empty() {
            exact
        } else if let Some(template_name) = template_name_for_instance(query) {
            candidates
                .iter()
                .filter(|record| record.id.name == template_name)
                .map(|record| UnitId::new(query, record.id.scope))
                .collect()
        } else {
            Vec::new()
        }
    } else {
        let service_name = format!("{query}.service");
        let service_matches: Vec<UnitId> = candidates
            .iter()
            .filter(|record| record.id.name == service_name)
            .map(|record| record.id.clone())
            .collect();
        if !service_matches.is_empty() {
            service_matches
        } else {
            candidates
                .iter()
                .filter(|record| record.stem == query)
                .map(|record| record.id.clone())
                .collect()
        }
    };

    if ids.is_empty() {
        return Err(ResolveError::NotFound(query.to_string()));
    }

    ids.sort();
    ids.dedup();

    if mode == ResolveMode::Mutating && ids.len() > 1 {
        return Err(ResolveError::Ambiguous(ids));
    }

    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::model::{UnitKind, UnitOrigin};

    fn record(name: &str, scope: UnitScope) -> UnitRecord {
        let id = UnitId::new(name, scope);
        UnitRecord {
            kind: UnitKind::from_unit_name(&id.name),
            stem: id.unit_stem().to_string(),
            is_template: id.is_template(),
            id,
            description: String::new(),
            load_state: "loaded".into(),
            active_state: "inactive".into(),
            sub_state: "dead".into(),
            enablement_state: None,
            file_path: None,
            need_daemon_reload: false,
            origin: UnitOrigin::Unknown,
            runtime: None,
        }
    }

    fn records() -> Vec<UnitRecord> {
        vec![
            record("nginx.service", UnitScope::System),
            record("nginx.service", UnitScope::User),
            record("fstrim.timer", UnitScope::System),
            record("docker.service", UnitScope::System),
            record("docker.socket", UnitScope::System),
        ]
    }

    #[test]
    fn bare_names_prefer_service_then_fall_back_to_any_extension() {
        let records = records();
        let resolved = resolve_units(
            &records,
            "docker",
            ScopeFilter::System,
            ResolveMode::ReadOnly,
        )
        .unwrap();
        assert_eq!(resolved, [UnitId::new("docker.service", UnitScope::System)]);

        let resolved =
            resolve_units(&records, "fstrim", ScopeFilter::All, ResolveMode::ReadOnly).unwrap();
        assert_eq!(resolved, [UnitId::new("fstrim.timer", UnitScope::System)]);
    }

    #[test]
    fn exact_names_return_both_scopes_for_read_only_and_reject_for_mutating() {
        let records = records();
        let read_only = resolve_units(
            &records,
            "nginx.service",
            ScopeFilter::All,
            ResolveMode::ReadOnly,
        )
        .unwrap();
        assert_eq!(
            read_only,
            [
                UnitId::new("nginx.service", UnitScope::System),
                UnitId::new("nginx.service", UnitScope::User),
            ]
        );

        let ambiguous = resolve_units(
            &records,
            "nginx.service",
            ScopeFilter::All,
            ResolveMode::Mutating,
        )
        .unwrap_err();
        assert!(matches!(ambiguous, ResolveError::Ambiguous(ids) if ids.len() == 2));

        let narrowed = resolve_units(
            &records,
            "nginx.service",
            ScopeFilter::User,
            ResolveMode::Mutating,
        )
        .unwrap();
        assert_eq!(narrowed, [UnitId::new("nginx.service", UnitScope::User)]);
    }

    #[test]
    fn resolves_dotted_stems_without_prefix_matching() {
        let records = vec![
            record("org.cups.cupsd.service", UnitScope::System),
            record("foo.bar.service", UnitScope::System),
        ];
        let resolved = resolve_units(
            &records,
            "org.cups.cupsd",
            ScopeFilter::All,
            ResolveMode::ReadOnly,
        )
        .unwrap();
        assert_eq!(
            resolved,
            [UnitId::new("org.cups.cupsd.service", UnitScope::System)]
        );
        assert_eq!(
            resolve_units(&records, "foo", ScopeFilter::All, ResolveMode::ReadOnly),
            Err(ResolveError::NotFound("foo".into()))
        );
    }

    #[test]
    fn mutating_rejects_same_scope_ambiguity() {
        let records = vec![
            record("foo.timer", UnitScope::System),
            record("foo.socket", UnitScope::System),
        ];
        let read_only =
            resolve_units(&records, "foo", ScopeFilter::All, ResolveMode::ReadOnly).unwrap();
        assert_eq!(read_only.len(), 2);
        let ambiguous =
            resolve_units(&records, "foo", ScopeFilter::All, ResolveMode::Mutating).unwrap_err();
        assert!(matches!(ambiguous, ResolveError::Ambiguous(ids) if ids.len() == 2));
    }

    #[test]
    fn resolves_unloaded_template_instances() {
        let records = vec![record("foo@.service", UnitScope::System)];
        let resolved = resolve_units(
            &records,
            "foo@bar.service",
            ScopeFilter::All,
            ResolveMode::ReadOnly,
        )
        .unwrap();
        assert_eq!(
            resolved,
            [UnitId::new("foo@bar.service", UnitScope::System)]
        );

        let both_scopes = vec![
            record("foo@.service", UnitScope::System),
            record("foo@.service", UnitScope::User),
        ];
        let ambiguous = resolve_units(
            &both_scopes,
            "foo@bar.service",
            ScopeFilter::All,
            ResolveMode::Mutating,
        )
        .unwrap_err();
        assert!(matches!(ambiguous, ResolveError::Ambiguous(ids) if ids.len() == 2));
    }

    #[test]
    fn missing_units_report_not_found() {
        let records = records();
        assert_eq!(
            resolve_units(&records, "missing", ScopeFilter::All, ResolveMode::ReadOnly,),
            Err(ResolveError::NotFound("missing".into()))
        );
    }
}
