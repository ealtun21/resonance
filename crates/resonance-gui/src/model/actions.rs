//! User actions on the chain, the devices, the volumes and the services.

use super::labels::{self, AdvancedFeature, DevicePresence, MODIFIER};
use super::pending::Pending;
use super::prefs::UiMode;
use super::profiles::{IrRef, Phase};
use super::service::{ServiceAction, ServiceManager, ServiceRequest, Watch};
use super::undo::{Dial, Edit, Snapshot};
use super::worker::{Op, Request};
use super::{Changes, Model, OutputSetup, Source};
use resonance_ipc::tray::TrayConfig;
use resonance_ipc::{
    AuditionMode, BandAudition, BandDynamics, BandScope, BandState, BandType, ChannelMask, Command,
    DaemonState, EffectsState, FxEffectId,
};
use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::path::PathBuf;

pub(crate) const GAIN_DB: RangeInclusive<f64> = -40.0..=40.0;
pub(crate) const Q: RangeInclusive<f64> = 0.1..=100.0;
pub(crate) const FREQ_HZ: RangeInclusive<f64> = 20.0..=20_000.0;
pub(crate) const PREAMP_DB: RangeInclusive<f64> = -20.0..=20.0;
/// Linear; above 1 is a boost.
pub(crate) const APP_VOLUME: RangeInclusive<f64> = 0.0..=4.0;
pub(crate) const THRESHOLD_DB: RangeInclusive<f64> = -80.0..=0.0;
pub(crate) const RANGE_DB: RangeInclusive<f64> = -24.0..=24.0;
pub(crate) const ATTACK_MS: RangeInclusive<f64> = 0.1..=500.0;
pub(crate) const RELEASE_MS: RangeInclusive<f64> = 1.0..=5000.0;

const NEW_BAND_FREQ: f64 = 1000.0;
const NEW_BAND_Q: f64 = 1.4;
const DEFAULT_SLOPE: u8 = 12;
const IMPULSE_RESPONSE: Edit = Edit::Whole(Cow::Borrowed("impulse response"));
/// The undo step of turning every effect off.
pub(super) const EFFECTS_RESET: &str = "effects reset";

/// What a reset of the effects says: it is easy to miss that crossfeed went off too.
pub(super) fn effects_reset_note() -> String {
    format!("All effects are off and at zero, crossfeed too: {MODIFIER}+Z brings them back")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    On,
    Off,
}

impl Switch {
    pub(crate) const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

impl From<bool> for Switch {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Frequency,
    Gain,
}

/// Dragging `band` in the graph keeps `held` fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AxisLock {
    pub(crate) band: usize,
    pub(crate) held: Axis,
}

/// One known output device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceRow {
    pub(crate) node: String,
    pub(crate) label: String,
    pub(crate) presence: DevicePresence,
    /// Profile loaded when the device becomes active.
    pub(crate) profile: Option<String>,
}

/// The undo step of turning an effect on or off.
pub(super) fn effect_switch(effect: FxEffectId) -> Edit {
    Edit::Whole(format!("{} effect", effect.label()).into())
}

/// `None` for NaN and infinities, which must never reach the filters.
fn within(value: f64, range: &RangeInclusive<f64>) -> Option<f64> {
    value
        .is_finite()
        .then(|| value.max(*range.start()).min(*range.end()))
}

/// The daemon ignores bands at or above half the sample rate.
fn clamp_freq(freq: f64, sample_rate: f64) -> Option<f64> {
    let top = sample_rate * 0.499;
    let freq = within(freq, &FREQ_HZ)?;
    Some(if top > *FREQ_HZ.start() {
        freq.min(top)
    } else {
        freq
    })
}

impl Model {
    // ── Whole chain ──────────────────────────────────────────────────────────

    pub(crate) fn set_power(&mut self, power: Switch) {
        let enabled = power.is_on();
        if self.state().is_none_or(|s| s.enabled != enabled) {
            self.edit_with(
                Edit::Whole("power".into()),
                Command::SetPower { enabled },
                [Pending::Power(enabled)],
            );
        }
    }

