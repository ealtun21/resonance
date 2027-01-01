//! Last-session autosave/restore: after a crash or restart the daemon comes
//! back with the state it last had (EQ, effects, IR, pinned output, ...).
//!
//! Stored as `<config_dir>/last-session.toml` — deliberately OUTSIDE
//! `profiles/`, so it never shows in `list_profiles` and can't collide with a
//! user profile name. Written atomically by a 1 s polling task (changes between
//! ticks coalesce into one write; unchanged state writes nothing) and flushed
//! once more on clean shutdown. Restore goes through `apply_profile_chain`, so
//! the IR and the Windows APO snapshot are handled exactly like a profile load.
//! The profile mapped to an output loads when the output changes: it replaces the
//! restored state only if the backend comes up on another output than the session
//! played on.
//!
//! Crash-loop guard: `last-session.attempts` counts restores that did not
//! survive `STABLE_AFTER`. At `MAX_ATTEMPTS` the session is quarantined
//! (`.bad`) and the daemon starts with defaults. Clean shutdown resets it.

use crate::config::{self, Profile};
use crate::state::SharedState;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

const VERSION: u32 = 1;
const MAX_ATTEMPTS: u32 = 3;
const STABLE_AFTER: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Session {
    #[serde(default)]
    version: u32,
    profile: Profile,
    /// Pinned output node name (`None` = follow the system default).
    #[serde(default)]
    pinned_output: Option<String>,
    /// The preset or profile the state came from, as clients show it. Without it every
    /// client comes up after a restart with the sound restored and no preset marked.
    #[serde(default)]
    current_preset: Option<String>,
    /// The output the state played on. A profile mapped to an output loads when the output
    /// changes; coming back on the same output is not a change.
    #[serde(default)]
    active_output: Option<String>,
}

fn session_path(dir: &Path) -> PathBuf {
    dir.join("last-session.toml")
}
fn attempts_path(dir: &Path) -> PathBuf {
    dir.join("last-session.attempts")
}

fn capture(state: &SharedState) -> Session {
    let snap = state.snapshot();
    Session {
        version: VERSION,
        profile: Profile::from_state(&snap),
        pinned_output: snap.preferred_output,
        current_preset: snap.current_preset,
        active_output: snap.active_output,
    }
}

fn read_attempts(dir: &Path) -> u32 {
    std::fs::read_to_string(attempts_path(dir))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}
fn write_attempts(dir: &Path, n: u32) {
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(attempts_path(dir), n.to_string()));
    if let Err(e) = written {
        warn!("could not record the session restore attempt: {e}");
    }
}

/// Parse a session file; any problem (corrupt, future version) is an `Err`.
fn parse(text: &str) -> Result<Session, String> {
    let s: Session = toml::from_str(text).map_err(|e| e.to_string())?;
    if s.version > VERSION {
        return Err(format!("written by a newer daemon (v{})", s.version));
    }
    Ok(s)
}

/// Load the session from `dir`, honouring the crash-loop guard. Bumps the
/// attempts counter when a session is returned. Never fails: bad input is
/// quarantined and `None` returned.
fn load(dir: &Path) -> Option<Session> {
    let path = session_path(dir);
    let text = std::fs::read_to_string(&path).ok()?;
    let attempts = read_attempts(dir);
    let verdict = if attempts >= MAX_ATTEMPTS {
        Err(format!("{attempts} consecutive unstable starts"))
    } else {
        parse(&text)
    };
    match verdict {
        Ok(s) => {
            write_attempts(dir, attempts + 1);
            Some(s)
        }
        Err(e) => {
            warn!("not restoring last session ({e}); starting with defaults");
            if let Err(e) = std::fs::rename(&path, path.with_extension("bad")) {
                warn!("could not quarantine the last session: {e}");
            }
            write_attempts(dir, 0);
            None
        }
    }
}

/// Apply the saved session (if any) to the freshly built daemon. Call once,
/// before the IPC socket is bound and before `spawn`.
pub(crate) fn restore(state: &SharedState) {
    let Some(s) = load(&config::config_dir()) else {
        return;
    };
    info!("restoring last session");
    apply(s, state);
}

