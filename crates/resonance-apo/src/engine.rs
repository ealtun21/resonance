//! The engine behind the C ABI: its shared state, the worker thread that follows
//! the daemon, and the spectrum it publishes. Everything here is safe code; the
//! raw-pointer entry points live in [`crate::ffi`].

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use resonance_dsp::chain::ProcessorChain;
use rustfft::{FftPlanner, num_complex::Complex};

use crate::log;
use crate::state::{self, ChainSnapshot, SharedFile, TELEMETRY_BINS};

const RING: usize = 4096;
const FFT_SIZE: usize = 4096;
const FREQ_MIN: f64 = 25.0;
const FREQ_MAX: f64 = 20000.0;

/// Valid only between `lock` and `unlock`.
pub(crate) struct Locked {
    pub(crate) chain: ProcessorChain,
    /// Pre-allocated f64 work buffer so the RT path never allocates.
    pub(crate) scratch: Vec<f64>,
    /// Second buffer for the routing matrix output (square remap); same size.
    pub(crate) routed: Vec<f64>,
}

pub(crate) struct Shared {
    pub(crate) state: Mutex<Option<Locked>>,
    pub(crate) channels: AtomicUsize,
    pub(crate) sample_rate_bits: AtomicU64,
    pub(crate) stop: AtomicBool,

    // Telemetry (only touched when `telemetry_on`).
    pub(crate) telemetry_on: AtomicBool,
    pub(crate) in_peak: AtomicU32,
    pub(crate) out_peak: AtomicU32,
    pub(crate) in_rms: AtomicU32,
    pub(crate) out_rms: AtomicU32,
    /// Lock-free "latest samples" ring (mono mix) the RT thread fills and the
    /// worker reads for the FFT. `AtomicU32` holds f32 bits.
    ring: [AtomicU32; RING],
    pub(crate) ring_pos: AtomicUsize,
    /// `APOProcess` call counter, for throttled diagnostic logging.
    pub(crate) proc_calls: AtomicU64,
}

/// Opaque handle returned to the C++ shell.
pub(crate) struct ApoEngine {
    pub(crate) shared: Arc<Shared>,
}

impl Shared {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(None),
            channels: AtomicUsize::new(0),
            sample_rate_bits: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            telemetry_on: AtomicBool::new(false),
            in_peak: AtomicU32::new(0),
            out_peak: AtomicU32::new(0),
            in_rms: AtomicU32::new(0),
            out_rms: AtomicU32::new(0),
            ring: core::array::from_fn(|_| AtomicU32::new(0)),
            ring_pos: AtomicUsize::new(0),
            proc_calls: AtomicU64::new(0),
        }
    }

    /// The ring slot for the free-running sample position `pos`.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "`pos % RING` is always below RING, the ring's fixed length"
    )]
    pub(crate) const fn ring_slot(&self, pos: usize) -> &AtomicU32 {
        &self.ring[pos % RING]
    }
}

pub(crate) fn build_chain(
    snap: Option<&ChainSnapshot>,
    channels: usize,
    sample_rate: f64,
) -> ProcessorChain {
    match snap {
        Some(s) => s.build_chain(channels, sample_rate),
        None => ProcessorChain::builder()
            .channels(channels)
            .sample_rate(sample_rate)
            .build(),
    }
}

/// Log what a freshly built chain carries (IR probe + linear-phase taps).
/// Off the RT path only: worker thread / format lock.
pub(crate) fn log_attached(chain: &ProcessorChain, sample_rate: f64) {
    if let Some(info) = chain.convolution.info() {
        let mut probe = chain.convolution.clone();
        let mut buf = vec![0.0f64; 2048];
        if let Some(first) = buf.first_mut() {
            *first = 1.0;
        }
        probe.process(&mut buf, 1);
        let sum: f64 = buf.iter().sum();
        let peak = buf.iter().fold(0.0f64, |a, &b| a.max(b.abs()));
        log::line(&format!(
            "IR attached: taps {}, engine_rate {}, probe dc {sum:.4} peak {peak:.4}",
            info.taps, chain.sample_rate
        ));
    }
    if let Some(info) = chain.eq_fir.info() {
        log::line(&format!(
            "linear-phase kernel attached: {} taps at {sample_rate} Hz",
            info.taps
        ));
    }
}

