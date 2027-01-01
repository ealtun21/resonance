mod autoeq;
mod verify;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};
use resonance_ipc::{
    BandDynamics, BandScope, ChannelMask, Command, FxEffectId, Response, transport::SyncClient,
};
use resonance_preset::metadata::PresetMeta;
use std::io::{self, IsTerminal};
use std::path::Path;

#[derive(Parser)]
#[command(name = "resonance", about = "Control the Resonance EQ daemon", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(Subcommand)]
enum Sub {
    /// Show daemon status (default when no subcommand given)
    Status,
    /// Load a preset file (.fac or APO .txt)
    Load {
        /// Path to preset file
        path: String,
    },
    /// List preset files (defaults to the XDG preset library if no dir given)
    List {
        /// Directory to scan (optional)
        dir: Option<String>,
    },
    /// Show or edit a preset's metadata sidecar (`<file>.toml`; no daemon needed)
    Meta {
        /// Path to preset file (.fac or APO .txt)
        preset: String,
        /// Set the author
        #[arg(long)]
        author: Option<String>,
        /// Set the description
        #[arg(long)]
        desc: Option<String>,
        /// Set a tag (repeatable; together they replace the stored list)
        #[arg(long)]
        tag: Vec<String>,
        /// Remove the sidecar file entirely
        #[arg(long, conflicts_with_all = ["author", "desc", "tag"])]
        clear: bool,
    },
    /// Set an effect's intensity and switch the effect on
    Set {
        /// Effect: fidelity / ambience / surround / `dynamic_boost` / bass / crossfeed
        effect: String,
        /// Intensity 0–100; surround and bass also go down to -100
        #[arg(allow_negative_numbers = true)]
        value: i8,
    },
    /// Switch the sound processing on or off
    Power {
        /// on | off
        state: String,
    },
    /// Set preamp gain in dB
    Preamp {
        /// Gain in dB (e.g. -3.5)
        // Negative values are the primary use case; without this clap reads the
        // leading '-' as an unknown flag and rejects `resonance preamp -3.5`.
        #[arg(allow_hyphen_values = true)]
        db: f64,
    },
    /// Set output dither: off | 16 | 20 | 24 (TPDF to that bit depth)
    Dither {
        /// off | 16 | 20 | 24
        depth: String,
    },
    /// Load a convolution impulse response (room/speaker correction, HRTF)
    Ir {
        /// Path to a .wav IR, or: off (unload) | on (re-arm) | bypass (keep loaded, skip)
        target: String,
    },
    /// Verify the live audio path with test tones (pitch + frequency response)
    Verify {
        /// Comma-separated probe frequencies in Hz
        #[arg(long, default_value = "60,150,400,1000,2500,6000,12000")]
        freqs: String,
        /// Max per-tone deviation from the expected curve, in dB
        #[arg(long, default_value_t = 2.0)]
        tolerance_db: f64,
        /// Test-tone level (0–1 full scale)
        #[arg(long, default_value_t = 0.25)]
        amp: f64,
        /// Wait after starting each tone before measuring (ms)
        #[arg(long, default_value_t = 600)]
        settle_ms: u64,
        /// Length of audio measured per tone (ms)
        #[arg(long, default_value_t = 500)]
        capture_ms: u64,
        /// Save the measured response to a JSON baseline (for later A/B)
        #[arg(long)]
        save_baseline: Option<String>,
        /// Compare against a saved baseline instead of the EQ prediction
        #[arg(long)]
        baseline: Option<String>,
        /// Save a full-waveform broadband capture for A/B phase comparison
        #[arg(long)]
        save_capture: Option<String>,
        /// Compare a fresh broadband capture against a saved one (phase-audibility)
        #[arg(long)]
        compare: Option<String>,
        /// Broadband stimulus/capture length in seconds (A/B compare)
        #[arg(long, default_value_t = 2.0)]
        compare_secs: f64,
        /// Print machine-readable JSON
        #[arg(long)]
        json: bool,
        /// Windows only: measure without a daemon (pitch + levels; no EQ prediction)
        #[arg(long)]
        no_daemon: bool,
    },
    /// Save the current settings as a named profile
    Save {
        /// Profile name
        name: String,
    },
    /// Load a saved profile by name
    Profile {
        /// Profile name
        name: String,
    },
    /// List saved profiles
    Profiles,
    /// Delete a saved profile
    RmProfile {
        /// Profile name
        name: String,
    },
    /// Map the current output device to a profile (auto-loads on output change)
    Map {
        /// Profile name
        profile: String,
    },
    /// Remove the mapping for the current output device
    Unmap,
    /// List output→profile mappings
    Maps,
    /// Set an EQ band's filter slope in dB/oct (shelves + HP/LP only)
    BandSlope {
        /// Band index (1-based, as shown in `status`)
        index: usize,
        /// Slope: 12 | 24 | 48 dB/oct
        slope: u8,
    },
    /// Set an EQ band's stereo scope (audible only on >= 2-channel streams)
    BandScope {
        /// Band index (1-based, as shown in `status`)
        index: usize,
        /// Scope: stereo | mid | side
        scope: String,
    },
    /// Set or clear an EQ band's dynamic EQ — the band's gain morphs toward
    /// gain+range while in-band level exceeds the threshold (peaking bands only)
    BandDyn {
        /// Band index (1-based, as shown in `status`)
        index: usize,
        /// Threshold in dBFS (-80..0), or `off` to clear
        #[arg(allow_hyphen_values = true)]
        threshold: String,
        /// Max gain offset in dB (-24..24; negative = cut when loud)
        #[arg(allow_hyphen_values = true)]
        range: Option<f64>,
        /// Attack time constant in ms (default 5)
        attack: Option<f64>,
        /// Release time constant in ms (default 150)
        release: Option<f64>,
    },
    /// Switch the EQ phase behaviour: linear (fir, adds latency, no phase
    /// rotation) or minimum (biquads, zero latency — the default)
    Phase {
        /// linear | minimum (min)
        mode: String,
    },
    /// Audition one EQ band: `solo` bypasses every other band, `listen`
    /// band-passes the band's frequency region. Transient — never saved;
    /// suspends linear-phase while active. `off` clears the audition.
    Audition {
        /// Band index (1-based, as shown in `status`), or `off` to clear
        target: String,
        /// Mode: solo | listen (default solo). Ignored for `off`.
        mode: Option<String>,
    },
    /// Reset to defaults: flat EQ, all effects off, 0 dB preamp
    Reset,
    /// Export the current EQ to an `EqualizerAPO` .txt file
    Export {
        /// Output file path (e.g. ./my-eq.txt)
        path: String,
    },
    /// List available output devices and the active one
    Devices,
    /// Set the active output device by name, or "auto" to follow the OS default
    Output {
        /// Device name (from `devices`), or "auto" to follow the system default
        name: String,
    },
    /// Store the current state into an A/B comparison slot
    Store {
        /// Slot: a | b
        slot: String,
    },
    /// Recall a previously stored A/B slot
    Recall {
        /// Slot: a | b
        slot: String,
    },
    /// Import a preset file (.fac / APO .txt) or an exported profile (.toml) as a saved profile
    /// (does not load it)
    Import {
        /// Path to the preset or profile file
        path: String,
        /// Profile name (defaults to the file name)
        name: Option<String>,
    },
    /// Rename a saved profile
    Rename {
        /// Current profile name
        from: String,
        /// New profile name
        to: String,
    },
    /// Download an `AutoEq` headphone correction and import it as a profile
    Autoeq {
        /// Headphone name (e.g. "HD 600"); multiple words allowed
        query: Vec<String>,
    },
    /// Channel routing + per-channel EQ (N-channel support)
    Channel {
        // Optional so a bare `resonance channel` runs `info` (None → Info).
        #[command(subcommand)]
        action: Option<ChannelAction>,
    },
    /// List per-application audio streams the daemon can control
    Apps,
    /// Control one application's audio, e.g. `resonance app firefox.42 volume 150`
    App {
        /// Application key as shown by `resonance apps`
        key: String,
        #[command(subcommand)]
        action: AppAction,
    },
    /// List the output sinks (devices) the daemon can control
    Sinks,
    /// Control one output sink's volume, e.g. `resonance sink <name> volume 80`
    Sink {
        /// Sink node name as shown by `resonance sinks`
        name: String,
        #[command(subcommand)]
        action: SinkAction,
    },
    /// Send a raw shutdown signal to the daemon
    Shutdown,
    /// Manage the resonanced user service (start/stop/autostart). Backed by
    /// systemd (with an xdg-autostart fallback) on Linux, launchd on macOS, and
    /// the Run registry key on Windows.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// Manage the optional system-tray controller (start/stop/autostart/config).
    Tray {
        #[command(subcommand)]
        action: TrayAction,
    },
    /// Print shell completions
    Completions {
        /// Shell: bash | zsh | fish | elvish | powershell
        shell: Shell,
    },
}

