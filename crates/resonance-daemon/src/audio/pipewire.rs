//! `PipeWire` backend — mirrors `FxSound` `AudioPassthruPipeWire` architecture:
//!   1. null-audio-sink "Resonance EQ" — routable device; apps play into it.
//!   2. `pw_filter` "Resonance EQ Processor" — N-in/N-out (channel count from
//!      `target_channels()`, default stereo; override `RESONANCE_CHANNELS`),
//!      driven by the same clock as the sink (no ring-buffer choppy artefacts).
//!   3. Registry listener creates links: sink-monitor → filter-in,
//!      filter-out → real device, paired by channel label (positional fallback).
//!   4. `WirePlumber` metadata sets "Resonance EQ" as system default sink.

#![expect(
    unsafe_code,
    reason = "pw_filter has no safe wrapper, so the filter and its RT callback are raw FFI"
)]

use super::{SAMPLE_RATE, app_streams, apply_command, target_channels};
use crate::meters::{AtomicMeters, Sample, peak_rms, peak_rms_f32};
use crate::state::{AppControl, AudioCommand, SinkCtl, lock};
use anyhow::Result;
use pipewire as pw;
use pipewire::properties::properties;
use pipewire_sys as pw_sys;
use pw::spa;
use pw::spa::param::ParamType;
use pw::spa::pod::{
    Object, Pod, Property, PropertyFlags, Value, ValueArray, deserialize::PodDeserializer,
    serialize::PodSerializer,
};
use pw::spa::utils::SpaTypes;
use resonance_dsp::chain::ProcessorChain;
use resonance_ipc::{AppStream, SinkVolume};
use spa_sys::{
    SPA_DIRECTION_INPUT, SPA_DIRECTION_OUTPUT, SPA_PARAM_ROUTE_device, SPA_PARAM_ROUTE_direction,
    SPA_PARAM_ROUTE_index, SPA_PARAM_ROUTE_props, SPA_PARAM_ROUTE_save, SPA_PROP_channelVolumes,
    SPA_PROP_mute, spa_hook, spa_io_position,
};
use std::{
    collections::HashMap,
    os::raw::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tracing::info;

// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct PortMeta {
    id: u32,
    node_id: u32,
    is_output: bool,
    is_monitor: bool,
    channel: String,
}

struct NodeMeta {
    media_class: String,
    name: String,
    description: String,
}

/// Live read-back of an app node's `(volume, muted)` from a `Props` event;
/// either field is `None` when that event didn't carry it (events can be partial).
type AppVolRead = (Option<f64>, Option<bool>);

/// A per-application playback stream (`media.class = Stream/Output/Audio`) the
/// daemon can volume/mute. Holds a bound `Node` proxy (to set `Props`) and a
/// param listener that reads the node's live `channelVolumes`/`mute` back, so
/// `volume`/`muted` reflect the real values — including external changes made in
/// pavucontrol/wpctl — rather than an optimistic local guess.
struct AppNode {
    node_id: u32,
    key: String,
    display_name: String,
    pid: Option<u32>,
    volume: f64,
    muted: bool,
    /// When we last wrote this node's volume/mute (see [`echo_pending`]).
    set_at: Option<Instant>,
    node: pw::node::Node,
    /// Kept alive so the node keeps emitting `Props` param events (read-back).
    _param_listener: pw::node::NodeListener,
}

/// A real output device (`media.class = Audio/Sink`, excluding our own
/// "resonance" virtual sink) the daemon can volume/mute.
///
/// Unlike app streams, a hardware sink's user-facing volume/mute lives on its
/// **`Device` `Route` param** (what pavucontrol / `wpctl` drive), *not* the
/// node's converter `Props` — so this maps a sink node to its owning device +
/// the route's `device` index, and we read/write through the bound `Device`
/// (see [`GraphState::devices`] and [`RouteRead`]).
struct SinkNode {
    name: String,
    description: String,
    /// Registry id of the owning `Device` global (`device.id` on the node) —
    /// the key into [`GraphState::route_reads`].
    device_id: u32,
    /// The node's card profile device: which of the device's routes is this
    /// sink's (a card can carry several sinks, e.g. HDMI1-3 + Headphones on
    /// SOF/UCM laptops). `None` → take any output route of the device.
    profile_device: Option<i32>,
    /// Active output route's `index` + `device` fields, latched from read-back
    /// (`-1` until known); both required to write the `Route` param back.
    route_index: i32,
    route_device: i32,
    /// Channel count of the route's `channelVolumes` (from read-back; 2 default).
    channels: usize,
    volume: f64,
    muted: bool,
    /// When we last wrote this sink's volume/mute (see [`echo_pending`]).
    set_at: Option<Instant>,
}

/// A bound `Device` proxy plus its `Route` param listener (kept alive so the
/// device keeps emitting route read-backs).
struct BoundDevice {
    device: pw::device::Device,
    _param_listener: pw::device::DeviceListener,
}

/// Live read-back of one output `Route` from a `Device`'s `Route` param: the
/// route `index` + `device` (both needed to address the route on write), its
/// channel count and `(volume, mute)`. Either value field is `None` when that
/// event didn't carry it.
struct RouteRead {
    index: i32,
    device: i32,
    channels: usize,
    volume: Option<f64>,
    muted: Option<bool>,
}

struct GraphState {
    raw_core: usize, // *mut pw_sys::pw_core stored as usize for Send
    sink_node_id: u32,
    filter_node_id: u32,
    nodes: HashMap<u32, NodeMeta>,
    ports: HashMap<u32, PortMeta>,
    /// Per-application playback streams, keyed by their registry global id.
    app_nodes: HashMap<u32, AppNode>,
    /// Read-back inbox: per-app `Props` param listeners write the node's live
    /// `(volume, mute)` here (either field absent if unchanged); the 50 ms timer
    /// applies it to `app_nodes` + republishes. A separate `Arc` (not `gs`) so
    /// the param callbacks never re-lock the graph mutex from the main loop.
    app_volumes: Arc<Mutex<HashMap<u32, AppVolRead>>>,
    /// Backend → IPC: the live per-application stream list (control-plane).
    apps_tx: tokio::sync::mpsc::UnboundedSender<Vec<AppStream>>,
    /// IPC → backend: per-application volume/mute requests, drained in the timer.
    app_ctl_rx: std::sync::mpsc::Receiver<AppControl>,
    /// Real output sinks, keyed by the sink *node*'s registry global id.
    sink_nodes: HashMap<u32, SinkNode>,
    /// Bound `Device` proxies (volume/mute lives on the device `Route`), keyed
    /// by the device global id. Holds each device's `Route` listener alive.
    devices: HashMap<u32, BoundDevice>,
    /// Read-back inbox: device `Route` listeners write each device's active
    /// output route here, keyed by the device global id (= a sink node's
    /// `device.id`). The timer folds it into `sink_nodes`. A separate `Arc` (not
    /// `gs`) so the callbacks never re-lock the graph mutex from the main loop.
    route_reads: Arc<Mutex<HashMap<(u32, i32), RouteRead>>>,
    /// Backend → IPC: the live output-sink volume list (control-plane).
    sinks_vol_tx: tokio::sync::mpsc::UnboundedSender<Vec<SinkVolume>>,
    /// IPC → backend: per-sink volume/mute requests, drained in the timer.
    sink_ctl_rx: std::sync::mpsc::Receiver<SinkCtl>,
    out_links: Vec<pw::link::Link>,
    monitor_links: Vec<pw::link::Link>,
    metadata_obj: Option<pw::metadata::Metadata>,
    /// Listener that captures the pre-existing default sink from metadata.
    metadata_listener: Option<pw::metadata::MetadataListener>,
    /// `PipeWire`'s default sink name *before* Resonance took over — the fallback
    /// downstream target. Written once by the metadata listener, read in `reroute`.
    original_default: Arc<Mutex<Option<String>>>,
    /// The latest *real* default sink the user/WirePlumber selected (≠ our own
    /// "resonance"). Updated live by the metadata listener; when not pinned, this
    /// is the device Resonance follows, so picking an output in the system
    /// switcher (or a BT/headset hot-plug) retargets us. See `find_target_sink`.
    live_default: Arc<Mutex<Option<String>>>,
    /// Set by the metadata listener when the real system default changed, so the
    /// loop timer re-evaluates the target (reroute) and re-claims default for
    /// "resonance" (keeping apps feeding the EQ). Self-claims are filtered out.
    default_dirty: Arc<AtomicBool>,
    default_set: bool,
    /// Reports the node.name of the real sink Resonance currently feeds, on change.
    output_tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// Last output name reported (dedupe).
    last_output: Option<String>,
    /// Preferred output node name; set via IPC command `SetOutputTarget`.
    preferred_output: Option<String>,
    /// Receives preferred-output updates from the IPC thread.
    route_rx: std::sync::mpsc::Receiver<String>,
    /// Sends the current set of available sink names to the daemon state.
    sinks_tx: tokio::sync::mpsc::UnboundedSender<Vec<(String, String)>>,
    /// Channel count the live filter is built for (= the `FilterData` port count).
    /// Set at filter setup; compared against the output device's channel count
    /// each timer tick to drive live channel-count following.
    active_channels: usize,
    /// When the output device's channel count changes, the timer records the new
    /// count here and quits the loop; the reconnect path rebuilds the filter +
    /// chain at this width, then clears it.
    pending_channels: Option<usize>,
    /// Debounce for device-channel detection: the count last seen + how many
    /// consecutive 50 ms ticks it has held. A rebuild only triggers once the
    /// count is stable, so transient counts during device enumeration (ports
    /// appearing one-by-one) don't cause spurious rebuilds.
    device_seen_count: usize,
    device_seen_ticks: u8,
    /// Round-robin phase for polling device `Route` params (see `poll_routes`):
    /// a bare `subscribe_params` only reliably delivers a device route's initial
    /// value, so we re-`enum_params` periodically to catch external changes.
    route_poll_phase: u8,
    /// Bound proxy of our own "resonance" sink + its `Props` listener. Its
    /// volume never reaches the audio (`monitor.channel-volumes = false`), so it
    /// serves as the master control the desktop's volume keys/OSD drive: it is
    /// kept in sync with the real output device (see [`sync_master_volume`]).
    virt_node: Option<(pw::node::Node, pw::node::NodeListener)>,
    /// Read-back inbox for `virt_node`'s `(volume, mute)` (same model as `app_volumes`).
    virt_read: Arc<Mutex<AppVolRead>>,
    /// Last `(volume, muted)` known on the virtual sink; `None` until first synced.
    virt_state: Option<(f64, bool)>,
}

