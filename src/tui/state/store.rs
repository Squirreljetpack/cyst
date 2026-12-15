//! Typed transient scratch storage for cross-handler/overlay handoffs.

use std::cell::RefCell;
use std::fmt::Debug;

use anymap::AnyMap;

use crate::backend::model::UnitId;

thread_local! {
    static TLS_MAP: RefCell<AnyMap> = RefCell::new(AnyMap::new());
}

/// Hashed unit ids selected before a worker restart, restored on `Event::Synced`.
#[derive(Debug, Clone, Default)]
pub struct PendingSelections(pub Vec<u64>);

/// Marker set by the action aliaser when accept should print the selection.
#[derive(Debug, Clone, Copy, Default)]
pub struct AcceptAsPrint;

/// Unit targets snapshotted when the action menu (or signal menu) opens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuActionContext {
    pub targets: Vec<UnitId>,
}

/// Cursor jump requested by `JumpRelated`, applied once the worker settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCursorJump(pub UnitId);

pub struct STORE;

impl STORE {
    pub fn set<T: 'static>(value: T) {
        TLS_MAP.with(|map| {
            map.borrow_mut().insert::<T>(value);
        });
    }

    pub fn get<T: Clone + 'static>() -> Option<T> {
        TLS_MAP.with(|map| map.borrow().get::<T>().cloned())
    }

    pub fn contains<T: 'static>() -> bool {
        TLS_MAP.with(|map| map.borrow().contains::<T>())
    }

    pub fn take<T: 'static>() -> Option<T> {
        TLS_MAP.with(|map| map.borrow_mut().remove::<T>())
    }

    pub fn with<T: 'static, R>(f: impl FnOnce(&T) -> R) -> Option<R> {
        TLS_MAP.with(|map| {
            let borrow = map.borrow();
            borrow.get::<T>().map(f)
        })
    }

    pub fn with_mut<T: 'static, R>(f: impl FnOnce(&mut T) -> R) -> Option<R> {
        TLS_MAP.with(|map| {
            let mut borrow = map.borrow_mut();
            borrow.get_mut::<T>().map(f)
        })
    }

    pub fn debug() {
        TLS_MAP.with(|map| {
            log::debug!("STORE: {:#?}", map.borrow());
        });
    }
}