/// Load the IR blob the snapshot references, or `None` (blob missing/corrupt →
/// run without convolution rather than erroring inside audiodg).
///
/// Retries briefly: on Windows a freshly renamed file can be transiently
/// unreadable (sharing violation while an on-access scanner holds it), which
/// would otherwise turn a valid IR into unity passthrough at format lock.
/// Callers are init/worker paths, never the RT callback.
pub(crate) fn load_ir_blob(
    snap: &ChainSnapshot,
) -> Option<std::sync::Arc<resonance_dsp::convolution::IrData>> {
    if snap.convolution_generation == 0 {
        return None;
    }
    let mut read = state::read_ir_blob(&state::default_ir_path());
    for _ in 0..5 {
        if read.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        read = state::read_ir_blob(&state::default_ir_path());
    }
    if let Some((generation, ir)) = read {
        log::line(&format!(
            "IR blob loaded: gen {generation}, {} ch, {} frames @ {} Hz",
            ir.channels.len(),
            ir.frames(),
            ir.sample_rate
        ));
        Some(std::sync::Arc::new(ir))
    } else {
        log::line("IR blob referenced by snapshot but unreadable - convolution off");
        None
    }
}

/// How long the daemon heartbeat may sit unchanged before the worker forces
/// a bypass. The daemon beats every ~30 ms; 2 s of silence means it is gone
/// (quit, killed, or crashed) — taskkill /f skips every shutdown hook, so
/// this staleness check is the only crash-safe teardown signal.
const STALE_AFTER: Duration = Duration::from_secs(2);

/// Tracks the daemon heartbeat and decides staleness. Pure logic (fed a
/// timestamp) so the bypass rule is unit-testable without a worker thread.
pub(crate) struct HeartbeatWatch {
    last_seen: Option<u64>,
    changed_at: Option<std::time::Instant>,
}

impl HeartbeatWatch {
    pub(crate) const fn new() -> Self {
        Self {
            last_seen: None,
            changed_at: None,
        }
    }

    /// Feed the latest heartbeat reading (`None` = state file unreadable).
    /// Returns true once the value has not advanced for `STALE_AFTER`.
    pub(crate) fn observe(&mut self, hb: Option<u64>, now: std::time::Instant) -> bool {
        if self.changed_at.is_none() || hb != self.last_seen {
            self.last_seen = hb;
            self.changed_at = Some(now);
            return false;
        }
        self.changed_at
            .is_some_and(|t| now.duration_since(t) >= STALE_AFTER)
    }
}

