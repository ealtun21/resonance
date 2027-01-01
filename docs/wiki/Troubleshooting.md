# Troubleshooting

- [First checks](#first-checks)
- [Verify the audio path](#verify-the-audio-path-resonance-verify)
- [Linux / PipeWire](#linux--pipewire)
- [macOS](#macos)
- [Windows](#windows)
- [Logs](#logs)

## First checks

```sh
resonance status          # is the daemon there, is power on, which output is active
resonance daemon status   # is the service installed, running, enabled at login
```

- `cannot connect to daemon` means the daemon is not running. Start it with
  `resonance daemon start`, or `resonance daemon enable` to also start it at
  every login.
- If the first line of `status` says `off`, power is off and the sound passes
  through unchanged. Run `resonance power on`.
- If an effect is listed as `off`, its amount does nothing. Switch the effect
  on in the desktop app or the terminal app.

## Verify the audio path (`resonance verify`)

`resonance verify` plays test tones through the live audio path, records what
comes out of the chain and checks two things:

- **Pitch**: each tone must come back at its own frequency (within 3 %). A
  wrong pitch points to a sample-rate problem.
- **Frequency response**: the level of each tone must match what the current
  equalizer predicts, within 2 dB (`--tolerance-db`).

You will hear the tones. Lower your volume first if you use headphones.

```sh
resonance verify
resonance verify --json                        # machine-readable, for scripts
resonance verify --freqs 100,1000,10000        # choose the test frequencies
```

The command ends with an error (`audio-path verification failed`) when a check
fails.

When effects, convolution or dynamic EQ are active, the prediction does not
cover them. Compare two runs instead:

```sh
resonance verify --save-baseline before.json
# change something
resonance verify --baseline before.json
```

`--save-capture` and `--compare` do the same with a full recording and tell
you whether two settings differ in tone, only in timing, or not at all.

On Linux it needs `pw-play` (part of PipeWire), on macOS `afplay` (part of
macOS). On Windows, `--no-daemon` measures without the daemon (pitch and levels
only).

## Linux / PipeWire

- **No "Resonance EQ" output, or no sound.** Make sure PipeWire and WirePlumber
  are running and the daemon has started (`resonance status`). The daemon
  makes its virtual output the default one.
- **Wrong pitch after switching to another device** (for example Bluetooth).
  The daemon follows the rate of the output device and resamples when needed.
  Look at the `format` line of `resonance status`, run `resonance verify`, and
  open an issue with both outputs.
- **The desktop app does not start.** It needs a Vulkan loader and a Vulkan
  driver for your graphics card, plus libxcb, libxkbcommon, Wayland and
  fontconfig. See [Installation](Installation#prebuilt-release-binaries).
- **The daemon does not start at login.** Check `resonance daemon status` and
  run `resonance daemon enable`.
- **A leftover socket file** does not block the daemon; it replaces the file
  when it starts. A second daemon exits by itself while one is running.

## macOS

- **No sound is processed, everything is silent.** The permission is missing or
  was lost. Open System Settings, Privacy & Security, Screen Recording (named
  "Screen & System Audio Recording" on macOS 15), switch Resonance on and
  restart it. When the permission is missing, the daemon log has a line with
  `kTCCServiceAudioCapture: DENIED`. See [Installation → macOS](Installation#macos).
- **The permission is gone after an update or a rebuild.** The app is signed ad
  hoc, so macOS treats each build as a new app. Allow it again. If you build
  the app yourself, run `contrib/macos/make-signing-cert.sh` once, or set
  `SIGN_IDENTITY`, to keep the permission across builds.
- **It does not work when started from a terminal.** macOS then counts the
  permission for the terminal. Open Resonance from Spotlight or Launchpad.
- **`resonance: command not found`.** The installer links the command line
  tools into `~/.local/bin`. Add that folder to your `PATH`.

## Windows

- **Windows Security or SmartScreen warns about the installer.** The installer
  and the programs are not code-signed, so SmartScreen shows "Windows protected
  your PC" for a file it has not seen often. First make sure the file is
  genuine: see [Checking a download](Installation#checking-a-download). If it
  is, choose "More info" and then "Run anyway".
- **An antivirus flags the installer or a program.** This can happen with a new
  release of an unsigned program. Check the download as above, then please open
  an [issue](https://github.com/ealtun21/resonance/issues) with the detection
  name.
- **The equalizer is off after a reboot.** The sound is only processed while
  the daemon `resonanced.exe` runs. After a reboot it runs only if autostart is
  on. Open Resonance (this starts the daemon), then switch autostart on: the
  Setup page of the app, or `resonance daemon enable`. Two things can turn it
  off: the "Start Resonance automatically at logon" box was unticked during
  the install, or the entry "Resonance" is disabled in Windows under Settings,
  Apps, Startup (also shown in Task Manager, Startup apps). Resonance cannot
  see the second case and still shows autostart as on, so check there too.
- **Some applications are silent.** Applications that play protected (DRM)
  audio may go silent while the unsigned APO is installed. Uninstalling
  Resonance restores the audio settings.
- **No effect on one playback device.** The APO has to be attached to each
  playback device, and that needs administrator rights. The installer attaches
  it to the devices that exist at that time. For a device that appears later,
  the app shows "The equalizer is not set up for this output" in its status
  bar while that device plays: click **Set up…** and answer Yes to the prompt
  from Windows, which names Windows PowerShell because a script of Resonance
  does the work. All sound cuts out for a moment while Windows restarts its
  audio service. Without the app, run `resonance-setup.exe` again. The daemon
  log has a line `APO auto-attach` for each such device.
- **No effect at all.** Check that the daemon runs (`resonance status`) and
  that power is on. Then look at the logs below.
- **`resonance` is not recognized in a terminal.** The installer does not add
  the install folder to `PATH`. Run it as
  `"C:\Program Files\Resonance\resonance.exe"`, or add that folder to `PATH`.

## Logs

| Platform | Where the daemon log is |
| --- | --- |
| **Linux** with systemd | `journalctl --user -u resonanced` (add `-f` to follow) |
| **Linux** without systemd | No log file is written. Run the daemon in a terminal, see below. |
| **macOS** | `~/Library/Logs/resonance/resonanced.out.log` and `resonanced.err.log` |
| **Windows** | `%LOCALAPPDATA%\resonance\resonanced.log` |

If the desktop app could not start the daemon as a service and started it
itself, the log is `/tmp/resonanced.log` on Linux and
`~/Library/Logs/resonance/resonanced.log` on macOS.

Windows has two more logs, both in `%ProgramData%\Resonance\`:

- `apo.log`: written by the APO inside the Windows audio engine.
- `apo-install.log`: what the installer did when it registered the APO.

On Linux you can also run the daemon in a terminal and read its messages
there. Stop the running one first. `RUST_LOG=debug` gives more detail:

```sh
resonance daemon stop
RUST_LOG=debug resonanced
```

If something looks wrong, open an
[issue](https://github.com/ealtun21/resonance/issues) with the daemon log and
the output of `resonance status`.