// SAFETY: only touched from the pw main-loop thread.
unsafe impl Send for GraphState {}

struct FilterData {
    /// One DSP buffer pointer per channel (length = processing channel count).
    in_ports: Vec<*mut c_void>,
    out_ports: Vec<*mut c_void>,
    chain: ProcessorChain,
    cmd_rx: rtrb::Consumer<AudioCommand>,
    spectrum_tx: rtrb::Producer<f32>,
    /// Reusable interleaved f64 scratch buffer — avoids allocating every RT callback.
    scratch: Vec<f64>,
    /// Second interleaved scratch for the routing matrix output (square remap).
    routed: Vec<f64>,
    /// Live meters published to the IPC thread.
    meters: Arc<AtomicMeters>,
    /// Last sample rate logged (so the *actual* negotiated graph rate is logged
    /// once when it settles/changes, not the requested constant).
    logged_rate: f64,
}

/// Pre-allocated scratch capacity: a generous upper bound on the `PipeWire` quantum
/// (frames × channels). Growth in the RT callback past this is rare and handled.
const MAX_QUANTUM: usize = 8192;
/// Hard ceiling on channels the RT callback gathers onto the stack (matches
/// `resonance_dsp::channel::MAX_CHANNELS`); `target_channels()` already clamps to it.
const MAX_CH: usize = 64;

// SAFETY: only touched from pw_filter process callback (RT thread).
unsafe impl Send for FilterData {}

// ─────────────────────────────────────────────────────────────────────────────

pub(super) fn spawn(ctx: super::BackendCtx) -> Result<JoinHandle<()>> {
    let super::BackendCtx {
        cmd_rx,
        spectrum_tx,
        initial_chain,
        output_tx,
        route_rx,
        sinks_tx,
        meters,
        apps_tx,
        app_ctl_rx,
        sinks_vol_tx,
        sink_ctl_rx,
    } = ctx;
    // Channel count is fixed for the daemon's lifetime (env override or stereo).
    // The chain may arrive built at a different width; force it to match the ports.
    let channels = target_channels();
    let mut initial_chain = initial_chain;
    initial_chain.set_channels(channels);

    // FilterData and GraphState persist across reconnects — the audio chain (EQ
    // state) and the daemon-facing channels must survive a PipeWire restart,
    // since they're paired with producers/receivers the daemon already holds.
    let mut fd = Box::new(FilterData {
        in_ports: vec![std::ptr::null_mut(); channels],
        out_ports: vec![std::ptr::null_mut(); channels],
        chain: initial_chain,
        cmd_rx,
        spectrum_tx,
        scratch: vec![0.0; MAX_QUANTUM * channels],
        routed: vec![0.0; MAX_QUANTUM * channels],
        meters,
        logged_rate: 0.0,
    });
    let gs = Arc::new(Mutex::new(GraphState {
        raw_core: 0,
        sink_node_id: u32::MAX,
        filter_node_id: u32::MAX,
        nodes: HashMap::new(),
        ports: HashMap::new(),
        app_nodes: HashMap::new(),
        app_volumes: Arc::new(Mutex::new(HashMap::new())),
        apps_tx,
        app_ctl_rx,
        sink_nodes: HashMap::new(),
        devices: HashMap::new(),
        route_reads: Arc::new(Mutex::new(HashMap::new())),
        sinks_vol_tx,
        sink_ctl_rx,
        out_links: Vec::new(),
        monitor_links: Vec::new(),
        metadata_obj: None,
        metadata_listener: None,
        original_default: Arc::new(Mutex::new(None)),
        live_default: Arc::new(Mutex::new(None)),
        default_dirty: Arc::new(AtomicBool::new(false)),
        default_set: false,
        output_tx,
        last_output: None,
        preferred_output: None,
        route_rx,
        sinks_tx,
        active_channels: channels,
        pending_channels: None,
        device_seen_count: 0,
        device_seen_ticks: 0,
        route_poll_phase: 0,
        virt_node: None,
        virt_read: Arc::new(Mutex::new((None, None))),
        virt_state: None,
    }));

    Ok(thread::Builder::new()
        .name("resonance-pw".into())
        .spawn(move || {
            pw::init();
            let mut backoff = Duration::from_millis(200);
            loop {
                // Live channel-count following: if the output device's channel
                // count changed, the timer recorded it and quit the loop — rebuild
                // the FilterData (ports, scratch) + chain at the new width here,
                // before the next connection attempt re-creates the filter from
                // `fd.in_ports.len()`. `set_channels` clamps per-band channel masks.
                if let Some(n) = lock(&gs).pending_channels.take() {
                    if n != fd.in_ports.len() && (1..=MAX_CH).contains(&n) {
                        fd.in_ports = vec![std::ptr::null_mut(); n];
                        fd.out_ports = vec![std::ptr::null_mut(); n];
                        fd.scratch = vec![0.0; MAX_QUANTUM * n];
                        fd.routed = vec![0.0; MAX_QUANTUM * n];
                        fd.chain.set_channels(n);
                        fd.logged_rate = 0.0;
                        tracing::info!("output device is now {n}ch — rebuilt the DSP chain");
                    }
                }
                // Reset the per-attempt graph view (the persistent channels +
                // user preferences + the captured original default are kept).
                {
                    let mut g = lock(&gs);
                    g.sink_node_id = u32::MAX;
                    g.filter_node_id = u32::MAX;
                    g.nodes.clear();
                    g.ports.clear();
                    // Drop stale Node proxies (tied to the old core); re-enumerated
                    // on reconnect. Publish empty so clients don't show ghosts.
                    g.app_nodes.clear();
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the receiver only goes away when the daemon exits"
                    )]
                    let _ = g.apps_tx.send(Vec::new());
                    g.sink_nodes.clear();
                    g.devices.clear();
                    lock(&g.route_reads).clear();
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the receiver only goes away when the daemon exits"
                    )]
                    let _ = g.sinks_vol_tx.send(Vec::new());
                    g.out_links.clear();
                    g.monitor_links.clear();
                    g.metadata_obj = None;
                    g.metadata_listener = None;
                    g.default_set = false;
                    g.last_output = None;
                    g.virt_node = None;
                    g.virt_state = None;
                }
                fd.in_ports
                    .iter_mut()
                    .for_each(|p| *p = std::ptr::null_mut());
                fd.out_ports
                    .iter_mut()
                    .for_each(|p| *p = std::ptr::null_mut());
                let fd_ptr: *mut FilterData = &raw mut *fd;

                let started = Instant::now();
                match build_and_run(fd_ptr, &gs) {
                    Ok(()) => tracing::warn!("PipeWire connection lost; reconnecting…"),
                    Err(e) => tracing::warn!("PipeWire setup failed: {e:#}; retrying…"),
                }

                // A deliberate restart (the output's channel count changed) is
                // not a failure: rebuild immediately, no backoff.
                if lock(&gs).pending_channels.is_some() {
                    backoff = Duration::from_millis(200);
                    continue;
                }
                // A session that lived a while is a real reconnect, not a flap:
                // reset the backoff so the next outage retries promptly.
                if started.elapsed() > Duration::from_secs(10) {
                    backoff = Duration::from_millis(200);
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        })?)
}

/// Build the `PipeWire` graph for one connection attempt and run its main loop
/// until the connection drops (core error → quit). Returns `Ok` on a clean
/// disconnect so the caller can reconnect; `Err` if setup failed.
fn build_and_run(fd_ptr: *mut FilterData, gs: &Arc<Mutex<GraphState>>) -> Result<()> {
    let mainloop = pw::main_loop::MainLoopBox::new(None)?;
    let context = pw::context::ContextBox::new(mainloop.loop_(), None)?;
    let core = context.connect(None)?;

    let raw_core = core.as_raw_ptr();
    lock(gs).raw_core = raw_core as usize;

    let quit_ptr = mainloop.as_raw_ptr() as usize;
    let _core_listener = register_core_error_listener(&core, quit_ptr);

    // ── pw_filter (raw FFI) + its DSP ports ───────────────────────────────
    let filter = create_filter(raw_core, fd_ptr)?;

    // Channel count + layout for this connection — fixed at the FilterData's port
    // count (set in `spawn` from `target_channels()`). Reused for the sink's
    // `audio.position` and the ready log below.
    //
    // SAFETY: take one `&mut` to the FilterData for port setup. Nothing else
    // aliases it here — the RT process callback is not invoked until the filter is
    // connected (below) and the main loop runs. The borrow is dropped before then.
    let fd = unsafe { &mut *fd_ptr };
    let channels = fd.in_ports.len();
    lock(gs).active_channels = channels;
    let names = pw_channel_names(channels);
    let position = names.join(",");

    add_filter_ports(filter, fd, &names);
    connect_filter(filter)?;

    // Keep the sink proxy alive for the whole connection: `_null_sink` lives
    // until `build_and_run` returns (after `mainloop.run` exits). Dropping it
    // would destroy the "Resonance EQ" sink (see `create_null_sink`).
    let _null_sink = create_null_sink(&core, &position)?;

    // ── Registry listener (high-level, 'static closure via Arc) ──────────
    let registry = core.get_registry()?;
    // SAFETY: `core` and `registry` outlive the listener (same scope, dropped after mainloop).
    // The transmute extends the RegistryBox lifetime to 'static for the closure — safe because
    // the listener is dropped before registry (Rust drops in reverse declaration order).
    let registry_static: &'static pw::registry::Registry = unsafe {
        std::mem::transmute::<&pw::registry::Registry, &'static pw::registry::Registry>(&*registry)
    };
    let _listener = register_graph_listener(registry_static, gs);

    // ── Poll filter node-id, then run main loop ───────────────────────────
    let quit_timer = mainloop.as_raw_ptr() as usize;
    let timer = spawn_graph_timer(&mainloop, gs, filter, quit_timer)?;

    info!(
        "PipeWire ready — 'Resonance EQ' is now the default output ({}ch [{}], requested {} Hz; \
         actual graph rate logged once negotiated)",
        channels, position, SAMPLE_RATE
    );

    // Blocks until the connection drops (core error → pw_main_loop_quit).
    mainloop.run();

    // Detach the RT callback from `fd` before this attempt's objects are dropped
    // and `fd` is reused by the next attempt.
    //
    // SAFETY: `filter` came from `pw_filter_new` on this thread and is destroyed
    // only here; the main loop has returned and `core` is still alive.
    unsafe {
        pw_sys::pw_filter_destroy(filter);
    }
    drop(timer);
    Ok(())
}