#[derive(Subcommand)]
enum ChannelAction {
    /// Show the channel layout + active routing (default)
    Info,
    /// Swap two channels, e.g. `channel swap 0 1` (L/R swap)
    Swap { a: usize, b: usize },
    /// Clear routing — straight passthrough at the processing channel count
    Clear,
    /// Target an EQ band to a channel subset. `index` is 1-based (as shown in
    /// `status`); `channels` is a comma list of indices or names (e.g. `0,1`,
    /// `FL,FR`), or `all`.
    Band { index: usize, channels: String },
}

#[derive(Subcommand)]
enum AppAction {
    /// Set volume as a percentage, 0–400 (100 = unity; >100 boosts where supported)
    Volume { percent: u16 },
    /// Mute or unmute: on | off
    Mute { state: String },
}

#[derive(Subcommand)]
enum SinkAction {
    /// Set volume as a percentage, 0–400 (100 = unity; >100 boosts where supported)
    Volume { percent: u16 },
    /// Mute or unmute: on | off
    Mute { state: String },
}

#[derive(Subcommand)]
enum DaemonAction {
    /// Start the daemon now (installs the user service if needed)
    Start,
    /// Stop the running daemon
    Stop,
    /// Restart the daemon
    Restart,
    /// Enable autostart at login and start now
    Enable,
    /// Disable autostart and stop now
    Disable,
    /// Write/refresh the user service unit (systemd unit or launchd plist)
    Install,
    /// Remove the user service unit (systemd unit or launchd plist)
    Uninstall,
    /// Show service install/active/enabled status
    Status,
}

#[derive(Subcommand)]
enum TrayAction {
    /// Start the tray now (spawns resonance-tray if not running)
    Start,
    /// Stop the running tray
    Stop,
    /// Restart the tray
    Restart,
    /// Enable autostart at login and start now
    Enable,
    /// Disable autostart and stop now
    Disable,
    /// Write the autostart entry (does not start)
    Install,
    /// Remove the autostart entry
    Uninstall,
    /// Show running/autostart status
    Status,
    /// Get or set a config value: left-click | poll | quit-stops-daemon | recent
    Config {
        /// One of: left-click, poll, quit-stops-daemon, recent. Omit to print all.
        key: Option<String>,
        /// New value; omit to read the current value.
        value: Option<String>,
    },
}

fn main() -> Result<()> {
    // Piped invocations (`resonance status | head`) must end quietly when the
    // reader closes early, not panic on EPIPE — restore the default SIGPIPE
    // disposition that the Rust runtime masks.
    #[cfg(unix)]
    #[expect(
        unsafe_code,
        reason = "std has no safe way to restore a signal's default action"
    )]
    // SAFETY: installing SIG_DFL for SIGPIPE before any other thread exists.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let cli = Cli::parse();

    let sub = cli.cmd.unwrap_or(Sub::Status);

    // Handle completions without connecting to daemon
    if let Sub::Completions { shell } = sub {
        let mut cmd = Cli::command();
        let bin = cmd.get_name().to_string();
        generate(shell, &mut cmd, bin, &mut io::stdout());
        return Ok(());
    }

    // `autoeq` downloads + imports client-side, then asks the daemon to import.
    if let Sub::Autoeq { query } = &sub {
        let q = query.join(" ");
        if q.trim().is_empty() {
            bail!("usage: resonance autoeq <headphone name>");
        }
        let path = autoeq::run(&q)?;
        let p = Paint::auto();
        println!(
            "{} {}",
            p.dim("downloaded"),
            p.bold(&path.display().to_string())
        );
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        let resp = send(Command::ImportPreset {
            path: path.to_string_lossy().into_owned(),
            name,
        })?;
        print_response(resp);
        return Ok(());
    }

    // `daemon` controls the user service (systemd on Linux, launchd on
    // macOS); it never touches the socket.
    if let Sub::Daemon { action } = &sub {
        return run_daemon(action);
    }

    // `tray` controls the optional system-tray controller process; it never
    // touches the daemon socket.
    if let Sub::Tray { action } = &sub {
        return run_tray(action);
    }

    // `meta` reads/writes the preset's metadata sidecar client-side; it never
    // touches the socket (works with no daemon running).
    if let Sub::Meta {
        preset,
        author,
        desc,
        tag,
        clear,
    } = sub
    {
        return run_meta(Path::new(&absolutize(preset)), author, desc, tag, clear);
    }

    // `list` asks the daemon for preset paths, then enriches each line with
    // sidecar metadata read client-side (the daemon stays metadata-agnostic).
    if let Sub::List { dir } = sub {
        let resp = send(Command::ListPresets {
            dir: dir.map(absolutize),
        })?;
        if let Response::PresetList(list) = resp {
            print_preset_list(&Paint::auto(), &list);
        } else {
            print_response(resp);
        }
        return Ok(());
    }

    // `devices` reuses GetState but renders a sink list instead of full status.
    if let Sub::Devices = sub {
        let resp = send(Command::GetState)?;
        if let Response::State(s) = resp {
            print_devices(&Paint::auto(), &s);
            return Ok(());
        }
        print_response(resp);
        return Ok(());
    }

    // All `channel` subcommands need either a state fetch (info / layout-aware
    // band targeting) or a direct IPC send; handle them together.
    if let Sub::Channel { action } = &sub {
        return run_channel(action.as_ref());
    }

    // `apps` reuses GetState but renders the per-app list; `app …` maps to a
    // direct per-app control command.
    if let Sub::Apps = sub {
        return run_apps();
    }
    if let Sub::App { key, action } = &sub {
        return run_app(key, action);
    }
    if let Sub::Sinks = sub {
        return run_sinks();
    }
    if let Sub::Sink { name, action } = &sub {
        return run_sink(name, action);
    }

    // `verify` orchestrates tone playback + capture + analysis itself.
    if let Sub::Verify {
        freqs,
        tolerance_db,
        amp,
        settle_ms,
        capture_ms,
        save_baseline,
        baseline,
        save_capture,
        compare,
        compare_secs,
        json,
        no_daemon,
    } = sub
    {
        let freqs = freqs
            .split(',')
            .map(|s| {
                s.trim()
                    .parse::<f64>()
                    .ok()
                    .with_context(|| format!("bad frequency '{s}'"))
            })
            .collect::<Result<Vec<f64>>>()?;
        return verify::run(&verify::Options {
            freqs,
            tolerance_db,
            amp: amp.clamp(0.01, 1.0),
            settle_ms,
            capture_ms: capture_ms.max(100),
            save_baseline,
            baseline,
            save_capture,
            compare,
            compare_secs,
            json,
            no_daemon,
        });
    }

    // An amount for an effect that is switched off (as after `reset`) changes nothing you can hear.
    let switch_on = match &sub {
        Sub::Set { effect, value } if *value != 0 => Some(parse_effect(effect)?),
        _ => None,
    };
    let cmd = to_ipc_command(sub)?;
    if let Some(effect) = switch_on {
        let enabled = true;
        send(Command::SetEffectEnabled { effect, enabled })?;
    }
    let response = send(cmd)?;
    print_response(response);
    Ok(())
}