    /// Set the preamp by hand. From here on it is the user's own: Simple mode's clip guard
    /// may lower it, and gives back no more than that.
    pub(crate) fn set_preamp(&mut self, db: f64) {
        if let Some(db) = within(db, &PREAMP_DB) {
            self.room_from = None;
            self.edit_with(
                Edit::Dial(Dial::Preamp),
                Command::SetPreamp { db },
                [Pending::Preamp(db)],
            );
        }
    }

    pub(crate) fn set_dither(&mut self, bits: Option<u32>) {
        if self.state().is_none_or(|s| s.dither_bits != bits) {
            self.edit_with(
                Edit::Whole("dither".into()),
                Command::SetDither { bits },
                [Pending::Dither(bits)],
            );
        }
    }

    // ── Selection and axis lock ──────────────────────────────────────────────

    /// The selected band, `None` when there are no bands.
    pub(crate) fn selected_band(&self) -> Option<(usize, &BandState)> {
        let band = self.state()?.bands.get(self.selected)?;
        Some((self.selected, band))
    }

    pub(crate) fn select_band(&mut self, index: usize) {
        if index != self.selected && self.band(index).is_some() {
            self.selected = index;
            self.changes |= Changes::STATE;
        }
    }

    pub(crate) const fn axis_lock(&self) -> Option<AxisLock> {
        self.lock
    }

    /// Lock an axis of a band, or unlock it if it is locked that way already.
    pub(crate) fn toggle_axis_lock(&mut self, band: usize, held: Axis) {
        if self.band(band).is_none() {
            return;
        }
        let lock = AxisLock { band, held };
        self.lock = (self.lock != Some(lock)).then_some(lock);
        self.selected = band;
        self.changes |= Changes::STATE;
    }

    // ── Bands ────────────────────────────────────────────────────────────────

    fn band(&self, index: usize) -> Option<&BandState> {
        self.state()?.bands.get(index)
    }

    /// Send a band edit unless it changes nothing.
    fn edit_band(
        &mut self,
        index: usize,
        edit: Edit,
        cmd: Command,
        change: impl FnOnce(&mut BandState),
    ) {
        let Some(state) = self.state() else {
            return self.edit(edit, cmd);
        };
        let mut bands = state.bands.clone();
        if let Some(band) = bands.get_mut(index) {
            change(band);
        }
        if bands != state.bands {
            self.edit_with(edit, cmd, [Pending::Bands(bands)]);
        }
    }

    /// The `Add band` button: a flat peaking band at 1 kHz.
    pub(crate) fn add_default_band(&mut self) {
        self.add_band(BandType::Peaking, NEW_BAND_FREQ, 0.0, NEW_BAND_Q);
    }

    /// Add a band and select it.
    pub(crate) fn add_band(&mut self, band_type: BandType, freq: f64, gain_db: f64, q: f64) {
        let rate = self.state().map_or(0.0, |s| s.sample_rate);
        let (Some(freq), Some(gain_db), Some(q)) = (
            clamp_freq(freq, rate),
            within(gain_db, &GAIN_DB),
            within(q, &Q),
        ) else {
            return;
        };
        if !self.check_editable() {
            return;
        }
        let mut bands = self.state().map_or_default(|s| s.bands.clone());
        let index = bands.len();
        bands.push(BandState {
            band_type,
            freq,
            gain_db,
            q,
            enabled: true,
            channels: ChannelMask::ALL,
            slope_db_oct: DEFAULT_SLOPE,
            scope: BandScope::default(),
            dynamics: None,
        });
        self.edit_with(
            Edit::Whole(format!("added band {}", index + 1).into()),
            Command::AddBand {
                band_type,
                freq,
                gain_db,
                q,
            },
            [Pending::Bands(bands)],
        );
        self.selected = index;
    }