fn apply(s: Session, state: &SharedState) {
    crate::ipc_server::apply_profile_chain(&s.profile, state);
    let mut inner = state.lock();
    inner.current_preset = s.current_preset;
    inner.restored_output = s.active_output;
    if let Some(name) = s.pinned_output {
        // Windows pins by changing the OS default endpoint, which the OS
        // persists itself — never re-assert it behind the user's back; only
        // restore the field so clients keep showing the pin.
        //
        // A missing device is harmless: the backend falls back to the default
        // sink and re-pins if the device reappears.
        #[cfg(not(target_os = "windows"))]
        if inner.route_tx.send(name.clone()).is_err() {
            warn!("audio thread unavailable; pinned output '{name}' not restored live");
        }
        inner.preferred_output = Some(name);
    }
}

/// Whether `output`, the first one the backend reports after a start, is the one the
/// restored session played on: then its state stays, and the profile mapped to the output
/// is not loaded over it. Asked once; any later output is a change.
pub(crate) fn resumes_on(state: &SharedState, output: &str) -> bool {
    state.lock().restored_output.take().as_deref() == Some(output)
}

/// Change detector: the last text that reached the disk. Polling this at `TICK` is the
/// debounce. A write that failed is not recorded, so the next tick tries it again (on
/// Windows a scanner can hold the file for a moment).
#[derive(Default)]
struct ChangeGate(Option<String>);

impl ChangeGate {
    fn changed(&self, current: &str) -> bool {
        self.0.as_deref() != Some(current)
    }

    fn wrote(&mut self, text: String) {
        self.0 = Some(text);
    }
}

fn write(dir: &Path, text: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    config::write_atomic(&session_path(dir), text)
}

static HANDLE: std::sync::OnceLock<SharedState> = std::sync::OnceLock::new();

/// Start the autosave task. The file write runs on the blocking pool so the
/// IPC runtime never waits on disk.
pub(crate) fn spawn(state: &SharedState) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "spawn runs once per process; a second call would keep the same shared state"
    )]
    let _ = HANDLE.set(state.clone());
    let state = state.clone();
    tokio::spawn(async move {
        let dir = config::config_dir();
        let mut gate = ChangeGate::default();
        let started = tokio::time::Instant::now();
        let mut stable = false;
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            if !stable && started.elapsed() >= STABLE_AFTER {
                stable = true;
                write_attempts(&dir, 0);
            }
            let Ok(text) = toml::to_string_pretty(&capture(&state)) else {
                continue;
            };
            if gate.changed(&text) {
                let dir = dir.clone();
                let saved =
                    tokio::task::spawn_blocking(move || write(&dir, &text).map(|()| text)).await;
                match saved {
                    Ok(Ok(text)) => gate.wrote(text),
                    Ok(Err(e)) => warn!("could not autosave session: {e}"),
                    Err(e) => warn!("session autosave task failed: {e}"),
                }
            }
        }
    });
}

