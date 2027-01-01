# Architecture

Resonance is a Rust workspace. One daemon holds the sound settings; every
interface is a client of it.

## Crate layout

```
resonance/
├── crates/
│   ├── resonance-dsp/        the DSP engine: filters, effects, convolution,
│   │                         the processing chain. No platform code.
│   ├── resonance-preset/     parsers for FxSound .fac and EqualizerAPO .txt,
│   │                         the EqualizerAPO writer, preset metadata
│   ├── resonance-autoeq/     fits parametric bands to a target curve
│   │                         (Rust port of peqdb/autoeq-c)
│   ├── resonance-ipc/        the protocol between daemon and clients, the
│   │                         transport, file locations, service and tray control
│   ├── resonance-reference/  target curves, measurements and the squig.link
│   │                         downloader, shared by the apps
│   ├── resonance-daemon/     the daemon (resonanced): audio backend, IPC
│   │                         server, profiles, session restore
│   │                           linux   → PipeWire
│   │                           macos   → Core Audio process tap
│   │                           windows → control only; the APO does the DSP
│   ├── resonance-apo/        the engine of the Windows Audio Processing
│   │                         Object and the shared state between it and the
│   │                         daemon
│   ├── resonance-cli/        command line client (resonance)
│   ├── resonance-tui/        terminal app (resonance-tui), built with ratatui
│   ├── resonance-gui/        desktop app (resonance-gui), built with GPUI
│   ├── resonance-tray/       optional tray icon (resonance-tray)
│   └── resonance-e2e/        test agent for live-audio end-to-end tests;
│                             not shipped
└── xtask/                    developer tasks (cargo xtask e2e)
```

## Signal flow per platform

- **Linux**: applications → virtual output **"Resonance EQ"** → PipeWire
  filter node "Resonance EQ Processor", which runs the chain → the real output
  device. WirePlumber metadata makes "Resonance EQ" the default output.
- **macOS**: a Core Audio process tap (`CATapDescription`) picks up the sound
  of every application and mutes the original path. The tap is wrapped in a
  private aggregate device. The daemon reads it through a Core Audio input
  callback, runs the chain, and plays the result on the output device.
- **Windows**: applications → Windows audio engine (`audiodg.exe`) → the
  Resonance **APO**, which runs the chain inside the engine → the device. The
  daemon does not touch the audio. It writes the current settings to a
  memory-mapped file that the APO reads, and reads levels back the same way.
  If the daemon stops updating that file for two seconds, the APO passes the
  sound through unchanged.

The **same chain** (`ProcessorChain` in `resonance-dsp`) runs on all three
platforms. Only the way the sound gets in and out differs.

## IPC

- **Encoding**: length-prefixed [postcard](https://crates.io/crates/postcard)
  messages.
- **Transport**: a Unix socket on Linux (`$XDG_RUNTIME_DIR/resonance.sock`) and
  macOS (`$TMPDIR/resonance.sock`). On Windows a TCP port on `127.0.0.1`; the
  daemon picks a free port and writes its number to `resonance.port` in
  `%TEMP%`. `RESONANCE_SOCKET` overrides the path.
- **Threads**: the IPC side hands changes to the real-time audio thread through
  a lock-free single-producer, single-consumer queue (`rtrb`), so the audio
  thread never waits for a client.
- **One daemon**: a lock makes sure only one daemon runs. A second one exits.

## DSP design notes

- 64-bit floating point (`f64`) throughout.
- The chain is built with a builder (`ProcessorChain::builder()`).
- Five effects are matched to **FxSound** so that its presets sound the same;
  see [Effects & DSP](Effects) for the formulas.

## Building & testing

```sh
cargo build --release --locked --all
make check      # cargo fmt --check, clippy with warnings as errors, cargo test --all
```

The Rust version is pinned in `rust-toolchain.toml`. Commits follow
Conventional Commits; run `make check` before each one. See the
[repository](https://github.com/ealtun21/resonance) for CI and the
[roadmap](https://github.com/ealtun21/resonance/blob/master/docs/ROADMAP.md).