    /// Remove a band. The selection and the axis lock stay on their bands.
    pub(crate) fn remove_band(&mut self, index: usize) {
        if !self.check_editable() || self.band(index).is_none() {
            return;
        }
        let mut bands = self.state().map_or_default(|s| s.bands.clone());
        bands.remove(index);
        self.lock = self.lock.filter(|l| l.band != index).map(|l| AxisLock {
            band: l.band - usize::from(l.band > index),
            ..l
        });
        self.selected -= usize::from(self.selected > index);
        let edit = Edit::Whole(format!("removed band {}", index + 1).into());
        self.edit_with(edit, Command::RemoveBand { index }, [Pending::Bands(bands)]);
    }

    pub(crate) fn set_band_enabled(&mut self, index: usize, switch: Switch) {
        let enabled = switch.is_on();
        self.edit_band(
            index,
            Edit::band(index, "switch"),
            Command::SetBandEnabled { index, enabled },
            |b| {
                b.enabled = enabled;
            },
        );
    }

    pub(crate) fn set_band_type(&mut self, index: usize, band_type: BandType) {
        self.edit_band(
            index,
            Edit::band(index, "type"),
            Command::SetBandType { index, band_type },
            |b| {
                b.band_type = band_type;
                if !band_type.uses_dynamics() {
                    b.dynamics = None;
                }
            },
        );
    }

    pub(crate) fn set_band_freq(&mut self, index: usize, freq: f64) {
        let rate = self.state().map_or(0.0, |s| s.sample_rate);
        if let Some(freq) = clamp_freq(freq, rate) {
            self.set_band_params(index, Dial::BandFreq(index), |b| b.freq = freq);
        }
    }

    pub(crate) fn set_band_gain(&mut self, index: usize, gain_db: f64) {
        if let Some(gain_db) = within(gain_db, &GAIN_DB) {
            self.set_band_params(index, Dial::BandGain(index), |b| b.gain_db = gain_db);
        }
    }

    pub(crate) fn set_band_q(&mut self, index: usize, q: f64) {
        if let Some(q) = within(q, &Q) {
            self.set_band_params(index, Dial::BandQ(index), |b| b.q = q);
        }
    }

    /// Move a band's node in the graph; a locked axis keeps its value.
    pub(crate) fn drag_band(&mut self, index: usize, freq: f64, gain_db: f64) {
        let rate = self.state().map_or(0.0, |s| s.sample_rate);
        let (Some(freq), Some(gain_db)) = (clamp_freq(freq, rate), within(gain_db, &GAIN_DB))
        else {
            return;
        };
        let held = self.lock.filter(|l| l.band == index).map(|l| l.held);
        self.set_band_params(index, Dial::BandNode(index), |b| match held {
            Some(Axis::Frequency) => b.gain_db = gain_db,
            Some(Axis::Gain) => b.freq = freq,
            None => {
                b.freq = freq;
                b.gain_db = gain_db;
            }
        });
    }

    fn set_band_params(&mut self, index: usize, dial: Dial, change: impl FnOnce(&mut BandState)) {
        let Some(mut band) = self.band(index).cloned() else {
            return;
        };
        change(&mut band);
        let BandState {
            freq, gain_db, q, ..
        } = band;
        let cmd = Command::SetBand {
            index,
            freq,
            gain_db,
            q,
        };
        self.edit_band(index, Edit::Dial(dial), cmd, |b| *b = band);
    }

    /// 12, 24 or 48 dB per octave; other values are ignored.
    pub(crate) fn set_band_slope(&mut self, index: usize, slope_db_oct: u8) {
        if matches!(slope_db_oct, 12 | 24 | 48) {
            let cmd = Command::SetBandSlope {
                index,
                slope_db_oct,
            };
            self.edit_band(index, Edit::band(index, "slope"), cmd, |b| {
                b.slope_db_oct = slope_db_oct;
            });
        }
    }

    pub(crate) fn set_band_scope(&mut self, index: usize, scope: BandScope) {
        self.edit_band(
            index,
            Edit::band(index, "scope"),
            Command::SetBandScope { index, scope },
            |b| {
                b.scope = scope;
            },
        );
    }

