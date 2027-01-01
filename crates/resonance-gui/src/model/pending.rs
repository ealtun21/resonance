//! Values the user just set, shown until the daemon reports them back. Without
//! this a dragged slider would jump back to each older snapshot.

use super::profiles::{IrRef, Phase};
use resonance_ipc::{BandState, Command, DaemonState, EffectsState, FxEffectId};
use std::time::{Duration, Instant};

/// Backends round volumes, so an exact match may never come.
const TOLERANCE: f64 = 0.005;
/// After this the daemon's own value wins.
pub(super) const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pending {
    Preamp(f64),
    Power(bool),
    Effects(EffectsState),
    Bands(Vec<BandState>),
    Dither(Option<u32>),
    Phase(Phase),
    /// Shown only where the daemon has the details already: not for a file still loading.
    Convolution(Option<IrRef>),
    AppVolume {
        key: String,
        volume: f64,
    },
    AppMute {
        key: String,
        muted: bool,
    },
    SinkVolume {
        name: String,
        volume: f64,
    },
    SinkMute {
        name: String,
        muted: bool,
    },
}

impl Pending {
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::AppVolume { key: a, .. }, Self::AppVolume { key: b, .. })
            | (Self::AppMute { key: a, .. }, Self::AppMute { key: b, .. })
            | (Self::SinkVolume { name: a, .. }, Self::SinkVolume { name: b, .. })
            | (Self::SinkMute { name: a, .. }, Self::SinkMute { name: b, .. }) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    const fn is_chain(&self) -> bool {
        match self {
            Self::Preamp(_)
            | Self::Power(_)
            | Self::Effects(_)
            | Self::Bands(_)
            | Self::Dither(_)
            | Self::Phase(_)
            | Self::Convolution(_) => true,
            Self::AppVolume { .. }
            | Self::AppMute { .. }
            | Self::SinkVolume { .. }
            | Self::SinkMute { .. } => false,
        }
    }

    /// Whether `command` is what sets this value.
    fn is_set_by(&self, command: &Command) -> bool {
        match (self, command) {
            (
                Self::Preamp(_) | Self::Power(_) | Self::Effects(_) | Self::Bands(_),
                Command::ApplyState { .. },
            )
            | (Self::Preamp(_), Command::SetPreamp { .. })
            | (Self::Power(_), Command::SetPower { .. })
            | (Self::Dither(_), Command::SetDither { .. })
            | (Self::Phase(_), Command::SetPhaseMode { .. })
            | (
                Self::Convolution(_),
                Command::SetConvolutionIr { .. }
                | Command::ClearConvolutionIr
                | Command::SetConvolutionEnabled { .. },
            )
            | (
                Self::Effects(_),
                Command::SetEffectIntensity { .. } | Command::SetEffectEnabled { .. },
            )
            | (
                Self::Bands(_),
                Command::SetBand { .. }
                | Command::AddBand { .. }
                | Command::RemoveBand { .. }
                | Command::SetBandEnabled { .. }
                | Command::SetBandType { .. }
                | Command::SetBandSlope { .. }
                | Command::SetBandScope { .. }
                | Command::SetBandDynamics { .. }
                | Command::SetBandChannels { .. },
            ) => true,
            (Self::AppVolume { key: a, .. }, Command::SetAppVolume { key: b, .. })
            | (Self::AppMute { key: a, .. }, Command::SetAppMute { key: b, .. })
            | (Self::SinkVolume { name: a, .. }, Command::SetSinkVolume { name: b, .. })
            | (Self::SinkMute { name: a, .. }, Command::SetSinkMute { name: b, .. }) => a == b,
            _ => false,
        }
    }

    /// The daemon reports this value, or its target is gone.
    fn is_settled(&self, s: &DaemonState) -> bool {
        match self {
            Self::Preamp(db) => close(*db, s.preamp_db),
            Self::Power(on) => *on == s.enabled,
            Self::Effects(effects) => FxEffectId::ALL.into_iter().all(|id| {
                let ((a, a_on), (b, b_on)) = (effects.get(id), s.effects.get(id));
                a_on == b_on && close(a, b)
            }),
            Self::Bands(bands) => *bands == s.bands,
            Self::Dither(bits) => *bits == s.dither_bits,
            Self::Phase(phase) => *phase == Phase::from_linear(s.phase_mode_linear),
            Self::Convolution(ir) => *ir == s.convolution.as_ref().map(IrRef::from),
            Self::AppVolume { key, volume } => {
                let mut apps = s.apps.iter();
                apps.find(|a| a.key == *key)
                    .is_none_or(|a| close(*volume, a.volume))
            }
            Self::AppMute { key, muted } => {
                let mut apps = s.apps.iter();
                apps.find(|a| a.key == *key)
                    .is_none_or(|a| a.muted == *muted)
            }
            Self::SinkVolume { name, volume } => {
                let mut sinks = s.sinks.iter();
                sinks
                    .find(|a| a.name == *name)
                    .is_none_or(|a| close(*volume, a.volume))
            }
            Self::SinkMute { name, muted } => {
                let mut sinks = s.sinks.iter();
                sinks
                    .find(|a| a.name == *name)
                    .is_none_or(|a| a.muted == *muted)
            }
        }
    }

    fn apply(&self, s: &mut DaemonState) {
        match self {
            Self::Preamp(db) => s.preamp_db = *db,
            Self::Power(on) => s.enabled = *on,
            Self::Effects(effects) => s.effects = effects.clone(),
            Self::Bands(bands) => s.bands.clone_from(bands),
            Self::Dither(bits) => s.dither_bits = *bits,
            Self::Phase(phase) => s.phase_mode_linear = *phase == Phase::Linear,
            Self::Convolution(None) => s.convolution = None,
            Self::Convolution(Some(ir)) => {
                if let Some(loaded) = s.convolution.as_mut().filter(|c| c.path == ir.path) {
                    loaded.enabled = ir.enabled;
                }
            }
            Self::AppVolume { key, volume } => {
                for app in s.apps.iter_mut().filter(|a| a.key == *key) {
                    app.volume = *volume;
                }
            }
            Self::AppMute { key, muted } => {
                for app in s.apps.iter_mut().filter(|a| a.key == *key) {
                    app.muted = *muted;
                }
            }
            Self::SinkVolume { name, volume } => {
                for sink in s.sinks.iter_mut().filter(|a| a.name == *name) {
                    sink.volume = *volume;
                }
            }
            Self::SinkMute { name, muted } => {
                for sink in s.sinks.iter_mut().filter(|a| a.name == *name) {
                    sink.muted = *muted;
                }
            }
        }
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= TOLERANCE
}