/// Wire a listener that quits the main loop on a fatal core error (server gone /
/// disconnect) so the reconnect loop can take over. `quit_ptr` is the
/// `pw_main_loop` raw pointer as `usize` (to keep the closure `Send`).
fn register_core_error_listener(core: &pw::core::Core, quit_ptr: usize) -> pw::core::Listener {
    core.add_listener_local()
        .error(move |id, _seq, res, message| {
            // id 0 == the core proxy itself; an error there means the connection
            // is broken.
            if id == 0 {
                tracing::warn!("PipeWire core error (res={res}): {message}");
                // SAFETY: `quit_ptr` is the main loop this listener runs on;
                // `build_and_run` drops the listener before the loop.
                unsafe {
                    pw_sys::pw_main_loop_quit(quit_ptr as *mut pw_sys::pw_main_loop);
                }
            }
        })
        .register()
}

/// Create the `pw_filter` node and attach the RT process callback, pointing it at
/// `fd_ptr`. The events struct and hook are intentionally leaked: they must
/// outlive the filter, which is destroyed (not dropped) at the end of the
/// connection attempt. Returns the raw filter pointer.
fn create_filter(
    raw_core: *mut pw_sys::pw_core,
    fd_ptr: *mut FilterData,
) -> Result<*mut pw_sys::pw_filter> {
    // SAFETY: `pw_filter_events` is a C struct of a version and nullable callbacks,
    // for which all-zero is a valid "no callbacks" value.
    let fev: &'static _ = Box::leak(Box::new(unsafe {
        let mut e: pw_sys::pw_filter_events = std::mem::zeroed();
        e.version = pw_sys::PW_VERSION_FILTER_EVENTS;
        e.process = Some(filter_process_cb);
        e
    }));

    // SAFETY: `raw_core` is the live core of this connection. `pw_filter_new` takes
    // ownership of `props`; the hook (a C list node, valid when zeroed) and `fev`
    // are leaked, and `fd_ptr` outlives the filter, so all three stay valid for as
    // long as the listener can fire.
    let filter = unsafe {
        let props = pw_props_raw(&[
            ("media.type", "Audio"),
            ("media.category", "Filter"),
            ("media.role", "DSP"),
            ("node.name", "resonance-processor"),
            ("node.description", "Resonance EQ Processor"),
            ("node.autoconnect", "false"),
            ("node.virtual", "true"),
        ]);
        let f = pw_sys::pw_filter_new(raw_core, c"resonance-dsp".as_ptr(), props);
        anyhow::ensure!(!f.is_null(), "pw_filter_new");
        let hook = Box::leak(Box::new(std::mem::zeroed::<spa_hook>()));
        pw_sys::pw_filter_add_listener(f, hook, fev, fd_ptr.cast::<c_void>());
        f
    };
    Ok(filter)
}

/// Add one mono-float input + output DSP port per channel to `filter`, storing
/// the port handles in `fd.in_ports`/`fd.out_ports`. Ports carry the channel's
/// SPA position label (FL/FR/…) so the link layer can pair them positionally.
fn add_filter_ports(filter: *mut pw_sys::pw_filter, fd: &mut FilterData, names: &[String]) {
    let ports = fd.in_ports.iter_mut().zip(fd.out_ports.iter_mut());
    for (chname, (in_port, out_port)) in names.iter().zip(ports) {
        let chname = chname.as_str();
        let inname = format!("input_{chname}");
        let outname = format!("output_{chname}");
        // SAFETY: `filter` is live and not yet connected; `pw_filter_add_port` takes
        // ownership of the properties and accepts no params (null, 0).
        *in_port = unsafe {
            pw_sys::pw_filter_add_port(
                filter,
                SPA_DIRECTION_INPUT,
                pw_sys::pw_filter_port_flags_PW_FILTER_PORT_FLAG_MAP_BUFFERS,
                std::mem::size_of::<u64>(),
                pw_props_raw(&[
                    ("format.dsp", "32 bit float mono audio"),
                    ("port.name", inname.as_str()),
                    ("audio.channel", chname),
                ]),
                std::ptr::null_mut(),
                0,
            )
        };
        // SAFETY: as for the input port above.
        *out_port = unsafe {
            pw_sys::pw_filter_add_port(
                filter,
                SPA_DIRECTION_OUTPUT,
                pw_sys::pw_filter_port_flags_PW_FILTER_PORT_FLAG_MAP_BUFFERS,
                std::mem::size_of::<u64>(),
                pw_props_raw(&[
                    ("format.dsp", "32 bit float mono audio"),
                    ("port.name", outname.as_str()),
                    ("audio.channel", chname),
                ]),
                std::ptr::null_mut(),
                0,
            )
        };
    }
}

/// Connect the filter into the graph as an RT-process node.
fn connect_filter(filter: *mut pw_sys::pw_filter) -> Result<()> {
    // SAFETY: `filter` is live (created by the caller) and null params with a count
    // of 0 are allowed.
    let res = unsafe {
        pw_sys::pw_filter_connect(
            filter,
            pw_sys::pw_filter_flags_PW_FILTER_FLAG_RT_PROCESS,
            std::ptr::null_mut(),
            0,
        )
    };
    anyhow::ensure!(res >= 0, "pw_filter_connect");
    Ok(())
}

/// Create the routable "Resonance EQ" null-audio-sink that apps play into.
/// `position` is the comma-joined SPA channel layout (e.g. `FL,FR`).
/// Create the "Resonance EQ" null-audio-sink that apps route into.
///
/// CRITICAL: the returned `Node` proxy OWNS the sink — a `create_object` object
/// lives only as long as its proxy. The caller MUST keep it alive for the whole
/// connection (bind it in `build_and_run`'s scope, which spans `mainloop.run`).
/// Dropping it destroys the sink (apps then route straight to the real device
/// with no EQ, and "Resonance EQ" disappears from the mixer).
#[must_use = "the sink proxy must be kept alive or the null-sink is destroyed"]
fn create_null_sink(core: &pw::core::Core, position: &str) -> Result<pw::node::Node> {
    let sink: pw::node::Node = core.create_object(
        "adapter",
        &properties! {
            "factory.name"           => "support.null-audio-sink",
            "node.name"              => "resonance",
            "node.description"       => "Resonance EQ",
            "media.class"            => "Audio/Sink",
            "audio.position"         => position,
            "monitor.channel-volumes" => "false",
            "monitor.passthrough"    => "true",
            "node.virtual"           => "true",
        },
    )?;
    Ok(sink)
}

/// Register the registry global / global-remove listener that drives node + port
/// discovery and rerouting. The `'static` registry reference must outlive the
/// returned listener (the caller drops the listener before the registry).
fn register_graph_listener(
    registry_static: &'static pw::registry::Registry,
    gs: &Arc<Mutex<GraphState>>,
) -> pw::registry::Listener {
    let gs_global = Arc::clone(gs);
    let gs_remove = Arc::clone(gs);
    registry_static
        .add_listener_local()
        .global(move |obj| {
            let mut g = lock(&gs_global);
            on_global(&mut g, registry_static, obj);
        })
        .global_remove(move |id| {
            let mut g = lock(&gs_remove);
            on_global_remove(&mut g, id);
        })
        .register()
}

/// Add the 50 ms loop timer that polls the filter node-id, applies pending
/// route/default changes, and follows the output device's channel count.
/// `quit_ptr` is the `pw_main_loop` raw pointer as `usize`. The returned
/// `TimerSource` borrows `mainloop` and must be dropped before it.
fn spawn_graph_timer<'l>(
    mainloop: &'l pw::main_loop::MainLoopBox,
    gs: &Arc<Mutex<GraphState>>,
    filter: *mut pw_sys::pw_filter,
    quit_ptr: usize,
) -> Result<pw::loop_::TimerSource<'l>> {
    let gs_timer = Arc::clone(gs);
    let filter_ptr = filter as usize;
    let timer = mainloop.loop_().add_timer(move |_| {
        // SAFETY: the timer is dropped or the loop has stopped running before the
        // filter is destroyed, so the pointer is live whenever this fires.
        let node_id =
            unsafe { pw_sys::pw_filter_get_node_id(filter_ptr as *mut pw_sys::pw_filter) };
        let mut g = lock(&gs_timer);
        on_graph_timer_tick(&mut g, node_id, quit_ptr);
    });
    timer
        .update_timer(
            Some(std::time::Duration::from_millis(50)),
            Some(std::time::Duration::from_millis(50)),
        )
        .into_result()?;
    Ok(timer)
}

/// One tick of the graph timer: latch the filter node-id, drain pending
/// preferred-output changes, react to a system-default change, and follow the
/// output device's channel count (quitting the loop on a stable change so the
/// reconnect path rebuilds at the new width). `quit_ptr` is the `pw_main_loop`
/// raw pointer as `usize`.
fn on_graph_timer_tick(g: &mut GraphState, node_id: u32, quit_ptr: usize) {
    if node_id != u32::MAX && g.filter_node_id == u32::MAX {
        g.filter_node_id = node_id;
        reroute(g);
    }
    // Apply any pending per-application volume/mute requests from the IPC thread.
    while let Ok(ctl) = g.app_ctl_rx.try_recv() {
        apply_app_ctl(g, &ctl);
    }
    // Fold in any read-back the per-app `Props` listeners recorded (real volumes,
    // external pavucontrol/wpctl changes) and republish if they moved.
    apply_app_volumes(g);
    // Same control + read-back cycle for the real output-sink volumes. Poll the
    // device routes every ~4th tick (~200 ms) so external pavucontrol/wpctl
    // changes are reflected; `apply_sink_volumes` then folds what arrived.
    while let Ok(ctl) = g.sink_ctl_rx.try_recv() {
        apply_sink_ctl(g, &ctl);
    }
    g.route_poll_phase = g.route_poll_phase.wrapping_add(1);
    if g.route_poll_phase % 4 == 0 {
        poll_routes(g);
    }
    apply_sink_volumes(g);
    sync_master_volume(g);
    // Apply any pending preferred-output changes from the IPC thread.
    let mut reroute_needed = false;
    while let Ok(name) = g.route_rx.try_recv() {
        // Empty = follow the OS default sink (clear the pin).
        g.preferred_output = if name.is_empty() { None } else { Some(name) };
        reroute_needed = true;
    }
    // The system default sink changed (user picked an output in the system
    // switcher, or a device hot-plugged). When unpinned, `find_target_sink`
    // now follows it; either way re-claim the default for "resonance" so apps
    // keep playing into the EQ instead of moving to the device the user picked.
    let default_changed = g.default_dirty.swap(false, Ordering::Relaxed);
    if default_changed {
        reroute_needed = true;
    }
    if reroute_needed {
        reroute(g);
    }
    if default_changed {
        g.default_set = false;
        try_set_default(g);
    }

    // Live channel-count following: when the output device's channel count
    // differs from the filter's, record it and quit the loop so the reconnect
    // path rebuilds the filter + chain at the new width.
    let dev = device_channels(g);
    let action = channel_follow_step(
        dev,
        g.device_seen_count,
        g.device_seen_ticks,
        g.active_channels,
        g.pending_channels.is_some(),
    );
    g.device_seen_count = action.seen_count;
    g.device_seen_ticks = action.seen_ticks;
    if action.rebuild {
        tracing::info!(
            "output device is {dev}ch (filter is {}ch) — rebuilding the filter",
            g.active_channels
        );
        g.pending_channels = Some(dev);
        // SAFETY: `quit_ptr` is the main loop this tick runs on, so it is alive.
        unsafe {
            pw_sys::pw_main_loop_quit(quit_ptr as *mut pw_sys::pw_main_loop);
        }
    }
}