fn to_ipc_command(sub: Sub) -> Result<Command> {
    match sub {
        Sub::Status => Ok(Command::GetState),
        Sub::Load { path } => Ok(Command::LoadPreset {
            path: absolutize(path),
        }),
        Sub::Power { state } => Ok(Command::SetPower {
            enabled: parse_bool(&state)?,
        }),
        Sub::Preamp { db } => {
            if !db.is_finite() {
                bail!("preamp must be a finite number, got '{db}'");
            }
            Ok(Command::SetPreamp { db })
        }
        Sub::Dither { depth } => Ok(Command::SetDither {
            bits: parse_dither(&depth)?,
        }),
        Sub::Ir { target } => Ok(match target.to_ascii_lowercase().as_str() {
            "off" | "clear" | "none" => Command::ClearConvolutionIr,
            "on" | "enable" => Command::SetConvolutionEnabled { enabled: true },
            "bypass" | "disable" => Command::SetConvolutionEnabled { enabled: false },
            // Anything else is a path to a .wav impulse response.
            _ => Command::SetConvolutionIr {
                path: absolutize(target),
            },
        }),
        Sub::Set { effect, value } => {
            let effect = parse_effect(&effect)?;
            let value = f64::from(value) / 100.0;
            if !(effect.min()..=1.0).contains(&value) {
                bail!(
                    "intensity must be {}–100, got {}",
                    effect.min() * 100.0,
                    value * 100.0
                );
            }
            Ok(Command::SetEffectIntensity { effect, value })
        }
        Sub::Save { name } => Ok(Command::SaveProfile { name }),
        Sub::Profile { name } => Ok(Command::LoadProfile { name }),
        Sub::Profiles => Ok(Command::ListProfiles),
        Sub::RmProfile { name } => Ok(Command::DeleteProfile { name }),
        Sub::Map { profile } => Ok(Command::MapOutput { profile }),
        Sub::Unmap => Ok(Command::UnmapOutput),
        Sub::Maps => Ok(Command::ListMappings),
        Sub::Output { name } => {
            // `output auto` (or follow/default/system) clears the pin and tracks
            // the OS default device.
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "auto" | "follow" | "default" | "system"
            ) {
                Ok(Command::FollowSystemOutput)
            } else {
                Ok(Command::SetOutputTarget { node_name: name })
            }
        }
        Sub::BandSlope { index, slope } => {
            if index == 0 {
                bail!("band index is 1-based (see `status`)");
            }
            if !matches!(slope, 12 | 24 | 48) {
                bail!("slope must be 12, 24 or 48 dB/oct, got {slope}");
            }
            Ok(Command::SetBandSlope {
                index: index - 1,
                slope_db_oct: slope,
            })
        }
        Sub::BandScope { index, scope } => {
            if index == 0 {
                bail!("band index is 1-based (see `status`)");
            }
            let scope = match scope.to_ascii_lowercase().as_str() {
                "stereo" | "st" => BandScope::Stereo,
                "mid" | "m" => BandScope::Mid,
                "side" | "s" => BandScope::Side,
                other => bail!("scope must be stereo, mid or side, got {other}"),
            };
            Ok(Command::SetBandScope {
                index: index - 1,
                scope,
            })
        }
        Sub::BandDyn {
            index,
            threshold,
            range,
            attack,
            release,
        } => {
            if index == 0 {
                bail!("band index is 1-based (see `status`)");
            }
            let index = index - 1;
            if matches!(
                threshold.to_ascii_lowercase().as_str(),
                "off" | "none" | "clear"
            ) {
                return Ok(Command::SetBandDynamics {
                    index,
                    dynamics: None,
                });
            }
            let threshold_db: f64 = threshold
                .parse()
                .ok()
                .context("threshold must be a dBFS value or `off`")?;
            let Some(range_db) = range else {
                bail!("usage: band-dyn <index> <threshold_db> <range_db> [attack_ms] [release_ms]");
            };
            let dynamics = BandDynamics {
                threshold_db,
                range_db,
                attack_ms: attack.unwrap_or(BandDynamics::DEFAULT.attack_ms),
                release_ms: release.unwrap_or(BandDynamics::DEFAULT.release_ms),
            };
            if [
                dynamics.threshold_db,
                dynamics.range_db,
                dynamics.attack_ms,
                dynamics.release_ms,
            ]
            .iter()
            .any(|v| !v.is_finite())
            {
                bail!("dynamics parameters must be finite numbers");
            }
            Ok(Command::SetBandDynamics {
                index,
                dynamics: Some(dynamics),
            })
        }
        Sub::Phase { mode } => match mode.to_ascii_lowercase().as_str() {
            "linear" | "lin" => Ok(Command::SetPhaseMode { linear: true }),
            "minimum" | "min" => Ok(Command::SetPhaseMode { linear: false }),
            other => bail!("phase must be linear or minimum, got {other}"),
        },
        Sub::Audition { target, mode } => {
            if matches!(
                target.to_ascii_lowercase().as_str(),
                "off" | "none" | "clear"
            ) {
                return Ok(Command::SetBandAudition {
                    index: None,
                    mode: resonance_ipc::AuditionMode::Solo,
                });
            }
            let index: usize = target
                .parse()
                .ok()
                .context("band index must be a 1-based number or `off`")?;
            if index == 0 {
                bail!("band index is 1-based (see `status`)");
            }
            let mode = match mode
                .as_deref()
                .unwrap_or("solo")
                .to_ascii_lowercase()
                .as_str()
            {
                "solo" | "s" => resonance_ipc::AuditionMode::Solo,
                "listen" | "l" => resonance_ipc::AuditionMode::Listen,
                other => bail!("mode must be solo or listen, got {other}"),
            };
            Ok(Command::SetBandAudition {
                index: Some(index - 1),
                mode,
            })
        }
        Sub::Reset => Ok(Command::Reset),
        Sub::Export { path } => Ok(Command::ExportApo {
            path: absolutize(path),
        }),
        Sub::Store { slot } => Ok(Command::StoreSlot {
            slot: parse_slot(&slot)?,
        }),
        Sub::Recall { slot } => Ok(Command::RecallSlot {
            slot: parse_slot(&slot)?,
        }),
        Sub::Import { path, name } => Ok(Command::ImportPreset {
            path: absolutize(path),
            name,
        }),
        Sub::Rename { from, to } => Ok(Command::RenameProfile { from, to }),
        Sub::Shutdown => Ok(Command::Shutdown),
        // `Channel` is handled in `run_channel` (needs a state fetch); the others
        // are handled in `main` before this point.
        Sub::Channel { .. }
        | Sub::Daemon { .. }
        | Sub::Tray { .. }
        | Sub::Devices
        | Sub::Apps
        | Sub::App { .. }
        | Sub::Sinks
        | Sub::Sink { .. }
        | Sub::Completions { .. }
        | Sub::List { .. }
        | Sub::Meta { .. }
        | Sub::Autoeq { .. }
        | Sub::Verify { .. } => bail!("this command does not map to a single daemon request"),
    }
}

/// Handle the `channel` command group. `info` (or a bare `channel`) renders the
/// layout; `swap`/`clear` map straight to IPC; `band` fetches state first so
/// channel names resolve against the live layout and indices are range-checked.
fn run_channel(action: Option<&ChannelAction>) -> Result<()> {
    match action {
        None | Some(ChannelAction::Info) => {
            let resp = send(Command::GetState)?;
            if let Response::State(s) = resp {
                print_channels(&Paint::auto(), &s);
            } else {
                print_response(resp);
            }
            Ok(())
        }
        Some(ChannelAction::Swap { a, b }) => {
            print_response(send(Command::SwapChannels { a: *a, b: *b })?);
            Ok(())
        }
        Some(ChannelAction::Clear) => {
            print_response(send(Command::ClearRouting)?);
            Ok(())
        }
        Some(ChannelAction::Band { index, channels }) => {
            if *index == 0 {
                bail!("band index is 1-based (see `status`)");
            }
            let st = match send(Command::GetState)? {
                Response::State(s) => s,
                other => {
                    print_response(other);
                    return Ok(());
                }
            };
            let mask = parse_channel_mask(channels, &st)?;
            print_response(send(Command::SetBandChannels {
                index: index - 1,
                channels: mask,
            })?);
            Ok(())
        }
    }
}