/// Worker thread: rebuild the chain on daemon changes, and (only when a client
/// is watching) compute the spectrum off the RT thread and publish telemetry.
#[expect(
    clippy::needless_pass_by_value,
    reason = "the spawned worker thread owns its handle for its whole lifetime"
)]
pub(crate) fn worker_loop(weak: Weak<Shared>) {
    const STARVE_TICKS: u32 = 16; // ~400 ms at the 25 ms worker tick
    let path = state::default_state_path();
    let mut file: Option<SharedFile> = None;
    let mut last_gen: u64 = u64::MAX;
    // Convolution IR cache: reloaded from the sidecar blob when the snapshot's
    // generation stamp changes. Kernel prep runs on THIS thread, never the RT.
    let mut last_ir_gen: u32 = 0;
    let mut cached_ir: Option<std::sync::Arc<resonance_dsp::convolution::IrData>> = None;

    // FFT setup (cheap to keep around; only used while watching).
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|i| {
            0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / FFT_SIZE as f64).cos()) as f32
        })
        .collect();
    let edges: Vec<f64> = (0..=TELEMETRY_BINS)
        .map(|i| {
            let t = i as f64 / TELEMETRY_BINS as f64;
            FREQ_MIN * (FREQ_MAX / FREQ_MIN).powf(t)
        })
        .collect();
    let mut envelope = [0.0f32; TELEMETRY_BINS];
    let mut scratch = vec![Complex::new(0.0f32, 0.0); FFT_SIZE];
    let mut logged_open_err = false;
    // Spectrum-freeze guards (mirror the Linux `spectrum::run` task):
    //   `prev_want`    — clear the envelope once when the watch gate closes.
    //   `last_ring_pos`/`starved_ticks` — detect the APO process callback no
    //                    longer feeding the ring (endpoint change, audiodg
    //                    recycle) so we decay instead of re-FFTing a stale window.
    let mut prev_want = false;
    let mut last_ring_pos: usize = 0;
    let mut starved_ticks: u32 = 0;
    let mut watch = HeartbeatWatch::new();
    let mut was_stale = false;

    loop {
        std::thread::sleep(Duration::from_millis(25));
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        if file.is_none() {
            match SharedFile::open(&path) {
                Ok(f) => {
                    crate::log::line(&format!("state file opened: {}", path.display()));
                    file = Some(f);
                }
                Err(e) => {
                    // Log once: an ACCESS_DENIED here (audiodg as LocalService vs a
                    // user-created state file without inherited write ACL) means the
                    // APO runs but never reads the chain — no EQ, no spectrum.
                    if !logged_open_err {
                        logged_open_err = true;
                        crate::log::line(&format!(
                            "state file open FAILED: {} ({e})",
                            path.display()
                        ));
                    }
                }
            }
        }
        let Some(f) = file.as_mut() else {
            continue;
        };

        // Read the daemon's chain + "is a client watching" gate FRESH each poll.
        // A long-lived mapped view (`f`) does not observe the daemon's writes
        // across sessions on Windows; a fresh read of the file does. `f` is kept
        // only for telemetry *writes* below (the APO's own region).
        let fresh = crate::state::read_chain_fresh(&path);
        let want = fresh.as_ref().is_some_and(|(_, _, gate)| *gate);
        shared.telemetry_on.store(want, Ordering::Release);

        // Rebuild the chain when the daemon publishes new params.
        if let Some((cur, snap, _)) = fresh {
            if cur != last_gen {
                let channels = shared.channels.load(Ordering::Acquire);
                if channels != 0 {
                    let sr = f64::from_bits(shared.sample_rate_bits.load(Ordering::Acquire));
                    // An IR change (new blob generation) always takes the
                    // rebuild path: the kernel prep (resample + FFT) must run
                    // here on the worker, then swap in whole. Only latch the
                    // generation once the blob actually READ — a transient
                    // read failure (scanner holding the fresh file) must retry
                    // on the next tick, not disable convolution until the next
                    // IR change.
                    let ir_changed = snap.convolution_generation != last_ir_gen;
                    if ir_changed {
                        cached_ir = load_ir_blob(&snap);
                        if cached_ir.is_some() || snap.convolution_generation == 0 {
                            last_ir_gen = snap.convolution_generation;
                        }
                    }
                    // Update in place to preserve filter/effect state (click-free
                    // live edits). Only a structural change (band added/removed,
                    // IR presence/content change) needs a rebuild, done outside
                    // the lock.
                    let mut need_rebuild = ir_changed;
                    if !need_rebuild {
                        if let Ok(mut g) = shared.state.lock() {
                            if let Some(l) = g.as_mut() {
                                need_rebuild = !snap.apply_to(&mut l.chain, sr);
                            }
                        }
                    }
                    if need_rebuild {
                        let (c, notes) = snap.build_full_chain(channels, sr, cached_ir.as_ref());
                        for n in &notes {
                            log::line(n);
                        }
                        log_attached(&c, sr);
                        if let Ok(mut g) = shared.state.lock() {
                            if let Some(l) = g.as_mut() {
                                l.chain = c;
                            }
                        }
                    }
                    last_gen = cur;
                }
            }
        }

        // Daemon liveness: when the heartbeat stops advancing, force a
        // bypass so EQ never outlives its control plane. The daemon's
        // next publish (a generation change) rebuilds the chain and
        // restores normal processing.
        let hb = crate::state::read_heartbeat_fresh(&path);
        // Silence for STALE_AFTER on this instance's own clock, OR a wall-clock stamp that is
        // already old — the latter catches a stream that starts after the daemon died (every
        // new instance would otherwise get a fresh grace window and EQ short sounds).
        let stamp_old = hb.is_some_and(|h| {
            state::heartbeat_stamp_is_old(
                h,
                state::unix_ms(),
                u64::try_from(STALE_AFTER.as_millis()).unwrap_or(u64::MAX),
            )
        });
        let stale = watch.observe(hb, std::time::Instant::now()) || stamp_old;
        if stale {
            if let Ok(mut g) = shared.state.try_lock() {
                if let Some(l) = g.as_mut() {
                    if l.chain.enabled {
                        l.chain.enabled = false;
                        crate::log::line("daemon heartbeat stale - forcing bypass");
                    }
                }
            }
        } else if was_stale {
            // Heartbeat resumed: force a snapshot re-read so `enabled` is
            // restored per the daemon's last publish. Never blindly
            // re-enable — after a graceful shutdown the snapshot itself
            // says enabled=0, and recovery requires an advancing
            // heartbeat, so a dead daemon can't revive EQ. `u64::MAX` is
            // unreachable as a real generation (they start near 0 and
            // increment by 2), so this unconditionally forces the rebuild
            // path above on the next tick.
            last_gen = u64::MAX;
        }
        was_stale = stale;

        // Telemetry only while watched.
        if !want {
            // Gate just closed: clear the smoothed envelope so a client that
            // reconnects starts from silence rather than the last frame.
            if prev_want {
                envelope.fill(0.0);
            }
            prev_want = false;
            continue;
        }
        prev_want = true;

        // Decay toward silence when the ring has stalled (the APO process
        // callback stopped feeding it) instead of re-FFTing a frozen window.
        // Debounced past any realistic callback gap.
        let ring_pos = shared.ring_pos.load(Ordering::Acquire);
        if ring_pos == last_ring_pos {
            starved_ticks = starved_ticks.saturating_add(1);
        } else {
            starved_ticks = 0;
            last_ring_pos = ring_pos;
        }
        let bins = if starved_ticks >= STARVE_TICKS {
            for e in &mut envelope {
                *e *= 0.7;
                if *e < 1e-4 {
                    *e = 0.0;
                }
            }
            envelope
        } else {
            compute_spectrum(&shared, &fft, &window, &edges, &mut envelope, &mut scratch)
        };
        f.write_telemetry(
            f32::from_bits(shared.in_peak.load(Ordering::Relaxed)),
            f32::from_bits(shared.out_peak.load(Ordering::Relaxed)),
            f32::from_bits(shared.in_rms.load(Ordering::Relaxed)),
            f32::from_bits(shared.out_rms.load(Ordering::Relaxed)),
            f64::from_bits(shared.sample_rate_bits.load(Ordering::Relaxed)) as f32,
            &bins,
        );
    }
}