/// Number of consecutive stable ticks the device channel count must hold (~200 ms
/// at the 50 ms timer) before a rebuild fires, so transient counts during device
/// enumeration (ports appearing one-by-one) don't cause a spurious rebuild.
const CHANNEL_FOLLOW_STABLE_TICKS: u8 = 4;

/// Outcome of one channel-follow debounce step: the updated debounce state and
/// whether a rebuild should be triggered this tick.
#[derive(Debug, PartialEq, Eq)]
struct ChannelFollowAction {
    seen_count: usize,
    seen_ticks: u8,
    rebuild: bool,
}

/// Pure debounce decision for live channel-count following.
///
/// Given the device's current input-port count (`dev`), the previously-seen
/// count + how many consecutive ticks it has held, the filter's active channel
/// count, and whether a rebuild is already pending, return the new debounce state
/// and whether to trigger a rebuild now.
///
/// A rebuild only fires once `dev` has held steady for [`CHANNEL_FOLLOW_STABLE_TICKS`]
/// ticks, differs from the active count, lies in the actionable `1..=MAX_CH` range
/// (an out-of-range count the rebuild path can't act on would otherwise livelock
/// the reconnect loop), and no rebuild is already pending (so it can't re-fire
/// every tick before the quit lands).
fn channel_follow_step(
    dev: usize,
    seen_count: usize,
    seen_ticks: u8,
    active_channels: usize,
    rebuild_pending: bool,
) -> ChannelFollowAction {
    let (seen_count, seen_ticks) = if dev == seen_count {
        (seen_count, seen_ticks.saturating_add(1))
    } else {
        (dev, 1)
    };
    let rebuild = (1..=MAX_CH).contains(&dev)
        && dev != active_channels
        && seen_ticks >= CHANNEL_FOLLOW_STABLE_TICKS
        && !rebuild_pending;
    ChannelFollowAction {
        seen_count,
        seen_ticks,
        rebuild,
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Registry event handlers
// ─────────────────────────────────────────────────────────────────────────────

fn on_global(
    g: &mut GraphState,
    registry: &pw::registry::Registry,
    obj: &pw::registry::GlobalObject<&spa::utils::dict::DictRef>,
) {
    use pw::types::ObjectType;

    match &obj.type_ {
        ObjectType::Node => {
            let Some(props) = obj.props else {
                return;
            };
            let mc = props.get("media.class").unwrap_or("").to_owned();
            let name = props.get("node.name").unwrap_or("").to_owned();
            let description = props.get("node.description").unwrap_or("").to_owned();
            g.nodes.insert(
                obj.id,
                NodeMeta {
                    media_class: mc.clone(),
                    name: name.clone(),
                    description: description.clone(),
                },
            );
            if mc == "Audio/Sink" && name == "resonance" {
                g.sink_node_id = obj.id;
                // Read back our sink's volume/mute: it is the master control the
                // desktop changes (see `sync_master_volume`).
                if let Ok(node) = registry.bind::<pw::node::Node, _>(obj) {
                    let inbox = Arc::clone(&g.virt_read);
                    let listener = node
                        .add_listener_local()
                        .param(move |_seq, _ty, _idx, _next, pod| {
                            if let Some(pod) = pod {
                                let (vol, muted) = parse_node_props(pod);
                                let mut e = lock(&inbox);
                                if vol.is_some() {
                                    e.0 = vol;
                                }
                                if muted.is_some() {
                                    e.1 = muted;
                                }
                            }
                        })
                        .register();
                    node.subscribe_params(&[ParamType::Props]);
                    g.virt_node = Some((node, listener));
                    g.virt_state = None;
                }
                reroute(g);
                try_set_default(g);
            } else if mc == "Audio/Sink" {
                // A real output device — record it for the per-output mixer.
                // Volume/mute is driven through the owning `Device`'s `Route`
                // param (bound when the Device global arrives); the node's
                // `device.id` keys into the device's route read-back, which
                // carries the route index + device needed to address it.
                let device_id = props
                    .get("device.id")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(u32::MAX);
                // `card.profile.device` isn't in the registry global's props, but
                // ACP's `object.path` (`alsa:acp:<card>:<profile-device>:playback`)
                // carries it. Other backends (bluez) have one route per device.
                let profile_device = props
                    .get("object.path")
                    .filter(|p| p.starts_with("alsa:acp:"))
                    .and_then(|p| p.rsplit(':').nth(1))
                    .and_then(|s| s.parse::<i32>().ok());
                g.sink_nodes.insert(
                    obj.id,
                    SinkNode {
                        name,
                        description,
                        device_id,
                        profile_device,
                        route_index: -1,
                        route_device: -1,
                        channels: 2,
                        volume: 1.0,
                        muted: false,
                        set_at: None,
                    },
                );
                publish_sinks(g);
                reroute(g);
            } else if mc == "Stream/Output/Audio" {
                // An application playback stream — bind a Node proxy so we can
                // set its volume/mute, and add it to the per-app list.
                let display_name = props
                    .get("application.name")
                    .or_else(|| props.get("node.description"))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name.as_str())
                    .to_owned();
                let pid = props
                    .get("application.process.id")
                    .and_then(|s| s.parse::<u32>().ok());
                let key =
                    app_streams::app_key(props.get("application.process.binary"), &name, obj.id);
                if let Ok(node) = registry.bind::<pw::node::Node, _>(obj) {
                    // Read-back: listen for the node's `Props` and record its live
                    // volume/mute into the side inbox (applied by the timer). The
                    // callback writes `app_volumes` only — never `gs` — so it can't
                    // re-lock the graph mutex from the main loop. Register before
                    // subscribing so the initial value isn't missed.
                    let id = obj.id;
                    let inbox = Arc::clone(&g.app_volumes);
                    let listener = node
                        .add_listener_local()
                        .param(move |_seq, _ty, _idx, _next, pod| {
                            if let Some(pod) = pod {
                                let (vol, muted) = parse_node_props(pod);
                                if vol.is_some() || muted.is_some() {
                                    let mut map = lock(&inbox);
                                    let entry = map.entry(id).or_insert((None, None));
                                    if vol.is_some() {
                                        entry.0 = vol;
                                    }
                                    if muted.is_some() {
                                        entry.1 = muted;
                                    }
                                }
                            }
                        })
                        .register();
                    node.subscribe_params(&[ParamType::Props]);
                    g.app_nodes.insert(
                        obj.id,
                        AppNode {
                            node_id: obj.id,
                            key,
                            display_name,
                            pid,
                            volume: 1.0,
                            muted: false,
                            set_at: None,
                            node,
                            _param_listener: listener,
                        },
                    );
                    publish_apps(g);
                }
            }
        }
        ObjectType::Port => {
            let Some(props) = obj.props else {
                return;
            };
            let node_id: u32 = props
                .get("node.id")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let is_output = props.get("port.direction") == Some("out");
            let channel = props.get("audio.channel").unwrap_or("").to_owned();
            let is_monitor = props.get("port.monitor") == Some("true");
            g.ports.insert(
                obj.id,
                PortMeta {
                    id: obj.id,
                    node_id,
                    is_output,
                    is_monitor,
                    channel,
                },
            );
            reroute(g);
        }
        ObjectType::Metadata => {
            let Some(props) = obj.props else {
                return;
            };
            if props.get("metadata.name") == Some("default") && g.metadata_obj.is_none() {
                if let Ok(meta) = registry.bind::<pw::metadata::Metadata, _>(obj) {
                    // Track the system default sink. `original_default` latches the
                    // first one (our fallback); `live_default` follows every change
                    // to a real sink so the system output switcher (and BT/headset
                    // hot-plugs) retarget Resonance. Our own re-claim of the default
                    // (name == "resonance") is filtered so it can't feed back.
                    let orig = Arc::clone(&g.original_default);
                    let live = Arc::clone(&g.live_default);
                    let dirty = Arc::clone(&g.default_dirty);
                    let listener = meta
                        .add_listener_local()
                        .property(move |_subject, key, _type, value| {
                            if key == Some("default.audio.sink") {
                                if let Some(name) = value.and_then(parse_metadata_name) {
                                    if name != "resonance" {
                                        let mut o = lock(&orig);
                                        if o.is_none() {
                                            *o = Some(name.clone());
                                        }
                                        *lock(&live) = Some(name);
                                        dirty.store(true, Ordering::Relaxed);
                                    }
                                }
                            }
                            0
                        })
                        .register();
                    g.metadata_listener = Some(listener);
                    g.metadata_obj = Some(meta);
                    try_set_default(g);
                }
            }
        }
        ObjectType::Device => {
            // Bind audio devices so we can read/write each sink's user-facing
            // volume/mute through its `Route` param (the path pavucontrol/wpctl
            // use). Non-audio devices are harmless to bind but skipped to avoid
            // noise. The `Route` listener writes read-backs into `route_reads`
            // (a side `Arc`, never `gs`) keyed by `(device_id, card_device)`.
            if g.devices.contains_key(&obj.id) {
                return;
            }
            let media_class = obj.props.and_then(|p| p.get("media.class")).unwrap_or("");
            if !media_class.contains("Audio") {
                return;
            }
            let Ok(device) = registry.bind::<pw::device::Device, _>(obj) else {
                return;
            };
            let dev_id = obj.id;
            let inbox = Arc::clone(&g.route_reads);
            let listener = device
                .add_listener_local()
                .param(move |_seq, _ty, _idx, _next, pod| {
                    if let Some(pod) = pod {
                        if let Some(r) = parse_route(pod) {
                            lock(&inbox).insert((dev_id, r.device), r);
                        }
                    }
                })
                .register();
            device.subscribe_params(&[ParamType::Route]);
            g.devices.insert(
                obj.id,
                BoundDevice {
                    device,
                    _param_listener: listener,
                },
            );
        }
        _ => {}
    }
}

fn on_global_remove(g: &mut GraphState, id: u32) {
    let was_real_sink = g
        .nodes
        .remove(&id)
        .is_some_and(|n| n.media_class == "Audio/Sink" && n.name != "resonance");
    g.ports.remove(&id);
    // An application closed its stream — drop it and refresh the per-app list.
    if g.app_nodes.remove(&id).is_some() {
        publish_apps(g);
    }
    // A real output device's sink node went away — drop it + refresh the list.
    if g.sink_nodes.remove(&id).is_some() {
        publish_sinks(g);
    }
    // A bound `Device` global went away — release its proxy + listener and its
    // route read-back (keyed by the device global id).
    if g.devices.remove(&id).is_some() {
        lock(&g.route_reads).retain(|(d, _), _| *d != id);
    }
    if was_real_sink {
        reroute(g);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Per-application volume / mute
// ─────────────────────────────────────────────────────────────────────────────

/// Push the current per-application stream list to the daemon, sorted by display
/// name then key for a stable UI order.
fn publish_apps(g: &GraphState) {
    let mut apps: Vec<AppStream> = g
        .app_nodes
        .values()
        .map(|a| AppStream {
            key: a.key.clone(),
            display_name: a.display_name.clone(),
            pid: a.pid,
            volume: a.volume,
            muted: a.muted,
            // A bound Stream/Output/Audio node means the app has a live stream.
            active: true,
        })
        .collect();
    apps.sort_by(|a, b| {
        a.display_name
            .cmp(&b.display_name)
            .then_with(|| a.key.cmp(&b.key))
    });
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the receiver only goes away when the daemon exits"
    )]
    let _ = g.apps_tx.send(apps);
}

/// How long after our own volume/mute write a read-back is treated as a stale
/// echo. `PipeWire` reports every intermediate value of a drag back to us, late
/// and out of step with the value we just set; applying them reverts the
/// optimistic value, and `sync_master_volume` then mirrors that stale value onto
/// the "resonance" sink — the system volume bar visibly jumps back and forth.
/// Longer than the 200 ms route poll so the first poll after the window lands.
const ECHO_GRACE: Duration = Duration::from_millis(300);

/// True while a read-back for a node we wrote at `set_at` may still be an echo.
fn echo_pending(set_at: Option<Instant>, now: Instant) -> bool {
    set_at.is_some_and(|t| now.saturating_duration_since(t) < ECHO_GRACE)
}

/// Apply one per-app volume/mute request by setting the target stream node's
/// `Props` param, then refresh the published list with our optimistic value.
fn apply_app_ctl(g: &mut GraphState, ctl: &AppControl) {
    let key = match ctl {
        AppControl::SetVolume { key, .. } | AppControl::SetMute { key, .. } => key.as_str(),
    };
    let Some(node_id) = g
        .app_nodes
        .values()
        .find(|a| a.key == key)
        .map(|a| a.node_id)
    else {
        return;
    };
    // Match the volume array to the stream's output-port (channel) count so
    // PipeWire applies it across all channels; default to stereo if not yet seen.
    let channels = g
        .ports
        .values()
        .filter(|p| p.node_id == node_id && p.is_output)
        .count()
        .clamp(1, MAX_CH);
    let channels = if channels == 0 { 2 } else { channels };
    let Some(app) = g.app_nodes.get_mut(&node_id) else {
        return;
    };
    match *ctl {
        AppControl::SetVolume { volume, .. } => {
            // `volume` is the perceptual fraction (matches the system mixer);
            // PipeWire `channelVolumes` is linear amplitude = perceptual³.
            let v = volume.clamp(0.0, 4.0);
            let linear = (v * v * v) as f32;
            if let Some(bytes) = pod_channel_volumes(channels, linear) {
                if let Some(pod) = Pod::from_bytes(&bytes) {
                    app.node.set_param(ParamType::Props, 0, pod);
                    app.volume = v;
                    app.set_at = Some(Instant::now());
                }
            }
        }
        AppControl::SetMute { muted, .. } => {
            if let Some(bytes) = pod_mute(muted) {
                if let Some(pod) = Pod::from_bytes(&bytes) {
                    app.node.set_param(ParamType::Props, 0, pod);
                    app.muted = muted;
                    app.set_at = Some(Instant::now());
                }
            }
        }
    }
    publish_apps(g);
}

/// Serialize a `Props` object Pod carrying the given properties to raw bytes.
fn pod_props(properties: Vec<Property>) -> Option<Vec<u8>> {
    let value = Value::Object(Object {
        type_: SpaTypes::ObjectParamProps.as_raw(),
        id: ParamType::Props.as_raw(),
        properties,
    });
    let cursor = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &value).ok()?;
    Some(cursor.0.into_inner())
}