/// `resonance apps`: fetch state and render the per-application stream list.
fn run_apps() -> Result<()> {
    match send(Command::GetState)? {
        Response::State(s) => {
            print_apps(&Paint::auto(), &s.apps);
            Ok(())
        }
        other => {
            print_response(other);
            Ok(())
        }
    }
}

/// `resonance app <key> volume|mute …`: map to a per-app control command.
fn run_app(key: &str, action: &AppAction) -> Result<()> {
    let (cmd, done) = match action {
        AppAction::Volume { percent } => {
            if *percent > 400 {
                bail!("volume must be 0–400, got {percent}");
            }
            let cmd = Command::SetAppVolume {
                key: key.to_string(),
                volume: f64::from(*percent) / 100.0,
            };
            (cmd, format!("volume {percent}%"))
        }
        AppAction::Mute { state } => {
            let muted = parse_bool(state)?;
            let key = key.to_string();
            let done = if muted { "muted" } else { "unmuted" };
            (Command::SetAppMute { key, muted }, done.to_string())
        }
    };
    let name = match send(Command::GetState)? {
        Response::State(s) => s
            .apps
            .into_iter()
            .find(|a| a.key == key)
            .map(|a| a.display_name),
        _ => None,
    };
    print_response(send(cmd)?);
    confirm(name.as_deref(), key, &done, "resonance apps");
    Ok(())
}

/// The line after a volume or mute request, such as `Game volume 45%`. The daemon takes a request
/// for a key it does not list and does nothing, so only a listed one is confirmed.
fn confirmation(
    p: &Paint,
    name: Option<&str>,
    key: &str,
    done: &str,
    list: &str,
) -> Result<String, String> {
    match name {
        Some(name) => Ok(format!("{} {}", p.bold(name), p.dim(done))),
        None => Err(format!(
            "{} '{key}' is not in `{list}`",
            p.yellow("warning:")
        )),
    }
}

fn confirm(name: Option<&str>, key: &str, done: &str, list: &str) {
    match confirmation(&Paint::auto(), name, key, done, list) {
        Ok(line) => println!("{line}"),
        Err(warning) => eprintln!("{warning}"),
    }
}

fn print_apps(p: &Paint, apps: &[resonance_ipc::AppStream]) {
    println!("{}", p.bold("application streams"));
    if apps.is_empty() {
        println!(
            "  {}",
            p.dim("(no per-app streams reported — backend may not support it yet)")
        );
        return;
    }
    for app in apps {
        let marker = if app.active {
            p.green("●")
        } else {
            p.dim("○")
        };
        let vol = format!("{:>4.0}%", app.volume * 100.0);
        let vol = if app.muted {
            p.red("muted")
        } else {
            p.cyan(&vol)
        };
        // Friendly name first; key dimmed so it's usable in `resonance app <key>`.
        println!(
            "  {marker} {}  {}  {}",
            p.bold(&app.display_name),
            vol,
            p.dim(&app.key)
        );
    }
}

fn run_sinks() -> Result<()> {
    match send(Command::GetState)? {
        Response::State(s) => {
            print_sinks(&Paint::auto(), &s.sinks);
            Ok(())
        }
        other => {
            print_response(other);
            Ok(())
        }
    }
}

/// `resonance sink <name> volume|mute …`: map to a per-sink control command.
fn run_sink(name: &str, action: &SinkAction) -> Result<()> {
    let (cmd, done) = match action {
        SinkAction::Volume { percent } => {
            if *percent > 400 {
                bail!("volume must be 0–400, got {percent}");
            }
            let cmd = Command::SetSinkVolume {
                name: name.to_string(),
                volume: f64::from(*percent) / 100.0,
            };
            (cmd, format!("volume {percent}%"))
        }
        SinkAction::Mute { state } => {
            let muted = parse_bool(state)?;
            let name = name.to_string();
            let done = if muted { "muted" } else { "unmuted" };
            (Command::SetSinkMute { name, muted }, done.to_string())
        }
    };
    let label = match send(Command::GetState)? {
        Response::State(s) => s
            .sinks
            .into_iter()
            .find(|sink| sink.name == name)
            .map(|sink| {
                if sink.description.is_empty() {
                    sink.name
                } else {
                    sink.description
                }
            }),
        _ => None,
    };
    print_response(send(cmd)?);
    confirm(label.as_deref(), name, &done, "resonance sinks");
    Ok(())
}

fn print_sinks(p: &Paint, sinks: &[resonance_ipc::SinkVolume]) {
    println!("{}", p.bold("output sinks"));
    if sinks.is_empty() {
        println!(
            "  {}",
            p.dim("(no output sinks reported — backend may not support it yet)")
        );
        return;
    }
    for sink in sinks {
        let vol = format!("{:>4.0}%", sink.volume * 100.0);
        let vol = if sink.muted {
            p.red("muted")
        } else {
            p.cyan(&vol)
        };
        let label = if sink.description.is_empty() {
            &sink.name
        } else {
            &sink.description
        };
        // Friendly description first; node name dimmed for `resonance sink <name>`.
        println!("  {}  {}  {}", p.bold(label), vol, p.dim(&sink.name));
    }
}

fn run_daemon(action: &DaemonAction) -> Result<()> {
    use resonance_ipc::service;
    let p = Paint::auto();
    if !service::manager_available() {
        bail!("{}", service::manager_unavailable_message());
    }
    match action {
        DaemonAction::Start => service::start()?,
        DaemonAction::Stop => service::stop()?,
        DaemonAction::Restart => service::restart()?,
        DaemonAction::Enable => service::enable()?,
        DaemonAction::Disable => service::disable()?,
        DaemonAction::Install => service::install()?,
        DaemonAction::Uninstall => service::uninstall()?,
        DaemonAction::Status => {}
    }
    let s = service::status();
    let yn = |b: bool, yes: &str, no: &str| {
        if b { p.green(yes) } else { p.dim(no) }
    };
    println!(
        "{}  {}  {}  {}",
        p.magenta_bold("♪ resonanced"),
        yn(s.active, "● running", "○ stopped"),
        yn(s.enabled, "autostart on", "autostart off"),
        yn(s.installed, "installed", "not installed"),
    );
    Ok(())
}