    pub(crate) fn set_band_channels(&mut self, index: usize, channels: ChannelMask) {
        let global = self.state().is_some_and(|s| channels.is_global(s.channels));
        let channels = if global { ChannelMask::ALL } else { channels };
        self.edit_band(
            index,
            Edit::band(index, "channels"),
            Command::SetBandChannels { index, channels },
            |b| {
                b.channels = channels;
            },
        );
    }

    pub(crate) fn toggle_band_channel(&mut self, index: usize, channel: usize) {
        let Some(state) = self.state() else {
            return;
        };
        let Some(band) = state.bands.get(index) else {
            return;
        };
        let on = |c: usize| band.channels.contains(c) != (c == channel);
        let mask = ChannelMask::from_indices((0..state.channels).filter(|&c| on(c)));
        self.set_band_channels(index, mask);
    }

    /// Set or clear a band's dynamic EQ. Only peaking bands have one.
    pub(crate) fn set_band_dynamics(&mut self, index: usize, dynamics: Option<BandDynamics>) {
        let old = self.band(index);
        let supported = old.is_some_and(|b| b.band_type.uses_dynamics());
        let old = old.and_then(|b| b.dynamics);
        if dynamics.is_some() && !supported {
            return;
        }
        let clean = dynamics.map(|d| {
            Some(BandDynamics {
                threshold_db: within(d.threshold_db, &THRESHOLD_DB)?,
                range_db: within(d.range_db, &RANGE_DB)?,
                attack_ms: within(d.attack_ms, &ATTACK_MS)?,
                release_ms: within(d.release_ms, &RELEASE_MS)?,
            })
        });
        let dynamics = match clean {
            Some(None) => return,
            Some(Some(d)) => Some(d),
            None => None,
        };
        let numbers = |d: BandDynamics| [d.threshold_db, d.range_db, d.attack_ms, d.release_ms];
        let turned = old.zip(dynamics).and_then(|(old, new)| {
            let mut pairs = numbers(old).into_iter().zip(numbers(new));
            pairs.position(|(old, new): (f64, f64)| old.to_bits() != new.to_bits())
        });
        let edit = match turned {
            Some(number) => Edit::Dial(Dial::BandDynamics {
                band: index,
                number,
            }),
            None => Edit::band(index, "dynamics"),
        };
        let cmd = Command::SetBandDynamics { index, dynamics };
        self.edit_band(index, edit, cmd, |b| b.dynamics = dynamics);
    }

    pub(crate) fn audition(&self) -> Option<BandAudition> {
        self.state()?.audition
    }

    /// Hear one band alone, or stop if it is already playing that way.
    pub(crate) fn toggle_audition(&mut self, index: usize, mode: AuditionMode) {
        let same = Some(BandAudition { band: index, mode });
        self.send(Command::SetBandAudition {
            index: (self.audition() != same).then_some(index),
            mode,
        });
    }

    // ── Effects ──────────────────────────────────────────────────────────────

    /// Moving the slider of a disabled effect also turns it on.
    pub(crate) fn set_effect_intensity(&mut self, effect: FxEffectId, value: f64) {
        let Some(value) = within(value, &(effect.min()..=1.0)) else {
            return;
        };
        let Some(effects) = self.changed_effects(effect, |(_, _)| (value, true)) else {
            return;
        };
        let edit = Edit::Dial(Dial::Effect(effect));
        if self.state().is_some_and(|s| !s.effects.get(effect).1) {
            self.edit(
                edit.clone(),
                Command::SetEffectEnabled {
                    effect,
                    enabled: true,
                },
            );
        }
        let cmd = Command::SetEffectIntensity { effect, value };
        self.edit_with(edit, cmd, [Pending::Effects(effects)]);
    }

    pub(crate) fn set_effect_enabled(&mut self, effect: FxEffectId, switch: Switch) {
        let enabled = switch.is_on();
        let Some(effects) = self.changed_effects(effect, |(value, _)| (value, enabled)) else {
            return;
        };
        let cmd = Command::SetEffectEnabled { effect, enabled };
        self.edit_with(effect_switch(effect), cmd, [Pending::Effects(effects)]);
    }

