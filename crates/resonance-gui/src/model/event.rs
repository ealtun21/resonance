//! The one channel from background threads to the UI, and what an event changed.

use super::browser::FsEvent;
use super::service::ServiceEvent;
use super::worker::DaemonEvent;
use std::ops::{BitOr, BitOrAssign};

pub(crate) enum AppEvent {
    Daemon(DaemonEvent),
    Service(ServiceEvent),
    Files(FsEvent),
    // placeholder payload: `model/reference.rs` is replaced at integration
    Reference(crate::model::reference::RefEvent),
}

/// Set of things the UI must re-render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Changes(u16);

impl Changes {
    pub(crate) const NONE: Self = Self(0);
    /// Chain, devices, mixers: anything in `DaemonState` except the meters.
    pub(crate) const STATE: Self = Self(1);
    pub(crate) const METERS: Self = Self(1 << 1);
    /// Saved profiles, their summaries, or the preset list.
    pub(crate) const PROFILES: Self = Self(1 << 2);
    pub(crate) const MAPPINGS: Self = Self(1 << 3);
    pub(crate) const CONNECTION: Self = Self(1 << 4);
    pub(crate) const SERVICE: Self = Self(1 << 5);
    pub(crate) const STATUS: Self = Self(1 << 6);
    pub(crate) const PREFS: Self = Self(1 << 7);
    pub(crate) const REFERENCE: Self = Self(1 << 8);
    /// `Model::take_profile_events` has something for the reference layer.
    pub(crate) const PROFILE_EVENTS: Self = Self(1 << 9);
    /// The open file dialog got a listing or a preview.
    pub(crate) const FILES: Self = Self(1 << 10);
    /// "Save and quit" has saved: close the window now.
    pub(crate) const QUIT: Self = Self(1 << 11);

    pub(crate) const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether any flag of `other` is set.
    pub(crate) const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// These flags with those of `other` cleared.
    #[must_use]
    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl BitOr for Changes {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl BitOrAssign for Changes {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