/// `resonance tray`: start/stop/autostart/config the optional system-tray
/// controller. The tray is a separate process (`resonance-tray`) that never
/// touches the daemon socket itself; this just manages its lifecycle.
fn run_tray(action: &TrayAction) -> Result<()> {
    use resonance_ipc::tray::{self, autostart, control};
    let p = Paint::auto();
    match action {
        TrayAction::Start => control::start()?,
        TrayAction::Stop => {
            control::stop()?;
        }
        TrayAction::Restart => {
            let _ = control::stop()?;
            std::thread::sleep(std::time::Duration::from_millis(200));
            control::start()?;
        }
        TrayAction::Enable => {
            autostart::enable()?;
            control::start()?;
        }
        TrayAction::Disable => {
            autostart::disable()?;
            let _ = control::stop()?;
        }
        TrayAction::Install => autostart::enable()?,
        TrayAction::Uninstall => autostart::disable()?,
        TrayAction::Status => {}
        TrayAction::Config { key, value } => {
            return run_tray_config(key.as_deref(), value.as_deref());
        }
    }
    // A tray that was just started needs a moment before it counts as running: without the
    // wait a successful start printed "stopped".
    if matches!(
        action,
        TrayAction::Start | TrayAction::Restart | TrayAction::Enable
    ) {
        for _ in 0..20 {
            if control::is_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let s = control::status();
    let yn = |b: bool, yes: &str, no: &str| {
        if b { p.green(yes) } else { p.dim(no) }
    };
    println!(
        "{}  {}  {}",
        p.magenta_bold("♪ resonance-tray"),
        yn(s.running, "● running", "○ stopped"),
        yn(s.autostart, "autostart on", "autostart off"),
    );
    // Guard: the tray cannot run standalone without a UI to control.
    if tray::installed_uis().is_empty() {
        println!("{}", p.dim("(no UI installed — tray will refuse to start)"));
    }
    Ok(())
}

/// `resonance tray config`: read or write one field of `tray.toml`. With no
/// key, print all fields; with a key but no value, print that field; with
/// both, set and persist it.
fn run_tray_config(key: Option<&str>, value: Option<&str>) -> Result<()> {
    use resonance_ipc::tray::{LeftClick, RECENT_ALL, RECENT_MAX, TrayConfig};
    // "All" (no limit) prints instead of the raw `RECENT_ALL` sentinel.
    let recent_str = |n: usize| {
        if n >= RECENT_MAX {
            "All".to_string()
        } else {
            n.to_string()
        }
    };
    let mut cfg = TrayConfig::load();
    let Some(key) = key else {
        println!("left-click       = {:?}", cfg.left_click);
        println!("poll             = {}", cfg.poll_secs);
        println!("quit-stops-daemon= {}", cfg.quit_stops_daemon);
        println!("recent           = {}", recent_str(cfg.recent_count));
        return Ok(());
    };
    let Some(value) = value else {
        match key {
            "left-click" => println!("{:?}", cfg.left_click),
            "poll" => println!("{}", cfg.poll_secs),
            "quit-stops-daemon" => println!("{}", cfg.quit_stops_daemon),
            "recent" => println!("{}", recent_str(cfg.recent_count)),
            _ => bail!("unknown key '{key}' (left-click|poll|quit-stops-daemon|recent)"),
        }
        return Ok(());
    };
    match key {
        "left-click" => {
            cfg.left_click = match value {
                "toggle-ui" | "toggle" => LeftClick::ToggleUi,
                "menu" => LeftClick::Menu,
                _ => bail!("left-click must be toggle-ui|menu"),
            };
        }
        "poll" => {
            let secs: u64 = value
                .parse()
                .ok()
                .context("poll must be an integer (seconds)")?;
            cfg.poll_secs = secs.clamp(1, 60);
        }
        "quit-stops-daemon" => cfg.quit_stops_daemon = parse_bool(value)?,
        "recent" => {
            // "all" (or any count at/above the max) = unlimited.
            cfg.recent_count = if value.eq_ignore_ascii_case("all") {
                RECENT_ALL
            } else {
                let n: usize = value
                    .parse()
                    .ok()
                    .context("recent must be an integer or 'all'")?;
                if n >= RECENT_MAX { RECENT_ALL } else { n }
            };
        }
        _ => bail!("unknown key '{key}' (left-click|poll|quit-stops-daemon|recent)"),
    }
    cfg.save()?;
    println!("set {key} = {value}");
    Ok(())
}

/// `resonance meta`: show or edit a preset's metadata sidecar. With no flags it
/// prints the stored metadata; edit flags update their field and re-save;
/// `--clear` removes the sidecar file.
fn run_meta(
    preset: &Path,
    author: Option<String>,
    desc: Option<String>,
    tags: Vec<String>,
    clear: bool,
) -> Result<()> {
    let p = Paint::auto();

    if clear {
        let sidecar = PresetMeta::sidecar_path(preset);
        match std::fs::remove_file(&sidecar) {
            Ok(()) => println!("{} {}", p.dim("removed"), sidecar.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                println!("{}", p.dim("(no metadata)"));
            }
            Err(e) => bail!("cannot remove {}: {e}", sidecar.display()),
        }
        return Ok(());
    }

    let editing = author.is_some() || desc.is_some() || !tags.is_empty();
    let meta = merge_meta(
        PresetMeta::load_for(preset).unwrap_or_default(),
        author,
        desc,
        tags,
    );
    if editing {
        // Require the preset itself so a typo can't strand an orphan sidecar.
        if !preset.is_file() {
            bail!("no such preset: {}", preset.display());
        }
        meta.save_for(preset).map_err(|e| {
            anyhow::anyhow!(
                "cannot write {}: {e}",
                PresetMeta::sidecar_path(preset).display()
            )
        })?;
    }

    if meta.is_empty() {
        println!("{}", p.dim("(no metadata)"));
        return Ok(());
    }
    let label = |k: &str| p.dim(&format!("{k:<12}"));
    if let Some(author) = &meta.author {
        println!("{}{author}", label("author"));
    }
    if let Some(desc) = &meta.description {
        println!("{}{desc}", label("description"));
    }
    if !meta.tags.is_empty() {
        println!("{}{}", label("tags"), meta.tags.join(", "));
    }
    Ok(())
}

/// Apply `meta` edit flags over the stored sidecar: each given flag replaces
/// its field, absent flags keep the stored value (tags replace as a whole list).
fn merge_meta(
    mut meta: PresetMeta,
    author: Option<String>,
    desc: Option<String>,
    tags: Vec<String>,
) -> PresetMeta {
    if author.is_some() {
        meta.author = author;
    }
    if desc.is_some() {
        meta.description = desc;
    }
    if !tags.is_empty() {
        meta.tags = tags;
    }
    meta
}

/// `resonance list`: one line per preset path, with `author — description`
/// appended (dimmed) when a metadata sidecar carries either field.
fn print_preset_list(p: &Paint, list: &[String]) {
    if list.is_empty() {
        println!("{}", p.dim("(none)"));
    }
    for name in list {
        match meta_tail(Path::new(name)) {
            Some(tail) => println!("{name}  {}", p.dim(&tail)),
            None => println!("{name}"),
        }
    }
}

/// The `author — description` tail for a `list` line; `None` when there is no
/// sidecar or it carries neither field (tags alone don't fit on a list line).
fn meta_tail(preset: &Path) -> Option<String> {
    let meta = PresetMeta::load_for(preset)?;
    let parts: Vec<String> = meta.author.into_iter().chain(meta.description).collect();
    (!parts.is_empty()).then(|| parts.join(" — "))
}

fn send(cmd: Command) -> Result<Response> {
    // No timeout: a CLI command may legitimately wait on slower daemon work
    // (preset import, AutoEq download-and-apply).
    let mut client =
        SyncClient::connect().map_err(|e| anyhow::anyhow!("cannot connect to daemon: {e}"))?;
    Ok(client.send_recv(cmd)?)
}

fn print_response(resp: Response) {
    let p = Paint::auto();
    match resp {
        Response::Ok => {}
        Response::State(s) => print_state(&p, &s),
        Response::PresetList(list) => {
            if list.is_empty() {
                println!("{}", p.dim("(none)"));
            }
            for name in list {
                println!("{name}");
            }
        }
        Response::Mappings(maps) => {
            if maps.is_empty() {
                println!("{}", p.dim("no output mappings"));
            }
            for (output, profile) in maps {
                println!("{}  {}  {}", p.cyan(&output), p.dim("→"), p.bold(&profile));
            }
        }
        // Raw capture is consumed by `verify`, never printed directly.
        Response::Capture { rate, samples } => {
            println!(
                "{}",
                p.dim(&format!(
                    "captured {} samples @ {rate:.0} Hz",
                    samples.len()
                ))
            );
        }
        Response::Imported(name) => {
            println!("{} {}", p.dim("imported as profile"), p.bold(&name));
        }
        Response::Error(e) => {
            eprintln!("{} {e}", p.red("error:"));
            std::process::exit(1);
        }
    }
}

#[expect(
    clippy::similar_names,
    reason = "`slope_tail` and `scope_tail` are deliberately parallel band-attribute tails"
)]
fn print_state(p: &Paint, s: &resonance_ipc::DaemonState) {
    // Header
    let power = if s.enabled {
        p.green("● on")
    } else {
        p.red("○ off")
    };
    println!("{}  {power}", p.magenta_bold("♪ Resonance"));
    println!();

    let label = |k: &str| p.dim(&format!("{k:<8}"));

    if let Some(out) = &s.active_output {
        let tail = match &s.mapped_profile {
            Some(prof) => format!("  {} {}", p.dim("→ mapped profile"), p.bold(prof)),
            None => String::new(),
        };
        println!("{}{}{tail}", label("output"), p.cyan(&s.sink_label(out)));
    }
    println!(
        "{}{}",
        label("preset"),
        s.current_preset.as_deref().unwrap_or("none")
    );
    println!("{}{:+.1} dB", label("preamp"), s.preamp_db);
    let resampling = (s.capture_rate - s.sample_rate).abs() > 1.0;
    let rate = if resampling {
        format!(
            "{:.0} Hz · {}ch  (resampling {:.0}→{:.0} Hz)",
            s.sample_rate, s.channels, s.capture_rate, s.sample_rate
        )
    } else {
        format!("{:.0} Hz · {}ch", s.sample_rate, s.channels)
    };
    println!("{}{}", label("format"), rate);
    // Routing: only shown when non-trivial (a remap or a changed output width).
    if s.routing.is_some() || (s.out_channels != 0 && s.out_channels != s.channels) {
        let out = if s.out_channels == 0 {
            s.channels
        } else {
            s.out_channels
        };
        println!(
            "{}{} → {} ch (custom remap)",
            label("route"),
            s.channels,
            out
        );
    }

    // Live meters.
    let m = &s.meters;
    let dbfs = |lin: f32| {
        if lin <= 1e-6 {
            "-inf".to_string()
        } else {
            format!("{:+.1}", 20.0 * lin.log10())
        }
    };
    let clip = if m.clip {
        p.red(" CLIP")
    } else {
        String::new()
    };
    println!(
        "{}in {} dB  out {} dB{}",
        label("levels"),
        dbfs(m.in_peak),
        dbfs(m.out_peak),
        clip
    );
    println!(
        "{}{:.0}% ({} µs/block)",
        label("dsp"),
        m.dsp_load * 100.0,
        m.dsp_frame_us
    );

    println!("{}{}", label("dither"), dither_label(s.dither_bits));

    if s.phase_mode_linear {
        let ms = s.eq_fir_latency_frames as f64 / s.sample_rate * 1000.0;
        let tail = if s.eq_fir_latency_frames > 0 {
            format!(" (+{ms:.1} ms)")
        } else {
            // Mode armed but no kernel (no linearizable bands) — IIR fallback.
            " (no static bands — minimum-phase fallback)".to_string()
        };
        println!("{}linear{tail}", label("phase"));
    }

    if let Some(c) = &s.convolution {
        let detail = if c.enabled {
            let ms = c.latency_frames as f64 / s.sample_rate * 1000.0;
            format!(
                "{} ({}ch, {} taps, +{ms:.1} ms)",
                c.name, c.ir_channels, c.taps
            )
        } else {
            format!("{} {}", c.name, p.dim("(bypassed)"))
        };
        println!("{}{}", label("ir"), detail);
    }

    // Effects with intensity bars. Iterate `FxEffectId::ALL` so new effects
    // (Crossfeed, …) show up automatically and stay in chain order.
    println!();
    println!("{}", p.bold("effects"));
    for id in FxEffectId::ALL {
        let (int, on) = s.effects.get(id);
        let pct = (int * 100.0).round() as i32;
        let state = if on { p.green("on ") } else { p.dim("off") };
        println!(
            "  {:<14} {} {:>4}%  {state}",
            effect_cli_name(id),
            p.cyan(&bar(int)),
            pct
        );
    }

    // EQ bands
    if !s.bands.is_empty() {
        println!();
        let solo_note = match s.audition {
            Some(a) => {
                let m = match a.mode {
                    resonance_ipc::AuditionMode::Solo => "SOLO",
                    resonance_ipc::AuditionMode::Listen => "LISTEN",
                };
                format!("  {}", p.yellow(&format!("{m} band {}", a.band + 1)))
            }
            None => String::new(),
        };
        println!(
            "{} {}{solo_note}",
            p.bold("bands"),
            p.dim(&format!("({})", s.bands.len()))
        );
        for (i, b) in s.bands.iter().enumerate() {
            let state = if b.enabled {
                p.green("on ")
            } else {
                p.dim("off")
            };
            let chlabel = mask_label(b.channels, &s.channel_layout, s.channels);
            // Slope only applies to shelves + HP/LP; hide it for single-biquad types.
            let slope_tail = if b.band_type.uses_slope() {
                format!("  {}", p.dim(&format!("{} dB/oct", b.slope_db_oct)))
            } else {
                String::new()
            };
            // Stereo is the default and stays implicit; show mid/side only.
            let scope_tail = if b.scope == BandScope::Stereo {
                String::new()
            } else {
                format!("  {}", p.dim(&b.scope.full().to_ascii_lowercase()))
            };
            let ch_tail = if chlabel.is_empty() {
                String::new()
            } else {
                format!("  {}", p.dim(&chlabel))
            };
            // range@threshold, e.g. "dyn -6@-30" = cut up to 6 dB above -30 dBFS.
            let dyn_tail = b.dynamics.map_or(String::new(), |d| {
                format!(
                    "  {}",
                    p.dim(&format!("dyn {:+.0}@{:.0}", d.range_db, d.threshold_db))
                )
            });
            let solo_tail = match s.audition {
                Some(a) if a.band == i => {
                    let m = match a.mode {
                        resonance_ipc::AuditionMode::Solo => "◀ solo",
                        resonance_ipc::AuditionMode::Listen => "◀ listen",
                    };
                    format!("  {}", p.yellow(m))
                }
                _ => String::new(),
            };
            let tail = format!("{slope_tail}{scope_tail}{dyn_tail}{ch_tail}{solo_tail}");
            println!(
                "  {:>2}  {}  {:>8.1} Hz  {:+5.1} dB  Q {:>4.2}  {state}{tail}",
                i + 1,
                p.cyan(b.band_type.abbrev()),
                b.freq,
                b.gain_db,
                b.q,
            );
        }
    }
}