/// A `Props` Pod setting `channelVolumes` (linear gain per channel).
fn pod_channel_volumes(channels: usize, volume: f32) -> Option<Vec<u8>> {
    pod_props(vec![Property {
        key: SPA_PROP_channelVolumes,
        flags: PropertyFlags::empty(),
        value: Value::ValueArray(ValueArray::Float(vec![volume; channels])),
    }])
}

/// A `Props` Pod setting the `mute` flag.
fn pod_mute(muted: bool) -> Option<Vec<u8>> {
    pod_props(vec![Property {
        key: SPA_PROP_mute,
        flags: PropertyFlags::empty(),
        value: Value::Bool(muted),
    }])
}

/// Parse a node `Props` Pod → the `(volume, muted)` it carries. Volume is the
/// max of `channelVolumes` (per-channel, normally uniform). Either field is
/// `None` when the event didn't include it (Props events can be partial).
fn parse_node_props(pod: &Pod) -> AppVolRead {
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_from::<Value>(pod.as_bytes())
    else {
        return (None, None);
    };
    let mut volume = None;
    let mut muted = None;
    for prop in obj.properties {
        if prop.key == SPA_PROP_channelVolumes {
            if let Value::ValueArray(ValueArray::Float(vs)) = prop.value {
                let max = vs.into_iter().fold(f32::NEG_INFINITY, f32::max);
                if max.is_finite() {
                    // `channelVolumes` is linear amplitude; pavucontrol/wpctl show
                    // the cube root (the perceptual "volume %"). Match them so our
                    // % == the system mixer's %.
                    volume = Some(f64::from(max.max(0.0)).cbrt());
                }
            }
        } else if prop.key == SPA_PROP_mute {
            if let Value::Bool(m) = prop.value {
                muted = Some(m);
            }
        }
    }
    (volume, muted)
}

/// Drain the read-back inbox (`app_volumes`) into `app_nodes` and republish if
/// anything changed — so the per-app list reflects the nodes' real volume/mute,
/// including changes made externally (pavucontrol / wpctl). Called each timer tick.
fn apply_app_volumes(g: &mut GraphState) {
    let updates: Vec<(u32, AppVolRead)> = {
        let mut map = lock(&g.app_volumes);
        if map.is_empty() {
            return;
        }
        map.drain().collect()
    };
    let now = Instant::now();
    let mut changed = false;
    for (id, (vol, muted)) in updates {
        if let Some(app) = g
            .app_nodes
            .get_mut(&id)
            .filter(|a| !echo_pending(a.set_at, now))
        {
            if let Some(v) = vol {
                let v = v.clamp(0.0, 4.0);
                if (app.volume - v).abs() > 0.0005 {
                    app.volume = v;
                    changed = true;
                }
            }
            if let Some(m) = muted {
                if app.muted != m {
                    app.muted = m;
                    changed = true;
                }
            }
        }
    }
    if changed {
        publish_apps(g);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Per-output-sink volume / mute (real devices; same model as the per-app path)
// ─────────────────────────────────────────────────────────────────────────────

/// Parse a `Device` `Route` param Pod → a [`RouteRead`] for an **output** route,
/// or `None` for input routes / unparseable pods. Reads the route `index` +
/// `device`, the nested `props` channel count and `(volume, mute)`. Volume is the
/// cube root of the max `channelVolumes` (matches the pavucontrol/wpctl "volume
/// %" — `channelVolumes` is linear amplitude).
fn parse_route(pod: &Pod) -> Option<RouteRead> {
    let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_from::<Value>(pod.as_bytes())
    else {
        return None;
    };
    let mut index = None;
    let mut direction = None;
    let mut card_device = None;
    let mut channels = 0usize;
    let mut volume = None;
    let mut muted = None;
    for prop in obj.properties {
        if prop.key == SPA_PARAM_ROUTE_index {
            if let Value::Int(i) = prop.value {
                index = Some(i);
            }
        } else if prop.key == SPA_PARAM_ROUTE_direction {
            if let Value::Id(id) = prop.value {
                direction = Some(id.0);
            }
        } else if prop.key == SPA_PARAM_ROUTE_device {
            if let Value::Int(d) = prop.value {
                card_device = Some(d);
            }
        } else if prop.key == SPA_PARAM_ROUTE_props {
            if let Value::Object(props) = prop.value {
                for p in props.properties {
                    if p.key == SPA_PROP_channelVolumes {
                        if let Value::ValueArray(ValueArray::Float(vs)) = p.value {
                            channels = vs.len();
                            let max = vs.into_iter().fold(f32::NEG_INFINITY, f32::max);
                            if max.is_finite() {
                                volume = Some(f64::from(max.max(0.0)).cbrt());
                            }
                        }
                    } else if p.key == SPA_PROP_mute {
                        if let Value::Bool(m) = p.value {
                            muted = Some(m);
                        }
                    }
                }
            }
        }
    }
    // Output routes only; need index + device to address the route on write.
    if direction != Some(SPA_DIRECTION_OUTPUT) {
        return None;
    }
    Some(RouteRead {
        index: index?,
        device: card_device?,
        channels: channels.max(1),
        volume,
        muted,
    })
}

/// Serialize a `Route` param Pod addressing `(index, card_device)` with the given
/// nested `Props` (`channelVolumes` and/or `mute`), `save = true` so the change
/// persists (matching `wpctl`/pavucontrol).
fn pod_route(index: i32, card_device: i32, props: Vec<Property>) -> Option<Vec<u8>> {
    let value = Value::Object(Object {
        type_: SpaTypes::ObjectParamRoute.as_raw(),
        id: ParamType::Route.as_raw(),
        properties: vec![
            Property {
                key: SPA_PARAM_ROUTE_index,
                flags: PropertyFlags::empty(),
                value: Value::Int(index),
            },
            Property {
                key: SPA_PARAM_ROUTE_device,
                flags: PropertyFlags::empty(),
                value: Value::Int(card_device),
            },
            Property {
                key: SPA_PARAM_ROUTE_props,
                flags: PropertyFlags::empty(),
                value: Value::Object(Object {
                    type_: SpaTypes::ObjectParamProps.as_raw(),
                    id: ParamType::Route.as_raw(),
                    properties: props,
                }),
            },
            Property {
                key: SPA_PARAM_ROUTE_save,
                flags: PropertyFlags::empty(),
                value: Value::Bool(true),
            },
        ],
    });
    let cursor = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &value).ok()?;
    Some(cursor.0.into_inner())
}

/// Push the current output-sink volume list to the daemon, sorted by description
/// then name for a stable UI order. Falls back to the node name when a sink has
/// no human description.
fn publish_sinks(g: &GraphState) {
    let mut sinks: Vec<SinkVolume> = g
        .sink_nodes
        .values()
        .map(|s| SinkVolume {
            name: s.name.clone(),
            description: if s.description.is_empty() {
                s.name.clone()
            } else {
                s.description.clone()
            },
            volume: s.volume,
            muted: s.muted,
        })
        .collect();
    sinks.sort_by(|a, b| {
        a.description
            .cmp(&b.description)
            .then_with(|| a.name.cmp(&b.name))
    });
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the receiver only goes away when the daemon exits"
    )]
    let _ = g.sinks_vol_tx.send(sinks);
}

