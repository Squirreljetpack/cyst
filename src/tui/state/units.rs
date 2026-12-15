//! Render-thread-owned unit store plus the nucleo row-index map.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use indexmap::IndexMap;

use crate::backend::{
    dbus::ServiceList,
    model::{ScopeFilter, UnitId, UnitOrigin, UnitRecord, UnitRuntimeInfo},
};
use crate::tui::columns::{UnitItem, sort_records};
use crate::tui::state::view::{FilterState, SortMode, VIEW};

/// Stable in-process hash of a unit id for selection restore across reloads.
pub fn hash_unit_id(id: &UnitId) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

#[derive(Debug, Clone, Default)]
pub struct UnitStore {
    pub units: IndexMap<UnitId, UnitRecord>,
    pub row_map: HashMap<UnitId, u32>,
}

type RecordFingerprint = (
    crate::backend::model::UnitKind,
    bool,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    bool,
    UnitOrigin,
);

fn display_fingerprint(record: &UnitRecord) -> RecordFingerprint {
    (
        record.kind,
        record.is_template,
        record.stem.clone(),
        record.description.clone(),
        record.load_state.clone(),
        record.active_state.clone(),
        record.sub_state.clone(),
        record.enablement_state.clone(),
        record.file_path.clone(),
        record.need_daemon_reload,
        record.origin,
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreUpdate {
    pub changed: Vec<UnitId>,
    pub requery: bool,
}

impl UnitStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    pub fn get(&self, id: &UnitId) -> Option<&UnitRecord> {
        self.units.get(id)
    }

    pub fn contains(&self, id: &UnitId) -> bool {
        self.units.contains_key(id)
    }

    /// Insert a new record or merge an update into an existing one.
    ///
    /// Updates coming from `ListUnits` omit enablement/file/runtime metadata;
    /// those fields are preserved when the incoming value is absent. Returns
    /// true when the record was newly inserted or any display-relevant field
    /// changed.
    pub fn insert_or_update(&mut self, incoming: UnitRecord) -> bool {
        let Some(existing) = self.units.get_mut(&incoming.id) else {
            self.units.insert(incoming.id.clone(), incoming);
            return true;
        };

        let before = display_fingerprint(existing);

        existing.kind = incoming.kind;
        existing.is_template = incoming.is_template;
        existing.stem = incoming.stem;
        if !incoming.description.is_empty() || existing.description.is_empty() {
            existing.description = incoming.description;
        }
        existing.load_state = incoming.load_state;
        existing.active_state = incoming.active_state;
        existing.sub_state = incoming.sub_state;
        if incoming.enablement_state.is_some() {
            existing.enablement_state = incoming.enablement_state;
        }
        if incoming.file_path.is_some() {
            existing.file_path = incoming.file_path;
        }
        if incoming.need_daemon_reload {
            existing.need_daemon_reload = true;
        }
        if incoming.origin != UnitOrigin::Unknown {
            existing.origin = incoming.origin;
        }
        if incoming.runtime.is_some() {
            existing.runtime = incoming.runtime;
        }

        display_fingerprint(existing) != before
    }

    /// Merge available unit-file records into the store.
    ///
    /// Existing loaded units only gain enablement/file/origin metadata; unit
    /// files absent from the loaded set are inserted as `not-loaded` records.
    pub fn merge_unit_files(&mut self, files: impl IntoIterator<Item = UnitRecord>) -> Vec<UnitId> {
        let mut changed = Vec::new();
        for file in files {
            if let Some(existing) = self.units.get_mut(&file.id) {
                let before = display_fingerprint(existing);
                if file.enablement_state.is_some() {
                    existing.enablement_state = file.enablement_state;
                }
                if file.file_path.is_some() {
                    existing.file_path = file.file_path;
                }
                if file.origin != UnitOrigin::Unknown {
                    existing.origin = file.origin;
                }
                if existing.description.is_empty() && !file.description.is_empty() {
                    existing.description = file.description;
                }
                if display_fingerprint(existing) != before {
                    changed.push(file.id);
                }
            } else {
                let id = file.id.clone();
                self.units.insert(id.clone(), file);
                changed.push(id);
            }
        }
        changed
    }

    /// Merge a fresh `ListUnits` result and reconcile units that disappeared
    /// from the refreshed scopes.
    ///
    /// Units in a refreshed scope that are absent from the incoming list but
    /// still have a unit file become `not-loaded` / `inactive` / `dead` in
    /// place. Transient units without a unit file are removed and signal that
    /// the worker must be requeried.
    pub fn apply_loaded_units(&mut self, list: ServiceList) -> StoreUpdate {
        let mut update = StoreUpdate::default();
        let mut incoming_ids = HashSet::new();
        for unit in list.units {
            let id = unit.id.clone();
            incoming_ids.insert(id.clone());
            let existed = self.units.contains_key(&id);
            let changed = self.insert_or_update(unit);
            if !existed {
                update.requery = true;
            } else if changed {
                update.changed.push(id);
            }
        }

        let absent: Vec<UnitId> = self
            .units
            .iter()
            .filter(|(id, _)| {
                list.refreshed_scopes.contains(&id.scope) && !incoming_ids.contains(*id)
            })
            .map(|(id, _)| id.clone())
            .collect();

        for id in absent {
            let has_file = self.units.get(&id).is_some_and(|record| {
                record.file_path.is_some() || record.enablement_state.is_some()
            });
            if has_file {
                let changed = {
                    let record = self.units.get_mut(&id).expect("unit exists");
                    let before = display_fingerprint(record);
                    record.load_state = "not-loaded".to_string();
                    record.active_state = "inactive".to_string();
                    record.sub_state = "dead".to_string();
                    display_fingerprint(record) != before
                };
                if changed {
                    update.changed.push(id);
                }
            } else {
                self.units.shift_remove(&id);
                self.row_map.remove(&id);
                update.requery = true;
            }
        }
        update
    }

    /// Merge available unit files and prune unloaded file-only records that
    /// vanished from disk. Returns the rows changed and whether a requery is
    /// required.
    pub fn apply_unit_files(&mut self, files: impl IntoIterator<Item = UnitRecord>) -> StoreUpdate {
        let files: Vec<UnitRecord> = files.into_iter().collect();
        let incoming_ids: HashSet<UnitId> = files.iter().map(|file| file.id.clone()).collect();
        let before_len = self.units.len();
        let changed = self.merge_unit_files(files);
        let mut requery = self.units.len() != before_len;

        let vanished: Vec<UnitId> = self
            .units
            .iter()
            .filter(|(id, record)| {
                record.load_state == "not-loaded"
                    && (record.file_path.is_some() || record.enablement_state.is_some())
                    && !incoming_ids.contains(*id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in vanished {
            self.units.shift_remove(&id);
            self.row_map.remove(&id);
            requery = true;
        }

        StoreUpdate { changed, requery }
    }

    /// Attach runtime properties to an existing unit. Returns false if the unit
    /// is no longer in the store.
    pub fn set_runtime_info(&mut self, id: &UnitId, info: UnitRuntimeInfo) -> bool {
        let Some(record) = self.units.get_mut(id) else {
            return false;
        };
        if !info.fragment_path.is_empty() {
            record.file_path = Some(info.fragment_path.clone());
        } else if !info.source_path.is_empty() {
            record.file_path = Some(info.source_path.clone());
        }
        record.need_daemon_reload = info.need_daemon_reload;
        if info.origin != UnitOrigin::Unknown {
            record.origin = info.origin;
        }
        record.runtime = Some(info);
        true
    }

    pub fn failed_count(&self) -> usize {
        self.units
            .values()
            .filter(|record| record.is_failed_or_pending())
            .count()
    }

    /// Filter and sort the store into worker items for the given view state.
    pub fn filtered_sorted_items(
        &self,
        filter: &FilterState,
        scope: ScopeFilter,
        sort: SortMode,
    ) -> Vec<UnitItem> {
        let mut records: Vec<UnitRecord> = self
            .units
            .values()
            .filter(|record| scope.includes(record.id.scope) && filter.includes(record))
            .cloned()
            .collect();
        sort_records(&mut records, sort);
        records.iter().map(UnitItem::from_record).collect()
    }

    pub fn set_row(&mut self, id: UnitId, idx: u32) {
        self.row_map.insert(id, idx);
    }

    pub fn row_for(&self, id: &UnitId) -> Option<u32> {
        self.row_map.get(id).copied()
    }

    pub fn clear_rows(&mut self) {
        self.row_map.clear();
    }

    pub fn indices_for_hashes(&self, hashes: &[u64]) -> Vec<u32> {
        let mut reverse: HashMap<u64, u32> = HashMap::new();
        for (id, idx) in &self.row_map {
            reverse.entry(hash_unit_id(id)).or_insert(*idx);
        }
        hashes
            .iter()
            .filter_map(|hash| reverse.get(hash).copied())
            .collect()
    }

    pub fn clear(&mut self) {
        self.units.clear();
        self.row_map.clear();
    }
}

thread_local! {
    static UNIT_STORE: RefCell<UnitStore> = RefCell::new(UnitStore::new());
}

pub struct UNITS;

impl UNITS {
    pub fn with<R>(f: impl FnOnce(&UnitStore) -> R) -> R {
        UNIT_STORE.with(|cell| f(&cell.borrow()))
    }

    pub fn with_mut<R>(f: impl FnOnce(&mut UnitStore) -> R) -> R {
        UNIT_STORE.with(|cell| f(&mut cell.borrow_mut()))
    }

    pub fn init(records: impl IntoIterator<Item = UnitRecord>) {
        UNIT_STORE.with(|cell| {
            let mut store = cell.borrow_mut();
            store.clear();
            for record in records {
                store.insert_or_update(record);
            }
        });
    }

    pub fn clear() {
        Self::with_mut(UnitStore::clear);
    }

    pub fn len() -> usize {
        Self::with(UnitStore::len)
    }

    pub fn is_empty() -> bool {
        Self::with(UnitStore::is_empty)
    }

    pub fn contains(id: &UnitId) -> bool {
        Self::with(|store| store.contains(id))
    }

    pub fn get(id: &UnitId) -> Option<UnitRecord> {
        Self::with(|store| store.get(id).cloned())
    }

    pub fn with_record<R>(id: &UnitId, f: impl FnOnce(&UnitRecord) -> R) -> Option<R> {
        Self::with(|store| store.get(id).map(f))
    }

    pub fn insert_or_update(record: UnitRecord) -> bool {
        Self::with_mut(|store| store.insert_or_update(record))
    }

    pub fn merge_unit_files(files: impl IntoIterator<Item = UnitRecord>) -> Vec<UnitId> {
        Self::with_mut(|store| store.merge_unit_files(files))
    }

    pub fn apply_loaded_units(list: ServiceList) -> StoreUpdate {
        Self::with_mut(|store| store.apply_loaded_units(list))
    }

    pub fn apply_unit_files(files: impl IntoIterator<Item = UnitRecord>) -> StoreUpdate {
        Self::with_mut(|store| store.apply_unit_files(files))
    }

    pub fn set_runtime_info(id: &UnitId, info: UnitRuntimeInfo) -> bool {
        Self::with_mut(|store| store.set_runtime_info(id, info))
    }

    pub fn failed_count() -> usize {
        Self::with(UnitStore::failed_count)
    }

    pub fn filtered_sorted_items() -> Vec<UnitItem> {
        let filter = VIEW::filter();
        let scope = VIEW::scope();
        let sort = VIEW::sort();
        Self::with(|store| store.filtered_sorted_items(&filter, scope, sort))
    }

    pub fn filtered_sorted_items_for(
        filter: &FilterState,
        scope: ScopeFilter,
        sort: SortMode,
    ) -> Vec<UnitItem> {
        Self::with(|store| store.filtered_sorted_items(filter, scope, sort))
    }

    pub fn set_row(id: UnitId, idx: u32) {
        Self::with_mut(|store| store.set_row(id, idx));
    }

    pub fn row_for(id: &UnitId) -> Option<u32> {
        Self::with(|store| store.row_for(id))
    }

    pub fn clear_rows() {
        Self::with_mut(UnitStore::clear_rows);
    }

    pub fn indices_for_hashes(hashes: &[u64]) -> Vec<u32> {
        Self::with(|store| store.indices_for_hashes(hashes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::model::{UnitKind, UnitScope};

    fn record(
        name: &str,
        scope: UnitScope,
        load: &str,
        active: &str,
        file: Option<&str>,
        enablement: Option<&str>,
    ) -> UnitRecord {
        let id = UnitId::new(name, scope);
        UnitRecord {
            kind: UnitKind::from_unit_name(&id.name),
            stem: id.unit_stem().to_string(),
            is_template: id.is_template(),
            id,
            description: format!("{name} desc"),
            load_state: load.to_string(),
            active_state: active.to_string(),
            sub_state: "running".to_string(),
            enablement_state: enablement.map(str::to_string),
            file_path: file.map(str::to_string),
            need_daemon_reload: false,
            origin: UnitOrigin::Vendor,
            runtime: None,
        }
    }

    #[test]
    fn unloaded_unit_files_flip_in_place_while_transients_are_removed() {
        let mut store = UnitStore::new();
        let file_unit = record(
            "kept.service",
            UnitScope::System,
            "loaded",
            "active",
            Some("/usr/lib/systemd/system/kept.service"),
            Some("enabled"),
        );
        let transient = record(
            "temp.scope",
            UnitScope::System,
            "loaded",
            "active",
            None,
            None,
        );
        let other_scope = record(
            "other.service",
            UnitScope::User,
            "loaded",
            "active",
            Some("/home/u/.config/systemd/user/other.service"),
            Some("enabled"),
        );
        store.insert_or_update(file_unit);
        store.insert_or_update(transient);
        store.insert_or_update(other_scope);

        let update = store.apply_loaded_units(ServiceList {
            units: Vec::new(),
            refreshed_scopes: vec![UnitScope::System],
        });

        let kept = store
            .get(&UnitId::new("kept.service", UnitScope::System))
            .expect("unit with a file stays in place");
        assert_eq!(kept.load_state, "not-loaded");
        assert_eq!(kept.active_state, "inactive");
        assert_eq!(kept.sub_state, "dead");
        assert!(update.changed.contains(&kept.id));

        assert!(
            !store.contains(&UnitId::new("temp.scope", UnitScope::System)),
            "transient unit must be removed"
        );
        assert!(update.requery);

        let other = store
            .get(&UnitId::new("other.service", UnitScope::User))
            .expect("unrefreshed scope stays untouched");
        assert_eq!(other.load_state, "loaded");
        assert_eq!(other.active_state, "active");
    }

    #[test]
    fn vanished_unit_files_are_pruned_but_loaded_units_remain() {
        let mut store = UnitStore::new();
        let unloaded_file = record(
            "gone.service",
            UnitScope::System,
            "not-loaded",
            "inactive",
            Some("/usr/lib/systemd/system/gone.service"),
            Some("disabled"),
        );
        let loaded = record(
            "running.service",
            UnitScope::System,
            "loaded",
            "active",
            Some("/usr/lib/systemd/system/running.service"),
            Some("enabled"),
        );
        store.insert_or_update(unloaded_file);
        store.insert_or_update(loaded);

        let update = store.apply_unit_files(std::iter::empty());
        assert!(
            !store.contains(&UnitId::new("gone.service", UnitScope::System)),
            "vanished unloaded unit-file record must be pruned"
        );
        assert!(
            store.contains(&UnitId::new("running.service", UnitScope::System)),
            "loaded units are not pruned as unit files"
        );
        assert!(update.requery);
    }
}