/// Render the channel layout + active routing (the `channel info` view).
fn print_channels(p: &Paint, s: &resonance_ipc::DaemonState) {
    let out = if s.out_channels == 0 {
        s.channels
    } else {
        s.out_channels
    };
    println!(
        "{} {}",
        p.bold("channels"),
        p.dim(&format!("(in {} → out {out})", s.channels))
    );
    for (i, name) in s.channel_layout.iter().enumerate() {
        println!("  {:>2}  {}", i, p.cyan(name));
    }
    println!();
    match &s.routing {
        Some(rm) => println!(
            "{} {}",
            p.bold("routing"),
            p.dim(&format!("{}→{} matrix (custom remap)", rm.in_ch, rm.out_ch))
        ),
        None => println!("{} {}", p.bold("routing"), p.dim("passthrough")),
    }
    // Per-channel band targets, if any.
    let targeted: Vec<(usize, String)> = s
        .bands
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let l = mask_label(b.channels, &s.channel_layout, s.channels);
            (!l.is_empty()).then_some((i + 1, l))
        })
        .collect();
    if !targeted.is_empty() {
        println!();
        println!("{}", p.bold("per-channel bands"));
        for (idx, l) in targeted {
            println!("  {:>2}  {}", idx, p.cyan(&l));
        }
    }
}