/// Apply one per-sink volume/mute request by setting the owning `Device`'s
/// `Route` param (the user-facing volume/mute, what pavucontrol/wpctl drive —
/// *not* the node's converter `Props`), then refresh the list optimistically.
/// No-op until the route index has been read back from the device.
fn apply_sink_ctl(g: &mut GraphState, ctl: &SinkCtl) {
    let name = match ctl {
        SinkCtl::SetVolume { name, .. } | SinkCtl::SetMute { name, .. } => name.as_str(),
    };
    let Some(sink) = g.sink_nodes.values().find(|s| s.name == name) else {
        return;
    };
    let (device_id, route_device, route_index, channels) = (
        sink.device_id,
        sink.route_device,
        sink.route_index,
        sink.channels,
    );
    if route_index < 0 {
        return; // route not read back yet — can't address it
    }
    let channels = channels.clamp(1, MAX_CH);
    let props = match *ctl {
        SinkCtl::SetVolume { volume, .. } => {
            // Perceptual fraction (matches the system mixer) → linear amplitude.
            let v = volume.clamp(0.0, 4.0);
            let linear = (v * v * v) as f32;
            vec![Property {
                key: SPA_PROP_channelVolumes,
                flags: PropertyFlags::empty(),
                value: Value::ValueArray(ValueArray::Float(vec![linear; channels])),
            }]
        }
        SinkCtl::SetMute { muted, .. } => vec![Property {
            key: SPA_PROP_mute,
            flags: PropertyFlags::empty(),
            value: Value::Bool(muted),
        }],
    };
    let Some(bytes) = pod_route(route_index, route_device, props) else {
        return;
    };
    let Some(pod) = Pod::from_bytes(&bytes) else {
        return;
    };
    if let Some(bound) = g.devices.get(&device_id) {
        bound.device.set_param(ParamType::Route, 0, pod);
    }
    // Optimistic local update; the route read-back reconciles it next tick.
    if let Some(sink) = g.sink_nodes.values_mut().find(|s| s.name == name) {
        match *ctl {
            SinkCtl::SetVolume { volume, .. } => sink.volume = volume.clamp(0.0, 4.0),
            SinkCtl::SetMute { muted, .. } => sink.muted = muted,
        }
        sink.set_at = Some(Instant::now());
    }
    publish_sinks(g);
}

/// Re-enumerate every bound device's `Route` param so external volume/mute
/// changes (pavucontrol / wpctl) are picked up. A plain `subscribe_params` only
/// reliably delivers a device route's *initial* value, so we poll; results
/// arrive via each device's param listener into `route_reads`.
fn poll_routes(g: &GraphState) {
    for bound in g.devices.values() {
        bound.device.enum_params(0, Some(ParamType::Route), 0, 64);
    }
}

/// Fold the device `Route` read-back inbox into `sink_nodes` (matched by the
/// node's `device.id`) and republish on change — so the per-sink list reflects
/// the devices' real volume/mute, including changes made externally (pavucontrol
/// / wpctl). Latches the route index + device needed for writes. Called each
/// timer tick.
fn apply_sink_volumes(g: &mut GraphState) {
    // Drain (don't iterate): the device emits a Route event on every change, so
    // an empty inbox means "nothing new". The route index/device is latched into
    // the `SinkNode` below, so draining doesn't lose it — and crucially it stops
    // a stale cached read from reverting our own optimistic set on the next tick.
    let updates: Vec<((u32, i32), RouteRead)> = {
        let mut map = lock(&g.route_reads);
        if map.is_empty() {
            return;
        }
        map.drain().collect()
    };
    let now = Instant::now();
    let mut changed = false;
    for ((device_id, card_device), r) in updates {
        if let Some(sink) = g
            .sink_nodes
            .values_mut()
            .find(|s| s.device_id == device_id && s.profile_device.is_none_or(|p| p == card_device))
        {
            sink.route_index = r.index;
            sink.route_device = r.device;
            sink.channels = r.channels;
            if echo_pending(sink.set_at, now) {
                continue;
            }
            if let Some(v) = r.volume {
                let v = v.clamp(0.0, 4.0);
                if (sink.volume - v).abs() > 0.0005 {
                    sink.volume = v;
                    changed = true;
                }
            }
            if let Some(m) = r.muted {
                if sink.muted != m {
                    sink.muted = m;
                    changed = true;
                }
            }
        }
    }
    if changed {
        publish_sinks(g);
    }
}

/// Keep the "resonance" sink's volume/mute and the real output device's in sync,
/// so the desktop's volume keys/slider (which act on the default sink — ours)
/// control the device's master volume, and changes made elsewhere (Resonance's
/// own slider, pavucontrol) show up on our sink. Called each timer tick.
///
/// A change read back from our sink is the user's: forward it to the device.
/// Otherwise mirror the device onto our sink. The device wins on first sync.
fn sync_master_volume(g: &mut GraphState) {
    let Some(target) = find_target_sink(g) else {
        return;
    };
    let Some((name, real)) = g
        .sink_nodes
        .get(&target)
        .filter(|s| s.route_index >= 0)
        .map(|s| (s.name.clone(), (s.volume, s.muted)))
    else {
        return; // device route not read back yet
    };
    let (rv, rm) = std::mem::take(&mut *lock(&g.virt_read));
    let Some((vv, vm)) = g.virt_state else {
        set_virt_volume(g, real);
        return;
    };
    let (nv, nm) = (rv.unwrap_or(vv), rm.unwrap_or(vm));
    let vol_changed = (nv - vv).abs() > 0.0005;
    if vol_changed || nm != vm {
        if vol_changed {
            apply_sink_ctl(
                g,
                &SinkCtl::SetVolume {
                    name: name.clone(),
                    volume: nv,
                },
            );
        }
        if nm != vm {
            apply_sink_ctl(g, &SinkCtl::SetMute { name, muted: nm });
        }
        g.virt_state = Some((nv, nm));
    } else if (real.0 - vv).abs() > 0.0005 || real.1 != vm {
        set_virt_volume(g, real);
    }
}

/// Set our "resonance" sink's `Props` to `(volume, muted)` and record it as known.
fn set_virt_volume(g: &mut GraphState, (volume, muted): (f64, bool)) {
    let Some((node, _)) = &g.virt_node else {
        return;
    };
    let linear = volume.powi(3) as f32;
    for bytes in [
        pod_channel_volumes(g.active_channels, linear),
        pod_mute(muted),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(pod) = Pod::from_bytes(&bytes) {
            node.set_param(ParamType::Props, 0, pod);
        }
    }
    g.virt_state = Some((volume, muted));
}

// ─────────────────────────────────────────────────────────────────────────────
// Link / routing helpers
// ─────────────────────────────────────────────────────────────────────────────

/// The real output sink Resonance feeds, by priority: the explicit pin
/// (`SetOutputTarget`) — which always wins; else the live system default sink
/// (so the system output switcher / BT hot-plug retargets us when unpinned);
/// else `PipeWire`'s default from before Resonance took over; else the lowest-id
/// real sink (deterministic). `None` if none is known yet.
fn find_target_sink(g: &GraphState) -> Option<u32> {
    let find_sink = |name: &str| -> Option<u32> {
        g.nodes
            .iter()
            .find(|(id, n)| {
                n.media_class == "Audio/Sink" && n.name == name && **id != g.sink_node_id
            })
            .map(|(id, _)| *id)
    };
    g.preferred_output
        .as_deref()
        .and_then(find_sink)
        .or_else(|| lock(&g.live_default).as_deref().and_then(find_sink))
        .or_else(|| lock(&g.original_default).as_deref().and_then(find_sink))
        .or_else(|| {
            g.nodes
                .iter()
                .filter(|(id, n)| {
                    n.media_class == "Audio/Sink" && n.name != "resonance" && **id != g.sink_node_id
                })
                .min_by_key(|(id, _)| **id)
                .map(|(id, _)| *id)
        })
}

/// The channel count of the current output device (its input-port count), or 0
/// when no target sink is known yet. Used to drive live channel-count following.
fn device_channels(g: &GraphState) -> usize {
    match find_target_sink(g) {
        Some(tid) => g
            .ports
            .values()
            .filter(|p| p.node_id == tid && !p.is_output)
            .count(),
        None => 0,
    }
}