/// Read the latest `FFT_SIZE` samples from the ring and produce normalised,
/// log-spaced band energies (matches the daemon's spectrum display).
fn compute_spectrum(
    shared: &Shared,
    fft: &std::sync::Arc<dyn rustfft::Fft<f32>>,
    window: &[f32],
    edges: &[f64],
    envelope: &mut [f32; TELEMETRY_BINS],
    buf: &mut [Complex<f32>],
) -> [f32; TELEMETRY_BINS] {
    let end = shared.ring_pos.load(Ordering::Acquire);
    let start = end.wrapping_sub(FFT_SIZE);
    for (i, (slot, w)) in buf.iter_mut().zip(window).enumerate() {
        let s = f32::from_bits(
            shared
                .ring_slot(start.wrapping_add(i))
                .load(Ordering::Relaxed),
        );
        *slot = Complex::new(s * w, 0.0);
    }
    fft.process(buf);

    // Assume 48 kHz-ish; the exact rate only shifts bin mapping slightly and the
    // display is log-scaled. Use the locked sample rate when available.
    let sr = f64::from_bits(shared.sample_rate_bits.load(Ordering::Relaxed)).max(8000.0);
    let bin_hz = sr / FFT_SIZE as f64;
    let mut out = [0.0f32; TELEMETRY_BINS];
    let bands = edges.iter().zip(edges.iter().skip(1));
    for ((slot, e), (lo_hz, hi_hz)) in out.iter_mut().zip(envelope).zip(bands) {
        let lo = ((lo_hz / bin_hz).floor() as usize).min(FFT_SIZE / 2);
        let hi = (((hi_hz / bin_hz).ceil() as usize).max(lo + 1)).min(FFT_SIZE / 2);
        let mut mag = 0.0f32;
        for v in buf.get(lo..hi).unwrap_or_default() {
            mag += v.norm();
        }
        let count = (hi - lo).max(1);
        mag /= count as f32;
        // Normalise (FFT_SIZE scale) and compress to ~0..1.
        let v = (mag / (FFT_SIZE as f32 * 0.25)).sqrt().min(1.0);
        *e = if v > *e { v } else { *e * 0.7 + v * 0.3 };
        *slot = *e;
    }
    out
}

#[inline]
pub(crate) fn peak_rms_f32(buf: &[f32]) -> (f32, f32) {
    let mut peak = 0.0f32;
    let mut sumsq = 0.0f64;
    for &x in buf {
        let a = x.abs();
        if a > peak {
            peak = a;
        }
        sumsq += f64::from(x) * f64::from(x);
    }
    let rms = if buf.is_empty() {
        0.0
    } else {
        (sumsq / buf.len() as f64).sqrt() as f32
    };
    (peak, rms)
}