fn print_devices(p: &Paint, s: &resonance_ipc::DaemonState) {
    println!("{}", p.bold("output sinks"));
    if s.available_sinks.is_empty() {
        println!("  {}", p.dim("(no output devices reported yet)"));
    }
    for sink in &s.available_sinks {
        let active = s.active_output.as_deref() == Some(sink.as_str());
        let preferred = s.preferred_output.as_deref() == Some(sink.as_str());
        let marker = if active { p.green("●") } else { p.dim("○") };
        let tail = if preferred {
            format!("  {}", p.dim("(preferred)"))
        } else {
            String::new()
        };
        let label = s.sink_label(sink);
        // Friendly name first; keep the node.name dimmed so it's still usable in `resonance output`.
        let id = if label == *sink {
            String::new()
        } else {
            format!("  {}", p.dim(sink))
        };
        println!("  {marker} {}{id}{tail}", p.cyan(&label));
    }
}

/// 12-cell intensity bar; fills on absolute value so bipolar effects still read.
fn bar(frac: f64) -> String {
    const WIDTH: usize = 12;
    let filled = ((frac.abs().clamp(0.0, 1.0)) * WIDTH as f64).round() as usize;
    let filled = filled.min(WIDTH);
    format!("{}{}", "█".repeat(filled), "░".repeat(WIDTH - filled))
}

/// Minimal ANSI colorizer; no-ops when stdout is not a terminal.
struct Paint {
    on: bool,
}

impl Paint {
    fn auto() -> Self {
        Self {
            on: std::io::stdout().is_terminal(),
        }
    }
    fn wrap(&self, code: &str, s: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
    fn red(&self, s: &str) -> String {
        self.wrap("31", s)
    }
    fn green(&self, s: &str) -> String {
        self.wrap("32", s)
    }
    fn cyan(&self, s: &str) -> String {
        self.wrap("36", s)
    }
    fn magenta_bold(&self, s: &str) -> String {
        self.wrap("1;35", s)
    }
    fn yellow(&self, s: &str) -> String {
        self.wrap("1;33", s)
    }
}

// ── Helpers ────────────────────────────────────────────────────────────────

/// Resolve a path against the *client's* working directory so the daemon — which
/// runs from a different cwd (often `/` under systemd) — operates on the file the
/// user meant. Leaves absolute paths untouched; the shell already expands `~`.
fn absolutize(path: String) -> String {
    let p = std::path::Path::new(&path);
    if p.is_absolute() {
        return path;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(p).to_string_lossy().into_owned(),
        Err(_) => path,
    }
}

fn parse_bool(s: &str) -> Result<bool> {
    match s.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" => Ok(true),
        "off" | "0" | "false" => Ok(false),
        _ => bail!("expected on/off, got '{s}'"),
    }
}

fn parse_slot(s: &str) -> Result<resonance_ipc::AbSlot> {
    match s.to_ascii_lowercase().as_str() {
        "a" => Ok(resonance_ipc::AbSlot::A),
        "b" => Ok(resonance_ipc::AbSlot::B),
        _ => bail!("expected slot a or b, got '{s}'"),
    }
}

/// Parse a channel spec against the live state: `all`, or a comma list of 0-based
/// indices / names (resolved against the device's actual layout, so names match
/// what `channel info` shows even on 4/5/7-channel devices). Indices/names beyond
/// the device's channel count are rejected.
fn parse_channel_mask(spec: &str, st: &resonance_ipc::DaemonState) -> Result<ChannelMask> {
    let s = spec.trim();
    if s.eq_ignore_ascii_case("all") {
        return Ok(ChannelMask::ALL);
    }
    let channels = st.channels;
    let mut idxs = Vec::new();
    for tok in s.split(',') {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        let idx = match t.parse::<usize>() {
            Ok(n) => n,
            Err(_) => resolve_name(t, st).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown channel '{t}' (use an index or a name from `channel info`)"
                )
            })?,
        };
        if channels != 0 && idx >= channels {
            bail!("channel {idx} out of range (device has {channels} channels)");
        }
        idxs.push(idx);
    }
    if idxs.is_empty() {
        bail!("no channels specified");
    }
    Ok(ChannelMask::from_indices(idxs))
}

/// Resolve a channel name to its index: prefer the live layout (count-correct on
/// any device), falling back to the fixed WAVE-order aliases.
fn resolve_name(name: &str, st: &resonance_ipc::DaemonState) -> Option<usize> {
    st.channel_layout
        .iter()
        .position(|l| l.eq_ignore_ascii_case(name))
        .or_else(|| channel_name_index(name))
}

/// Fixed WAVE-order name→index fallback (used only when the live layout lacks the
/// name). Aliases: FL/L, LFE/SUB, RL/BL, RR/BR.
fn channel_name_index(s: &str) -> Option<usize> {
    Some(match s.to_ascii_uppercase().as_str() {
        "FL" | "L" | "MONO" => 0,
        "FR" | "R" => 1,
        "FC" | "C" => 2,
        "LFE" | "SUB" => 3,
        "RL" | "BL" => 4,
        "RR" | "BR" => 5,
        "SL" => 6,
        "SR" => 7,
        _ => return None,
    })
}

/// Short `[FL,FR]`-style label for a band's channel target — empty when global.
fn mask_label(m: ChannelMask, layout: &[String], channels: usize) -> String {
    if channels == 0 || m.is_global(channels) {
        return String::new();
    }
    let names: Vec<String> = (0..channels)
        .filter(|&i| m.contains(i))
        .map(|i| layout.get(i).cloned().unwrap_or_else(|| format!("ch{i}")))
        .collect();
    // A non-global mask that selects no in-range channel is degenerate (e.g. an
    // out-of-range spec); show it explicitly rather than an empty `[]`.
    if names.is_empty() {
        return "[none]".to_string();
    }
    format!("[{}]", names.join(","))
}

/// Lowercase name the CLI prints and accepts for an effect (matches
/// `parse_effect`'s keys, so `status` output round-trips back into `set`).
const fn effect_cli_name(id: FxEffectId) -> &'static str {
    match id {
        FxEffectId::Fidelity => "fidelity",
        FxEffectId::Ambience => "ambience",
        FxEffectId::Surround => "surround",
        FxEffectId::DynamicBoost => "dynamic_boost",
        FxEffectId::Bass => "bass",
        FxEffectId::Crossfeed => "crossfeed",
    }
}

/// Human-readable dither state for `status` (`None` = off).
fn dither_label(bits: Option<u32>) -> String {
    match bits {
        None => "off".to_string(),
        Some(b) => format!("{b}-bit"),
    }
}

/// Parse a `dither` argument (`off` | `16` | `20` | `24`) into `Option<u32>`.
fn parse_dither(s: &str) -> Result<Option<u32>> {
    match s.to_ascii_lowercase().as_str() {
        "off" | "none" | "0" => Ok(None),
        "16" => Ok(Some(16)),
        "20" => Ok(Some(20)),
        "24" => Ok(Some(24)),
        _ => bail!("dither must be off/16/20/24, got '{s}'"),
    }
}