fn reroute(g: &mut GraphState) {
    let core_ptr = g.raw_core as *mut pw_sys::pw_core;
    // SAFETY: `raw_core` is the core of the current connection: `build_and_run` stores
    // it before registering the listeners and timer that lead here, and drops those
    // before the core. `Core` is a transparent wrapper around `pw_core`.
    let core: &pw::core::Core = unsafe { &*core_ptr.cast::<pw::core::Core>() };

    // sink-monitor → filter-in
    if g.sink_node_id != u32::MAX && g.filter_node_id != u32::MAX {
        let srcs: Vec<_> = g
            .ports
            .values()
            .filter(|p| p.node_id == g.sink_node_id && p.is_output && p.is_monitor)
            .cloned()
            .collect();
        let dsts: Vec<_> = g
            .ports
            .values()
            .filter(|p| p.node_id == g.filter_node_id && !p.is_output)
            .cloned()
            .collect();
        if !srcs.is_empty() && !dsts.is_empty() {
            g.monitor_links.clear();
            g.monitor_links = create_links(core, &srcs, &dsts);
        }
    }

    // Report available sinks (name + friendly description) for the selection UI.
    let mut available: Vec<(String, String)> = g
        .nodes
        .values()
        .filter(|n| n.media_class == "Audio/Sink" && n.name != "resonance")
        .map(|n| (n.name.clone(), n.description.clone()))
        .collect();
    available.sort();
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the receiver only goes away when the daemon exits"
    )]
    let _ = g.sinks_tx.send(available);

    // filter-out → real device
    if g.filter_node_id != u32::MAX {
        let real_sink_id = find_target_sink(g);
        if let Some(tid) = real_sink_id {
            // Report the device name to the daemon when it changes (for output→profile mapping).
            if let Some(name) = g.nodes.get(&tid).map(|n| n.name.clone()) {
                if g.last_output.as_deref() != Some(name.as_str()) {
                    g.last_output = Some(name.clone());
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the receiver only goes away when the daemon exits"
                    )]
                    let _ = g.output_tx.send(name);
                }
            }
            let srcs: Vec<_> = g
                .ports
                .values()
                .filter(|p| p.node_id == g.filter_node_id && p.is_output)
                .cloned()
                .collect();
            let dsts: Vec<_> = g
                .ports
                .values()
                .filter(|p| p.node_id == tid && !p.is_output)
                .cloned()
                .collect();
            if !srcs.is_empty() && !dsts.is_empty() {
                g.out_links.clear();
                g.out_links = create_links(core, &srcs, &dsts);
            }
        }
    }
}

/// Extract the sink name from a `PipeWire` metadata default value, e.g.
/// `{ "name": "alsa_output.pci-0000_00_1b.0.analog-stereo" }` → the name.
fn parse_metadata_name(value: &str) -> Option<String> {
    let (_, after_key) = value.split_once("\"name\"")?;
    let (_, after_colon) = after_key.split_once(':')?;
    let (_, name) = after_colon.split_once('"')?;
    let (name, _) = name.split_once('"')?;
    Some(name.to_string())
}

/// Pair source ports to destination ports as `(src_id, dst_id)`: each source (in
/// port-id order) prefers a free destination carrying the *same* `audio.channel`
/// label (FL→FL, FC→FC, …), else falls back to the next free destination by
/// position (handles unlabeled ports and mismatched layouts). Stops when
/// destinations run out. Pure (no `PipeWire` calls) so the pairing is unit-testable.
fn pair_ports(srcs: &[PortMeta], dsts: &[PortMeta]) -> Vec<(u32, u32)> {
    let mut srcs_sorted = srcs.to_vec();
    srcs_sorted.sort_by_key(|p| p.id);
    // A destination is taken out of its slot once it is paired.
    let mut free: Vec<Option<&PortMeta>> = dsts.iter().map(Some).collect();

    let mut pairs = Vec::new();
    for s in &srcs_sorted {
        // Prefer a free same-label destination; else the first free one (positional).
        let pick = free
            .iter()
            .position(|d| d.is_some_and(|d| !d.channel.is_empty() && d.channel == s.channel))
            .or_else(|| free.iter().position(Option::is_some));
        let Some(dst) = pick.and_then(|i| free.get_mut(i)).and_then(Option::take) else {
            break;
        };
        pairs.push((s.id, dst.id));
    }
    pairs
}

fn create_links(
    core: &pw::core::Core,
    srcs: &[PortMeta],
    dsts: &[PortMeta],
) -> Vec<pw::link::Link> {
    let mut out = Vec::new();
    for (src_id, dst_id) in pair_ports(srcs, dsts) {
        let props = properties! {
            "link.output.port" => src_id.to_string(),
            "link.input.port"  => dst_id.to_string(),
            "object.linger"    => "false",
        };
        if let Ok(link) = core.create_object::<pw::link::Link>("link-factory", &props) {
            out.push(link);
        }
    }
    out
}

