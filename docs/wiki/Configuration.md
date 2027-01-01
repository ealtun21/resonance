# Configuration

## Profiles & per-output mappings

A **profile** is a saved sound: preamp, power state, equalizer, effects, dither,
impulse response and phase mode. You can link a profile to an output device.
The profile then loads whenever that device becomes the output, for example
when you plug in your headphones.

```sh
resonance devices                 # list outputs; the active one is marked
resonance output <id>             # always use this output (or `auto` to follow the system)
resonance map studio              # link profile "studio" to the current output
resonance maps                    # list the links
resonance unmap                   # remove the link of the current output
```

`map` loads the profile right away and from then on each time the output
changes to that device. In the desktop app the link is on the Presets page
("Devices"); in the terminal app it is under Settings, Mappings and
Settings, Devices.

## What is restored after a restart

The daemon saves its current state about once a second and again when it
exits. When it starts again, after a reboot, an update or a crash, it comes
back with:

- the sound it last had (preamp, power, bands, effects, dither, impulse
  response, phase mode), including changes you had not saved to a profile;
- the name of the active profile;
- the output you had chosen with `resonance output`. On Windows this is the
  system's default playback device, which Windows remembers itself.

If the daemon starts on the same output it last played on, the restored sound
stays. If it starts on a different output that has a linked profile, that
profile loads instead.

The A and B compare slots are not kept.

As a safety net, if the daemon fails three times in a row within 15 seconds of
restoring, it sets the saved state aside (as `last-session.bad`) and starts
with defaults.

## Autostart / service control

```sh
resonance daemon enable           # start now and at every login
resonance daemon disable          # stop now and do not start at login
resonance daemon start|stop|restart|status
```

The mechanism is the native one of each system: a `systemd --user` unit on
Linux (or an autostart entry where `systemctl --user` is not available), a
LaunchAgent on macOS, and a Run registry value on Windows. See
[Installation → Run at login](Installation#run-at-login).

On Windows the installer's "Start Resonance automatically at logon" choice
sets the same registry value. Windows can also switch that entry off under
Settings, Apps, Startup (or in Task Manager, Startup apps); if the equalizer is
off after a reboot, check there too.

## System tray

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/tray.png" alt="The tray menu" width="360">
</div>

`resonance-tray` is an optional tray icon. Its menu has:

- **Power**: the power switch;
- **Presets**: load one of your saved profiles;
- **Open UI** (or **Show UI**) and **Quit UI**: open and close the app;
- **Daemon**: Start, Stop, Restart, Autostart;
- **Tray autostart at login**;
- **Quit Resonance**.

The tray is a separate program. It refuses to start when it finds neither the
desktop app, the terminal app nor the command line tool next to it or on the
`PATH`.

```sh
resonance tray start|stop|restart|status
resonance tray enable             # start now and at every login
resonance tray disable            # stop now and do not start at login
```

By default the desktop app starts the tray when it opens.

Settings, from the command line:

```sh
resonance tray config                       # show all
resonance tray config left-click menu       # toggle-ui | menu
resonance tray config poll 5                # seconds between refreshes, 1–60
resonance tray config quit-stops-daemon off # on | off
resonance tray config recent 12             # profiles in the Presets list, or: all
```

The same settings are on the Setup page of the desktop app and under Settings,
Tray in the terminal app. They are stored in `tray.toml` in the settings
folder:

```toml
left_click = "toggle-ui"     # or "menu": what a left click on the icon does
poll_secs = 3                # how often the tray asks the daemon for its state
quit_stops_daemon = true     # "Quit Resonance" also closes the daemon and the app
recent_count = 8             # how many profiles the Presets list shows
start_tray_with_gui = true   # the desktop app starts the tray when it opens
```

With `quit_stops_daemon = false`, the quit entry closes only the tray. Closing
the window of the desktop app never stops the daemon.

## Advanced-feature visibility

Some features are hidden until you switch them on, to keep the apps simple.
Hiding a feature does not turn it off in the sound. The desktop app shows the
switches, and the features, in Advanced mode only.

| Feature | Desktop app (Setup page, "Advanced features") | Terminal app (Settings, Preferences) |
| --- | --- | --- |
| Filter slope | Filter slope column | Show slope column, key `S` |
| Mid / side scope | Stereo scope column | Show scope column, key `M` |
| Dynamic EQ | Dynamic EQ column | Show dynamics, keys `y` / `Y` |
| Output dither | Output dither section | Show dither, key `D` |
| Convolution | Convolution section | Show IR, key `I` |
| Per-channel EQ and routing | Per-channel EQ | Show channels, keys `c` / `w` |

When a hidden feature is in use, for example after loading a profile that has
dither on, both apps show a short note that starts with `adv:` and names it
(`adv: dither scope`). The desktop app shows it in its status bar, in Advanced
mode.

## App settings

- The desktop app keeps its theme, interface size, mode and the switches above
  in `gui.toml`.
- The terminal app keeps its preferences in `tui.toml`.
- The **Matugen (auto)** theme of the desktop app reads its colours from
  `colors.json` in the settings folder, or else from `~/.cache/wal/colors.json`.

## File locations

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Settings folder | `~/.config/resonance/` | `~/Library/Application Support/resonance/` | `%LOCALAPPDATA%\resonance\` |
| Presets and curves | `~/.local/share/resonance/` | `~/Library/Application Support/resonance/` | `%LOCALAPPDATA%\resonance\` |
| Socket / port file | `$XDG_RUNTIME_DIR/resonance.sock` | `$TMPDIR/resonance.sock` | `%TEMP%\resonance.port` |
| Daemon log | see [Troubleshooting → Logs](Troubleshooting#logs) | `~/Library/Logs/resonance/` | `%LOCALAPPDATA%\resonance\resonanced.log` |

Inside the settings folder:

| File | Content |
| --- | --- |
| `profiles/<name>.toml` | One file per profile. |
| `config.toml` | The links between output devices and profiles. |
| `last-session.toml` | The state the daemon restores at its next start. |
| `known_sinks.toml` | Output devices seen so far, so that their names and links stay known while they are unplugged. |
| `tray.toml`, `gui.toml`, `tui.toml` | Settings of the tray, the desktop app and the terminal app. |

If `XDG_CONFIG_HOME` or `XDG_DATA_HOME` are set, the settings folder and the
presets folder are placed under them instead, on every platform.
`RESONANCE_SOCKET` sets the socket path (on Windows, the path of the port
file).