/// Final synchronous save on clean shutdown (also marks the run as stable).
pub(crate) fn flush() {
    let Some(state) = HANDLE.get() else { return };
    if state.0.is_poisoned() {
        return;
    }
    let dir = config::config_dir();
    if let Ok(text) = toml::to_string_pretty(&capture(state)) {
        if let Err(e) = write(&dir, &text) {
            warn!("could not save session on shutdown: {e}");
        }
    }
    write_attempts(&dir, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use resonance_ipc::EffectsState;

    fn tmp(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("resonance-session-{tag}-{}", std::process::id()));
        if d.exists() {
            std::fs::remove_dir_all(&d).unwrap();
        }
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample() -> Session {
        Session {
            version: VERSION,
            profile: Profile {
                preamp_db: -3.5,
                enabled: true,
                effects: EffectsState::default(),
                bands: Vec::new(),
                dither_bits: Some(16),
                convolution: None,
                phase_mode: false,
            },
            pinned_output: Some("alsa_output.dac".into()),
            current_preset: Some("Late Night".into()),
            active_output: Some("alsa_output.dac".into()),
        }
    }

    fn put(dir: &Path, s: &Session) {
        write(dir, &toml::to_string_pretty(s).unwrap()).unwrap();
    }

    #[test]
    fn round_trip() {
        let dir = tmp("rt");
        put(&dir, &sample());
        let s = load(&dir).expect("restored");
        assert!((s.profile.preamp_db + 3.5).abs() < 1e-9);
        assert_eq!(s.profile.dither_bits, Some(16));
        assert_eq!(s.pinned_output.as_deref(), Some("alsa_output.dac"));
        assert_eq!(s.current_preset.as_deref(), Some("Late Night"));
        assert_eq!(read_attempts(&dir), 1);
    }

    #[test]
    fn corrupt_or_future_file_is_quarantined_not_fatal() {
        let dir = tmp("bad");
        write(&dir, "this is {{ not toml").unwrap();
        assert!(load(&dir).is_none());
        assert!(dir.join("last-session.bad").exists());
        assert!(!session_path(&dir).exists());

        let mut s = sample();
        s.version = VERSION + 1;
        put(&dir, &s);
        assert!(load(&dir).is_none());
    }

    #[test]
    fn missing_file_is_none() {
        assert!(load(&tmp("none")).is_none());
    }

    #[test]
    fn crash_loop_guard_skips_after_max_attempts() {
        let dir = tmp("loop");
        put(&dir, &sample());
        for _ in 0..MAX_ATTEMPTS {
            assert!(load(&dir).is_some(), "below the limit restores");
        }
        assert!(load(&dir).is_none(), "limit reached: defaults");
        assert_eq!(read_attempts(&dir), 0, "counter reset after quarantine");
    }

    #[test]
    fn change_gate_skips_unchanged_and_retries_a_failed_write() {
        let mut g = ChangeGate::default();
        assert!(g.changed("a"), "first state is written");
        // The write failed, so nothing was recorded: the next tick tries again.
        assert!(g.changed("a"));
        g.wrote("a".into());
        assert!(!g.changed("a"), "unchanged writes nothing");
        // Several edits between two ticks arrive as one value: one write.
        assert!(g.changed("c"));
        g.wrote("c".into());
        assert!(!g.changed("c"));
    }

    #[test]
    fn a_restart_on_the_same_output_is_not_an_output_change() {
        let (state, _rx) = crate::ipc_server::tests::test_state();
        assert!(!resumes_on(&state, "alsa_output.dac"), "nothing restored");

        apply(sample(), &state);
        assert!(resumes_on(&state, "alsa_output.dac"));
        assert!(!resumes_on(&state, "alsa_output.dac"), "asked once");

        let (other, _rx) = crate::ipc_server::tests::test_state();
        apply(sample(), &other);
        assert!(!resumes_on(&other, "alsa_output.headphones"));
        assert!(
            !resumes_on(&other, "alsa_output.dac"),
            "the first output decides"
        );
    }

    #[test]
    fn the_preset_name_survives_a_restart() {
        let (state, _rx) = crate::ipc_server::tests::test_state();
        state.lock().current_preset = Some("Late Night".into());
        let saved = toml::to_string_pretty(&capture(&state)).unwrap();

        let (restarted, _rx) = crate::ipc_server::tests::test_state();
        apply(parse(&saved).unwrap(), &restarted);
        assert_eq!(
            restarted.snapshot().current_preset.as_deref(),
            Some("Late Night")
        );
    }

    #[test]
    fn session_is_outside_profiles_dir_and_name_cannot_collide() {
        let dir = tmp("list");
        assert!(!session_path(&dir).starts_with(dir.join("profiles")));
        // A user can't name a profile into the reserved dotted form.
        assert_eq!(config::sanitize_name(".last-session"), "last-session");
    }

    #[test]
    fn old_file_without_optional_fields_loads() {
        let toml = toml::to_string_pretty(&sample()).unwrap();
        let stripped: String = toml
            .lines()
            .filter(|l| {
                ![
                    "pinned_output",
                    "current_preset",
                    "active_output",
                    "version",
                ]
                .iter()
                .any(|field| l.starts_with(field))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let s = parse(&stripped).expect("loads");
        assert_eq!(s.pinned_output, None);
        assert_eq!(s.current_preset, None);
    }
}