fn parse_effect(s: &str) -> Result<FxEffectId> {
    match s {
        "fidelity" => Ok(FxEffectId::Fidelity),
        "ambience" => Ok(FxEffectId::Ambience),
        "surround" => Ok(FxEffectId::Surround),
        "dynamic_boost" | "dynamic" => Ok(FxEffectId::DynamicBoost),
        "bass" => Ok(FxEffectId::Bass),
        "crossfeed" => Ok(FxEffectId::Crossfeed),
        _ => bail!(
            "unknown effect '{s}': use fidelity/ambience/surround/dynamic_boost/bass/crossfeed"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(effect: &str, value: i8) -> Result<Command> {
        to_ipc_command(Sub::Set {
            effect: effect.into(),
            value,
        })
    }

    #[test]
    fn set_takes_a_negative_amount_only_for_the_effects_that_have_one() {
        assert!(matches!(
            set("bass", -50),
            Ok(Command::SetEffectIntensity { value, .. }) if value.to_bits() == (-0.5f64).to_bits()
        ));
        assert!(set("fidelity", -50).is_err());
        assert!(set("bass", 101).is_err());
        let parsed = Cli::try_parse_from(["resonance", "set", "surround", "-30"]);
        assert!(matches!(
            parsed.map(|cli| cli.cmd),
            Ok(Some(Sub::Set { value: -30, .. }))
        ));
    }
    use resonance_preset::metadata::PresetMeta;
    use std::path::PathBuf;

    /// Fresh scratch dir per test so parallel tests never share sidecars.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("resonance-cli-meta-test-{name}"));
        #[expect(
            clippy::let_underscore_must_use,
            reason = "on a first run there is nothing to remove"
        )]
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn band_dyn(index: usize, threshold: &str, range: Option<f64>) -> Result<Command> {
        to_ipc_command(Sub::BandDyn {
            index,
            threshold: threshold.into(),
            range,
            attack: None,
            release: None,
        })
    }

    #[test]
    fn band_dyn_parses_set_with_defaults() {
        use resonance_ipc::BandDynamics;
        match band_dyn(2, "-30", Some(-6.0)).unwrap() {
            Command::SetBandDynamics {
                index,
                dynamics: Some(d),
            } => {
                assert_eq!(index, 1, "index is 1-based on the CLI");
                assert!((d.threshold_db - (-30.0)).abs() < 1e-9);
                assert!((d.range_db - (-6.0)).abs() < 1e-9);
                assert!((d.attack_ms - BandDynamics::DEFAULT.attack_ms).abs() < 1e-9);
                assert!((d.release_ms - BandDynamics::DEFAULT.release_ms).abs() < 1e-9);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn band_dyn_parses_off_and_rejects_bad_input() {
        assert!(matches!(
            band_dyn(1, "off", None).unwrap(),
            Command::SetBandDynamics {
                index: 0,
                dynamics: None,
            }
        ));
        // 0 index (1-based), missing range, and non-finite threshold all bail.
        assert!(band_dyn(0, "off", None).is_err());
        assert!(band_dyn(1, "-30", None).is_err());
        assert!(band_dyn(1, "nan", Some(-6.0)).is_err());
        assert!(band_dyn(1, "not-a-number", Some(-6.0)).is_err());
    }

    #[test]
    fn phase_parses_modes_and_rejects_garbage() {
        assert!(matches!(
            to_ipc_command(Sub::Phase {
                mode: "linear".into()
            })
            .unwrap(),
            Command::SetPhaseMode { linear: true }
        ));
        for m in ["minimum", "min"] {
            assert!(matches!(
                to_ipc_command(Sub::Phase { mode: m.into() }).unwrap(),
                Command::SetPhaseMode { linear: false }
            ));
        }
        assert!(
            to_ipc_command(Sub::Phase {
                mode: "sideways".into()
            })
            .is_err()
        );
    }

    #[test]
    fn audition_parses_index_mode_off_and_rejects_bad_input() {
        // 1-based index → 0-based command index; default mode = solo.
        assert!(matches!(
            to_ipc_command(Sub::Audition {
                target: "3".into(),
                mode: None
            })
            .unwrap(),
            Command::SetBandAudition {
                index: Some(2),
                mode: resonance_ipc::AuditionMode::Solo
            }
        ));
        assert!(matches!(
            to_ipc_command(Sub::Audition {
                target: "3".into(),
                mode: Some("listen".into())
            })
            .unwrap(),
            Command::SetBandAudition {
                index: Some(2),
                mode: resonance_ipc::AuditionMode::Listen
            }
        ));
        for off in ["off", "none", "clear", "OFF"] {
            assert!(matches!(
                to_ipc_command(Sub::Audition {
                    target: off.into(),
                    mode: None
                })
                .unwrap(),
                Command::SetBandAudition { index: None, .. }
            ));
        }
        // 0 (1-based), non-numeric, and bad mode all bail.
        assert!(
            to_ipc_command(Sub::Audition {
                target: "0".into(),
                mode: None
            })
            .is_err()
        );
        assert!(
            to_ipc_command(Sub::Audition {
                target: "x".into(),
                mode: None
            })
            .is_err()
        );
        assert!(
            to_ipc_command(Sub::Audition {
                target: "1".into(),
                mode: Some("bogus".into())
            })
            .is_err()
        );
    }

    #[test]
    fn merge_meta_overrides_only_given_flags() {
        let existing = PresetMeta {
            author: Some("old".into()),
            description: Some("kept".into()),
            tags: vec!["kept".into()],
        };
        let merged = merge_meta(existing, Some("new".into()), None, Vec::new());
        assert_eq!(merged.author.as_deref(), Some("new"));
        assert_eq!(merged.description.as_deref(), Some("kept"));
        assert_eq!(merged.tags, vec!["kept".to_string()]);
    }

    #[test]
    fn merge_meta_replaces_tag_list_wholesale() {
        let existing = PresetMeta {
            tags: vec!["a".into(), "b".into()],
            ..PresetMeta::default()
        };
        let merged = merge_meta(existing, None, None, vec!["c".into()]);
        assert_eq!(merged.tags, vec!["c".to_string()]);
    }

    #[test]
    fn meta_write_then_list_tail_reads_back() {
        // Integration through the public API: a `meta`-style write must show up
        // in the `list`-style read-back for the same preset path.
        let dir = scratch("write-read");
        let preset = dir.join("Rock.fac");
        std::fs::write(&preset, "dummy").unwrap();
        merge_meta(
            PresetMeta::load_for(&preset).unwrap_or_default(),
            Some("Jane".into()),
            Some("V-shaped".into()),
            vec!["rock".into()],
        )
        .save_for(&preset)
        .unwrap();
        assert_eq!(meta_tail(&preset).as_deref(), Some("Jane — V-shaped"));
    }

    #[test]
    fn meta_edit_on_missing_preset_bails_without_orphan_sidecar() {
        let dir = scratch("missing-preset");
        let preset = dir.join("typo.fac");
        let err = run_meta(&preset, Some("x".into()), None, Vec::new(), false).unwrap_err();
        assert!(err.to_string().contains("no such preset"), "got: {err}");
        assert!(
            !PresetMeta::sidecar_path(&preset).exists(),
            "bail must not strand an orphan sidecar"
        );
    }

    #[test]
    fn meta_tail_absent_without_sidecar() {
        let dir = scratch("no-sidecar");
        assert_eq!(meta_tail(&dir.join("plain.txt")), None);
    }

    #[test]
    fn meta_tail_skips_tags_only_sidecars() {
        // `list` appends author/description only; a tags-only sidecar must not
        // leave a dangling separator on the line.
        let dir = scratch("tags-only");
        let preset = dir.join("t.fac");
        PresetMeta {
            tags: vec!["edm".into()],
            ..PresetMeta::default()
        }
        .save_for(&preset)
        .unwrap();
        assert_eq!(meta_tail(&preset), None);
    }

    #[test]
    fn meta_tail_uses_single_field_alone() {
        let dir = scratch("desc-only");
        let preset = dir.join("d.txt");
        PresetMeta {
            description: Some("flat studio".into()),
            ..PresetMeta::default()
        }
        .save_for(&preset)
        .unwrap();
        assert_eq!(meta_tail(&preset).as_deref(), Some("flat studio"));
    }

    #[test]
    fn volume_and_mute_confirm_only_a_listed_target() {
        let p = Paint { on: false };
        assert_eq!(
            confirmation(&p, Some("Game"), "game.7", "volume 45%", "resonance apps"),
            Ok("Game volume 45%".to_string())
        );
        assert_eq!(
            confirmation(&p, None, "game.7", "muted", "resonance apps"),
            Err("warning: 'game.7' is not in `resonance apps`".to_string())
        );
    }

    #[test]
    fn cli_command_tree_is_valid() {
        Cli::command().debug_assert();
    }
}