fn try_set_default(g: &mut GraphState) {
    if g.metadata_obj.is_none() || g.sink_node_id == u32::MAX || g.default_set {
        return;
    }
    if let Some(meta) = &g.metadata_obj {
        meta.set_property(
            0,
            "default.configured.audio.sink",
            Some("Spa:String:JSON"),
            Some("{ \"name\": \"resonance\" }"),
        );
        g.default_set = true;
        info!("Set 'Resonance EQ' as default audio output");
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// RT process callback
// ─────────────────────────────────────────────────────────────────────────────

/// Peak/RMS across mono `f32` buffers, one per channel (RT-thread passthrough metering).
/// Peak is the max over channels; RMS is the root-mean of per-channel mean-squares
/// — the N-channel generalisation of the old stereo helper.
///
/// # Safety
/// Each of `ptrs` must point to at least `n` valid `f32` samples.
unsafe fn ptrs_peak_rms(ptrs: &[*mut f32], n: usize) -> (f32, f32) {
    let mut peak = 0.0f32;
    let mut sumsq = 0.0f64;
    for &p in ptrs {
        // SAFETY: the caller guarantees `n` valid samples behind every pointer.
        let (pk, rms) = peak_rms_f32(unsafe { std::slice::from_raw_parts(p, n) });
        peak = peak.max(pk);
        sumsq += f64::from(rms) * f64::from(rms);
    }
    let rms = if ptrs.is_empty() {
        0.0
    } else {
        (sumsq / ptrs.len() as f64).sqrt() as f32
    };
    (peak, rms)
}

unsafe extern "C" fn filter_process_cb(data: *mut c_void, position: *mut spa_io_position) {
    // SAFETY: PipeWire calls this with the `data` given to `create_filter`: the boxed
    // `FilterData`, which outlives the filter and which nothing else touches while the
    // filter is connected. `position` is null-checked and valid for the cycle. The port
    // handles come from `add_filter_ports`, and every non-null DSP buffer returned for
    // them holds the `n` samples requested and is private to its port for the cycle.
    unsafe {
        let fd = &mut *data.cast::<FilterData>();
        if position.is_null() {
            return;
        }
        let n = (*position).clock.duration as usize;
        if n == 0 {
            return;
        }

        // Follow the graph's negotiated sample rate. `clock.rate` is the seconds-
        // per-tick fraction {num, denom}, so the rate in Hz is denom/num (the
        // common case is {1, 48000}). If the graph runs off-48k — a 44.1 kHz DAC,
        // a `default.clock.rate` override, a device that forces its own rate — the
        // biquad + effect coefficients were computed for the wrong rate, landing
        // every EQ band at the wrong frequency. Rebind to the live rate.
        //
        // `rebind_sample_rate` is a no-op when unchanged, so the steady state pays
        // nothing. It reallocates effect state on an actual change (rare: startup
        // off-48k, or a graph rate renegotiation), which can cost one block —
        // acceptable versus a whole session of wrong-rate audio.
        let rate = (*position).clock.rate;
        if rate.num > 0 {
            let sr = f64::from(rate.denom) / f64::from(rate.num);
            if sr > 0.0 {
                fd.chain.rebind_sample_rate(sr);
            }
        }
        // Publish the live rate for `status` (cheap relaxed store every block).
        // The in-graph filter captures and plays at the same graph rate, so no
        // resampling happens here — capture == DSP.
        fd.meters.set_sample_rate(fd.chain.sample_rate);
        fd.meters.set_capture_rate(fd.chain.sample_rate);
        // Publish the live channel width too: the backend follows the output
        // device's channel count (see the reconnect-loop rebuild), but the
        // daemon's mirror chain stays frozen at its startup width, so `status`
        // and `rebuild_chain` must read this rather than the stale mirror.
        fd.meters.set_channels(fd.in_ports.len());
        // Log the ACTUAL negotiated graph rate once it settles/changes (the
        // "ready" line above only knew the requested rate). Guarded so it fires
        // on startup + rare renegotiations, never per block.
        if (fd.chain.sample_rate - fd.logged_rate).abs() > 0.5 {
            fd.logged_rate = fd.chain.sample_rate;
            info!(
                "PipeWire graph rate: {:.0} Hz ({} ch)",
                fd.chain.sample_rate,
                fd.in_ports.len()
            );
        }

        // Gather the per-channel DSP buffers onto the stack (no heap on the RT
        // path). `channels` is fixed at the FilterData's port count.
        let channels = fd.in_ports.len();
        let mut ins: [*mut f32; MAX_CH] = [std::ptr::null_mut(); MAX_CH];
        let mut outs: [*mut f32; MAX_CH] = [std::ptr::null_mut(); MAX_CH];
        let ports = fd.in_ports.iter().zip(&fd.out_ports);
        for ((&inp, &outp), (in_buf, out_buf)) in ports.zip(ins.iter_mut().zip(&mut outs)) {
            *in_buf = pw_sys::pw_filter_get_dsp_buffer(inp, n as u32).cast::<f32>();
            *out_buf = pw_sys::pw_filter_get_dsp_buffer(outp, n as u32).cast::<f32>();
        }
        // Always in range: every path that sizes the ports keeps them in 1..=MAX_CH.
        let (Some(ins), Some(outs)) = (ins.get(..channels), outs.get(..channels)) else {
            return;
        };
        // No output buffers this cycle → nothing to write.
        if outs.iter().any(|p| p.is_null()) {
            return;
        }

        while let Ok(cmd) = fd.cmd_rx.pop() {
            apply_command(&mut fd.chain, cmd);
        }

        let have_in = ins.iter().all(|p| !p.is_null());
        if !have_in || !fd.chain.enabled {
            if have_in {
                for (&inp, &outp) in ins.iter().zip(outs) {
                    std::ptr::copy_nonoverlapping(inp, outp, n);
                }
                // Passthrough: in == out, no DSP cost.
                let (p, r) = ptrs_peak_rms(outs, n);
                fd.meters.store(Sample {
                    in_peak: p,
                    out_peak: p,
                    in_rms: r,
                    out_rms: r,
                    clip: p >= 0.999,
                    dsp_load: 0.0,
                    dsp_frame_us: 0,
                });
            } else {
                for &outp in outs {
                    std::ptr::write_bytes(outp, 0, n * std::mem::size_of::<f32>());
                }
                fd.meters.store(Sample::default());
            }
            // Keep the spectrum ring fed even while bypassed (power off) or with no
            // input: feed the mono mix of the output we just wrote. Without this
            // the ring starves and the analyzer freezes on its last full buffer.
            let sn = n.min(fd.spectrum_tx.slots());
            for i in 0..sn {
                let mut acc = 0.0f32;
                for &outp in outs {
                    acc += *outp.add(i);
                }
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "slots() bounded this loop, so the ring has room"
                )]
                let _ = fd.spectrum_tx.push(acc / channels as f32);
            }
            return;
        }

        // Reuse the pre-allocated scratch buffers (grow only if the quantum exceeds
        // MAX_QUANTUM, which is rare); no per-callback heap allocation in steady state.
        let need = n * channels;
        if fd.scratch.len() < need {
            fd.scratch.resize(need, 0.0);
        }
        if fd.routed.len() < need {
            fd.routed.resize(need, 0.0);
        }
        // Always in range: both buffers were just grown to at least `need`.
        let (Some(scratch), Some(routed)) = (fd.scratch.get_mut(..need), fd.routed.get_mut(..need))
        else {
            return;
        };
        for (i, frame) in scratch.chunks_exact_mut(channels).enumerate() {
            for (sample, &inp) in frame.iter_mut().zip(ins) {
                *sample = f64::from(*inp.add(i));
            }
        }
        let (in_peak, in_rms) = peak_rms(scratch);
        let t0 = Instant::now();
        fd.chain.process(scratch);
        // Output routing: a square remap (swap / per-channel gain) maps the
        // processed channels onto the same number of ports. A non-square matrix
        // can't change the fixed port count here, so it's skipped — full
        // up/downmix is the daemon-path backends' job (macOS), not the in-graph
        // filter's. `route` copies when there's no matrix or it's identity.
        // Only a true square remap at the live width is applied in-graph (the
        // filter has a fixed `channels` ports in and out). Requiring BOTH dims to
        // equal `channels` rejects a mismatched matrix that would misframe the
        // buffer; the daemon also validates this at install time.
        let route_applies =
            matches!(&fd.chain.routing, Some(m) if m.in_ch() == channels && m.out_ch() == channels);
        let out_buf: &[f64] = if route_applies {
            fd.chain.route(scratch, routed);
            routed
        } else {
            scratch
        };
        let dt = t0.elapsed();
        let (out_peak, out_rms) = peak_rms(out_buf);
        for (i, frame) in out_buf.chunks_exact(channels).enumerate() {
            for (&sample, &outp) in frame.iter().zip(outs) {
                *outp.add(i) = sample as f32;
            }
        }

        // DSP load = process time / the block's real-time budget (n / sample_rate).
        let budget = n as f64 / fd.chain.sample_rate;
        let load = if budget > 0.0 {
            (dt.as_secs_f64() / budget) as f32
        } else {
            0.0
        };
        fd.meters.store(Sample {
            in_peak,
            out_peak,
            in_rms,
            out_rms,
            clip: out_peak >= 0.999,
            dsp_load: load,
            dsp_frame_us: dt.as_micros() as u32,
        });

        // Spectrum: mono mix of the final output, per frame.
        let sn = n.min(fd.spectrum_tx.slots());
        for frame in out_buf.chunks_exact(channels).take(sn) {
            let acc = frame.iter().fold(0.0f64, |acc, &sample| acc + sample);
            #[expect(
                clippy::let_underscore_must_use,
                reason = "slots() bounded this loop, so the ring has room"
            )]
            let _ = fd.spectrum_tx.push((acc / channels as f64) as f32);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Raw pw_properties helper (for pw_filter FFI only)
// ─────────────────────────────────────────────────────────────────────────────

/// SPA channel-position names for `channels` ports. Uses the standard WAVE-order
/// names for 1..=8 (matching `resonance_ipc::default_channel_layout`, all valid
/// SPA positions); beyond 8 falls back to `AUX0..` (also valid SPA names) since
/// there are no further standard positions.
fn pw_channel_names(channels: usize) -> Vec<String> {
    if (1..=8).contains(&channels) {
        resonance_ipc::default_channel_layout(channels)
    } else {
        (0..channels).map(|i| format!("AUX{i}")).collect()
    }
}

fn pw_props_raw(pairs: &[(&str, &str)]) -> *mut pw_sys::pw_properties {
    use std::ffi::CString;
    // SAFETY: `pw_properties_new` with a null key returns an empty set (null only when
    // out of memory), and `pw_properties_set` copies both strings, which live across
    // the call.
    unsafe {
        let p = pw_sys::pw_properties_new(std::ptr::null());
        for (k, v) in pairs {
            // Skip a pair with an interior NUL rather than panic. Current callers
            // pass only static literals (none contain NUL), so this never fires —
            // but a future dynamic caller must not be able to crash the daemon.
            let (Ok(kc), Ok(vc)) = (CString::new(*k), CString::new(*v)) else {
                continue;
            };
            pw_sys::pw_properties_set(p, kc.as_ptr(), vc.as_ptr());
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_window_covers_only_recent_writes() {
        let t0 = Instant::now();
        assert!(!echo_pending(None, t0));
        assert!(echo_pending(Some(t0), t0));
        assert!(echo_pending(Some(t0), t0 + ECHO_GRACE / 2));
        assert!(!echo_pending(Some(t0), t0 + ECHO_GRACE));
        // A clock reading before the write never panics.
        assert!(echo_pending(Some(t0 + ECHO_GRACE), t0));
    }

    #[test]
    fn parse_metadata_name_extracts_sink() {
        assert_eq!(
            parse_metadata_name("{ \"name\": \"alsa_output.pci-0000_00_1b.0.analog-stereo\" }")
                .as_deref(),
            Some("alsa_output.pci-0000_00_1b.0.analog-stereo")
        );
        assert_eq!(
            parse_metadata_name("{\"name\":\"bluez_output.AA_BB\"}").as_deref(),
            Some("bluez_output.AA_BB")
        );
        assert_eq!(parse_metadata_name("null"), None);
        assert_eq!(parse_metadata_name("{}"), None);
    }

    fn port(id: u32, channel: &str) -> PortMeta {
        PortMeta {
            id,
            node_id: 0,
            is_output: false,
            is_monitor: false,
            channel: channel.to_string(),
        }
    }

    #[test]
    fn pair_ports_matches_by_channel_label() {
        // Destinations deliberately out of label order; pairing is by label.
        let srcs = [port(1, "FL"), port(2, "FR")];
        let dsts = [port(20, "FR"), port(21, "FL")];
        assert_eq!(pair_ports(&srcs, &dsts), vec![(1, 21), (2, 20)]);
    }

    #[test]
    fn pair_ports_falls_back_positional_when_unlabeled() {
        // Unlabeled destinations → positional (src id order ↔ dst index order).
        let srcs = [port(2, "FR"), port(1, "FL")];
        let dsts = [port(30, ""), port(31, "")];
        // srcs sorted by id → [1, 2]; positional → 1→30, 2→31.
        assert_eq!(pair_ports(&srcs, &dsts), vec![(1, 30), (2, 31)]);
    }

    #[test]
    fn pair_ports_stops_when_destinations_exhausted() {
        let srcs = [port(1, "FL"), port(2, "FR"), port(3, "FC")];
        let dsts = [port(10, "FL"), port(11, "FR")];
        assert_eq!(pair_ports(&srcs, &dsts), vec![(1, 10), (2, 11)]);
    }

    #[test]
    fn pair_ports_surround_all_matched_by_label() {
        let labels = ["FL", "FR", "FC", "LFE", "RL", "RR"];
        let srcs: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, c)| port(i as u32, c))
            .collect();
        // Destinations shuffled, ids offset.
        let dsts: Vec<_> = labels
            .iter()
            .rev()
            .enumerate()
            .map(|(i, c)| port(100 + i as u32, c))
            .collect();
        let pairs = pair_ports(&srcs, &dsts);
        assert_eq!(pairs.len(), 6);
        // Every source linked to the dst with the same label.
        for (sid, did) in pairs {
            let s_label = &srcs[sid as usize].channel;
            let d_label = &dsts.iter().find(|d| d.id == did).unwrap().channel;
            assert_eq!(s_label, d_label, "src {sid} → dst {did} same label");
        }
    }

    #[test]
    fn channel_follow_no_rebuild_until_stable() {
        // A fresh count seen for the first time: ticks reset to 1, no rebuild yet.
        let a = channel_follow_step(6, 2, 9, 2, false);
        assert_eq!(
            a,
            ChannelFollowAction {
                seen_count: 6,
                seen_ticks: 1,
                rebuild: false
            }
        );
        // Same count held but not yet stable (3 < 4 ticks): still no rebuild.
        let a = channel_follow_step(6, 6, 2, 2, false);
        assert_eq!(
            a,
            ChannelFollowAction {
                seen_count: 6,
                seen_ticks: 3,
                rebuild: false
            }
        );
    }

    #[test]
    fn channel_follow_rebuilds_once_stable() {
        // Held to the stable threshold and differs from active → rebuild.
        let a = channel_follow_step(6, 6, CHANNEL_FOLLOW_STABLE_TICKS - 1, 2, false);
        assert_eq!(
            a,
            ChannelFollowAction {
                seen_count: 6,
                seen_ticks: CHANNEL_FOLLOW_STABLE_TICKS,
                rebuild: true
            }
        );
    }

    #[test]
    fn channel_follow_no_rebuild_when_matching_or_pending_or_out_of_range() {
        // Equals the active count → no rebuild even when stable.
        assert!(!channel_follow_step(2, 2, 99, 2, false).rebuild);
        // A rebuild is already pending → don't re-fire.
        assert!(!channel_follow_step(6, 6, 99, 2, true).rebuild);
        // Out-of-range device count (> MAX_CH) the rebuild path can't act on.
        assert!(!channel_follow_step(MAX_CH + 1, MAX_CH + 1, 99, 2, false).rebuild);
        // Zero (no target sink known yet) is also out of the actionable range.
        assert!(!channel_follow_step(0, 0, 99, 2, false).rebuild);
    }

    #[test]
    fn channel_follow_ticks_saturate() {
        // seen_ticks must not wrap when the count holds for a very long time.
        let a = channel_follow_step(6, 6, u8::MAX, 6, false);
        assert_eq!(a.seen_ticks, u8::MAX);
    }

    #[test]
    fn pw_channel_names_standard_layouts() {
        assert_eq!(pw_channel_names(1), vec!["MONO"]);
        assert_eq!(pw_channel_names(2), vec!["FL", "FR"]);
        assert_eq!(
            pw_channel_names(6),
            vec!["FL", "FR", "FC", "LFE", "RL", "RR"]
        );
        // Beyond 8 → AUX fallback (valid SPA names).
        let n9 = pw_channel_names(9);
        assert_eq!(n9.len(), 9);
        assert_eq!(n9[0], "AUX0");
        assert_eq!(n9[8], "AUX8");
    }
}