    fn changed_effects(
        &mut self,
        effect: FxEffectId,
        change: impl FnOnce((f64, bool)) -> (f64, bool),
    ) -> Option<EffectsState> {
        if !self.check_editable() {
            return None;
        }
        let before = &self.state()?.effects;
        let mut after = before.clone();
        let (value, enabled) = change(before.get(effect));
        after.set(effect, value, enabled);
        (after != *before).then_some(after)
    }

    /// Turn every effect off and to zero, as one undo step.
    pub(crate) fn reset_effects(&mut self) {
        if let Some(current) = self.chain_snapshot() {
            let reset = Snapshot {
                effects: EffectsState::default(),
                ..current
            };
            if self.restore(EFFECTS_RESET.into(), reset) {
                self.say(effects_reset_note());
            }
        }
    }

    pub(crate) fn clear_convolution(&mut self) {
        self.edit_with(
            IMPULSE_RESPONSE,
            Command::ClearConvolutionIr,
            [Pending::Convolution(None)],
        );
    }

    pub(crate) fn set_convolution_enabled(&mut self, switch: Switch) {
        let enabled = switch.is_on();
        let ir = self.state().and_then(|s| s.convolution.as_ref());
        let ir = ir.map(|c| IrRef {
            path: c.path.clone(),
            enabled,
        });
        self.edit_with(
            IMPULSE_RESPONSE,
            Command::SetConvolutionEnabled { enabled },
            ir.map(|ir| Pending::Convolution(Some(ir))),
        );
    }

    pub(crate) fn load_convolution(&mut self, path: PathBuf) {
        if let Some(path) = self.utf8_path(path)
            && self.check_editable()
        {
            let ir = IrRef {
                path: path.clone(),
                enabled: true,
            };
            self.edit_with(
                IMPULSE_RESPONSE,
                Command::SetConvolutionIr { path },
                [Pending::Convolution(Some(ir))],
            );
            self.say("Loading impulse response…");
        }
    }

    pub(crate) fn set_phase(&mut self, phase: Phase) {
        let linear = phase == Phase::Linear;
        if self.state().is_none_or(|s| s.phase_mode_linear != linear) {
            self.edit_with(
                Edit::Whole("phase mode".into()),
                Command::SetPhaseMode { linear },
                [Pending::Phase(phase)],
            );
        }
    }

    // ── Outputs, channels, devices ───────────────────────────────────────────

    pub(crate) fn set_output(&mut self, node_name: String) {
        self.send(Command::SetOutputTarget { node_name });
    }

    pub(crate) fn follow_default_output(&mut self) {
        self.send(Command::FollowSystemOutput);
    }

    pub(crate) fn swap_channels(&mut self, a: usize, b: usize) {
        self.send(Command::SwapChannels { a, b });
    }

    pub(crate) fn clear_routing(&mut self) {
        self.send(Command::ClearRouting);
    }

    /// Every device seen so far, connected or not.
    pub(crate) fn devices(&self) -> Vec<DeviceRow> {
        let Some(state) = self.state() else {
            return Vec::new();
        };
        let row = |node: &String| DeviceRow {
            node: node.clone(),
            label: state.sink_label(node),
            presence: presence(state, node),
            profile: self
                .mappings
                .iter()
                .find(|(n, _)| n == node)
                .map(|(_, profile)| profile.clone()),
        };
        state
            .sink_descriptions
            .iter()
            .map(|(node, _)| row(node))
            .collect()
    }

    /// Load `profile` whenever this device becomes active (at once if it is).
    pub(crate) fn map_device(&mut self, node_name: String, profile: String) {
        let Some(before) = self.chain_snapshot() else {
            return;
        };
        // The status line already reports a refusal.
        let _shown = self.run_op(Op::MapDevice {
            node: node_name,
            profile,
            before,
        });
    }

    pub(crate) fn unmap_device(&mut self, node_name: String) {
        self.send(Command::UnmapOutputFor { node_name });
        self.request(Request::RefreshMeta);
    }