#[derive(Debug, Default)]
pub(super) struct Overlay(Vec<(Pending, Instant)>);

impl Overlay {
    pub(super) fn set(&mut self, value: Pending, now: Instant) {
        self.0.retain(|(p, _)| !p.same_target(&value));
        self.0.push((value, now));
    }

    /// Drop what a new snapshot confirms. An older one proves nothing about a later edit.
    pub(super) fn settle(&mut self, fresh: &DaemonState) {
        self.0.retain(|(p, _)| !p.is_settled(fresh));
    }

    /// Drop what waited too long, then patch the rest over `raw`.
    pub(super) fn patch(&mut self, raw: &DaemonState, now: Instant) -> DaemonState {
        self.0
            .retain(|(_, since)| now.saturating_duration_since(*since) < TIMEOUT);
        let mut view = raw.clone();
        for (pending, _) in &self.0 {
            pending.apply(&mut view);
        }
        view
    }

    pub(super) fn has_expired(&self, now: Instant) -> bool {
        self.0
            .iter()
            .any(|(_, since)| now.saturating_duration_since(*since) >= TIMEOUT)
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// The impulse response asked for, which can still be loading.
    pub(super) fn convolution(&self) -> Option<&Option<IrRef>> {
        self.0.iter().find_map(|(p, _)| match p {
            Pending::Convolution(ir) => Some(ir),
            _ => None,
        })
    }

    /// `command` failed: the daemon's own values win again.
    pub(super) fn clear_set_by(&mut self, command: &Command) {
        self.0.retain(|(p, _)| !p.is_set_by(command));
    }

    /// The whole chain is about to be replaced by something else.
    pub(super) fn clear_chain(&mut self) {
        self.0.retain(|(p, _)| !p.is_chain());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo;

    fn volume(v: f64) -> Pending {
        Pending::AppVolume {
            key: "firefox.41".into(),
            volume: v,
        }
    }

    fn shown(state: &DaemonState) -> f64 {
        state.apps[0].volume
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_users_value_holds_until_the_daemon_reports_it() {
        let t0 = Instant::now();
        let mut raw = demo::state();
        let mut overlay = Overlay::default();
        overlay.set(volume(0.5), t0);
        assert!(approx(shown(&overlay.patch(&raw, t0)), 0.5));
        // Within the tolerance the daemon's rounded value is taken over.
        raw.apps[0].volume = 0.504;
        overlay.settle(&raw);
        assert!(approx(shown(&overlay.patch(&raw, t0)), 0.504));
        raw.apps[0].volume = 0.9;
        assert!(approx(shown(&overlay.patch(&raw, t0)), 0.9));
    }

    #[test]
    fn an_unconfirmed_value_times_out_after_two_seconds() {
        let t0 = Instant::now();
        let raw = demo::state();
        let mut overlay = Overlay::default();
        overlay.set(volume(0.5), t0);
        let just_before = t0 + Duration::from_millis(1999);
        assert!(approx(shown(&overlay.patch(&raw, just_before)), 0.5));
        assert!(overlay.has_expired(t0 + TIMEOUT));
        assert!(approx(shown(&overlay.patch(&raw, t0 + TIMEOUT)), 1.0));
        assert!(!overlay.has_expired(t0 + TIMEOUT));
    }

    #[test]
    fn a_new_value_replaces_the_old_one_and_restarts_the_clock() {
        let t0 = Instant::now();
        let raw = demo::state();
        let mut overlay = Overlay::default();
        overlay.set(volume(0.5), t0);
        overlay.set(volume(0.6), t0 + Duration::from_secs(1));
        overlay.set(Pending::Preamp(-1.0), t0 + Duration::from_secs(1));
        let view = overlay.patch(&raw, t0 + Duration::from_millis(2500));
        assert!(approx(shown(&view), 0.6) && approx(view.preamp_db, -1.0));
        overlay.clear_chain();
        let view = overlay.patch(&raw, t0 + Duration::from_millis(2500));
        assert!(approx(shown(&view), 0.6) && approx(view.preamp_db, raw.preamp_db));
    }

    #[test]
    fn values_for_vanished_targets_are_dropped() {
        let t0 = Instant::now();
        let mut raw = demo::state();
        let mut overlay = Overlay::default();
        overlay.set(volume(0.5), t0);
        let app = raw.apps.remove(0);
        overlay.settle(&raw);
        raw.apps.insert(0, app);
        assert!(approx(shown(&overlay.patch(&raw, t0)), 1.0));
    }
}