    /// Drop a remembered device and its mapping until it is seen again.
    pub(crate) fn forget_device(&mut self, node_name: String) {
        self.send(Command::ForgetSink { node_name });
        self.request(Request::RefreshMeta);
    }

    // ── Volumes ──────────────────────────────────────────────────────────────

    pub(crate) fn set_app_volume(&mut self, key: &str, volume: f64) {
        if let Some(volume) = within(volume, &APP_VOLUME) {
            let key = key.to_owned();
            self.send_with(
                Command::SetAppVolume {
                    key: key.clone(),
                    volume,
                },
                [Pending::AppVolume { key, volume }],
            );
        }
    }

    pub(crate) fn set_app_mute(&mut self, key: &str, mute: Switch) {
        let (key, muted) = (key.to_owned(), mute.is_on());
        self.send_with(
            Command::SetAppMute {
                key: key.clone(),
                muted,
            },
            [Pending::AppMute { key, muted }],
        );
    }

    pub(crate) fn set_sink_volume(&mut self, name: &str, volume: f64) {
        if let Some(volume) = within(volume, &(0.0..=1.0)) {
            let name = name.to_owned();
            self.send_with(
                Command::SetSinkVolume {
                    name: name.clone(),
                    volume,
                },
                [Pending::SinkVolume { name, volume }],
            );
        }
    }

    pub(crate) fn set_sink_mute(&mut self, name: &str, mute: Switch) {
        let (name, muted) = (name.to_owned(), mute.is_on());
        self.send_with(
            Command::SetSinkMute {
                name: name.clone(),
                muted,
            },
            [Pending::SinkMute { name, muted }],
        );
    }

    // ── Services and tray ────────────────────────────────────────────────────

    /// Start one daemon or tray action; ignored while another runs.
    pub(crate) fn run_service(&mut self, action: ServiceAction) {
        if self.source == Source::Demo || self.service_busy.is_some() {
            return;
        }
        self.service_busy = Some(action);
        self.service_failure = None;
        self.changes |= Changes::SERVICE;
        self.request_service(ServiceRequest::Run(action));
    }

    /// Keep the daemon's and the tray's status fresh while something shows it.
    pub(crate) fn watch_services(&mut self, watch: Watch) {
        if self.source == Source::Daemon {
            self.request_service(ServiceRequest::Watch(watch));
        }
    }

    /// The app is starting the daemon itself: no service action until it says how it went.
    pub(crate) fn expect_launch_start(&mut self) {
        self.service_busy = Some(ServiceAction::Start);
        self.changes |= Changes::SERVICE;
    }

    /// Stop the daemon, also where no service manager runs it.
    pub(crate) fn stop_daemon(&mut self) {
        match self.service.map(|s| s.daemon) {
            Some(ServiceManager::Missing) => self.send(Command::Shutdown),
            Some(ServiceManager::Available(_)) | None => self.run_service(ServiceAction::Stop),
        }
    }

    pub(crate) fn update_tray(&mut self, change: impl FnOnce(&mut TrayConfig)) {
        let before = self.tray.clone();
        change(&mut self.tray);
        if self.tray != before {
            self.changes |= Changes::SERVICE;
            if self.source == Source::Daemon {
                self.tray_saves += 1;
                self.request_service(ServiceRequest::SaveTray(self.tray.clone()));
            }
        }
    }

    /// Pick up tray settings changed elsewhere. Call when the settings page opens. The file
    /// is behind while a save waits.
    pub(crate) fn reload_tray(&mut self) {
        if self.source == Source::Daemon && self.tray_saves == 0 {
            self.tray = TrayConfig::load();
            self.changes |= Changes::SERVICE;
        }
    }

    /// Where the set-up of the current output stands; `None` when it needs none (Windows: a
    /// playback device added after the install plays without the equalizer until it is set up).
    pub(crate) fn output_setup(&self) -> Option<OutputSetup> {
        self.unattached.as_ref().map(|_| self.output_setup)
    }

    /// Have the equalizer attached to the current output. Windows asks the user first.
    pub(crate) fn set_up_output(&mut self) {
        if self.output_setup != OutputSetup::Needed {
            return;
        }
        if let Some(endpoint) = self.unattached.clone() {
            self.output_setup = OutputSetup::Asked;
            self.changes |= Changes::STATUS;
            self.request_service(ServiceRequest::SetUpOutput(endpoint));
        }
    }

    fn request_service(&mut self, request: ServiceRequest) {
        if self.service_requests.send(request).is_err() {
            self.service_busy = None;
            self.output_setup = OutputSetup::Needed;
            self.say_error("The service thread has stopped: restart Resonance");
        }
    }

    // ── Advanced features ────────────────────────────────────────────────────

    /// Whether the control for this feature is on screen.
    pub(crate) fn shows(&self, feature: AdvancedFeature) -> bool {
        let prefs = &self.prefs;
        let wanted = match feature {
            AdvancedFeature::Dither => prefs.show_dither,
            AdvancedFeature::Convolution => prefs.show_ir,
            AdvancedFeature::Slope => prefs.show_slope,
            AdvancedFeature::Scope => prefs.show_scope,
            AdvancedFeature::Dynamics => prefs.show_dynamics,
            AdvancedFeature::Channels => self
                .state()
                .is_some_and(|s| s.channels > 2 || (prefs.per_channel_eq && s.channels == 2)),
        };
        wanted && prefs.ui_mode == UiMode::Advanced
    }

    /// Like [`Self::advanced_hint`], for what one band does.
    pub(crate) fn band_hint(&self, index: usize) -> Option<String> {
        let band = self.band(index)?;
        let channels = self.state()?.channels;
        let hidden: Vec<_> = [
            (
                AdvancedFeature::Slope,
                band.band_type.uses_slope() && band.slope_db_oct != DEFAULT_SLOPE,
            ),
            (AdvancedFeature::Scope, band.scope != BandScope::Stereo),
            (AdvancedFeature::Dynamics, band.dynamics.is_some()),
            (
                AdvancedFeature::Channels,
                !band.channels.is_global(channels),
            ),
        ]
        .into_iter()
        .filter(|(feature, active)| *active && !self.shows(*feature))
        .map(|(feature, _)| feature)
        .collect();
        labels::advanced_hint_label(&hidden)
    }

    /// Status bar text for features that are active but hidden.
    pub(crate) fn advanced_hint(&self) -> Option<String> {
        let state = self.state()?;
        let any = |test: fn(&BandState) -> bool| state.bands.iter().any(test);
        let hidden: Vec<_> = [
            (AdvancedFeature::Dither, state.dither_bits.is_some()),
            (
                AdvancedFeature::Convolution,
                state.convolution.as_ref().is_some_and(|c| c.enabled),
            ),
            (
                AdvancedFeature::Slope,
                any(|b| b.band_type.uses_slope() && b.slope_db_oct != DEFAULT_SLOPE),
            ),
            (
                AdvancedFeature::Scope,
                any(|b| b.scope != BandScope::Stereo),
            ),
            (AdvancedFeature::Dynamics, any(|b| b.dynamics.is_some())),
            (
                AdvancedFeature::Channels,
                state
                    .bands
                    .iter()
                    .any(|b| !b.channels.is_global(state.channels)),
            ),
        ]
        .into_iter()
        .filter(|(feature, active)| *active && !self.shows(*feature))
        .map(|(feature, _)| feature)
        .collect();
        labels::advanced_hint_label(&hidden)
    }

    pub(super) fn utf8_path(&mut self, path: PathBuf) -> Option<String> {
        let text = path.into_os_string().into_string().ok();
        if text.is_none() {
            self.say_error("This path has characters the sound engine cannot read");
        }
        text
    }
}

fn presence(state: &DaemonState, node: &str) -> DevicePresence {
    if state.active_output.as_deref() == Some(node) {
        DevicePresence::Active
    } else if state.available_sinks.iter().any(|s| s == node) {
        DevicePresence::Present
    } else {
        DevicePresence::Absent
    }
}
