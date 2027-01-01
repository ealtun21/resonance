<div align="center">

<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/banner.png" alt="Resonance" width="720">

</div>

**Resonance** is an equalizer for everything your computer plays, on **Linux,
macOS and Windows**. It runs in the background, puts a parametric equalizer and
a set of effects between your applications and your speakers or headphones, and
you control it from a desktop app, a terminal app or the command line.

It is made of separate programs:

| Program | What it is |
| --- | --- |
| `resonanced` | The daemon. It runs in the background and holds the sound settings. |
| `resonance-gui` | The desktop app. |
| `resonance-tui` | The terminal app. |
| `resonance` | The command line tool. |
| `resonance-tray` | An optional tray icon. |

<div align="center">

<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/gui-reference.png" alt="The Equalize page of the desktop app in Advanced mode" width="820">

</div>

## Wiki contents

- **[Installation](Installation)**: install on Linux, macOS and Windows, check a download, start at login.
- **[Usage](Usage)**: the command line, the terminal app, the desktop app, keyboard shortcuts.
- **[Presets](Presets)**: preset formats, profiles, AutoEq, squig.link, preset metadata.
- **[Effects & DSP](Effects)**: the signal chain and every effect.
- **[Configuration](Configuration)**: profiles per output device, what is restored after a restart, the tray, file locations.
- **[Troubleshooting](Troubleshooting)**: common problems on each platform, the logs, and the `resonance verify` tool.
- **[Architecture](Architecture)**: crates, signal flow, IPC.

## Quick start

**Linux and macOS**

```sh
curl -fsSL https://raw.githubusercontent.com/ealtun21/resonance/master/install.sh | bash
```

**Windows**: download `resonance-setup.exe` from the latest
[release](https://github.com/ealtun21/resonance/releases) and run it.

Then:

1. Open Resonance from your application menu, or run `resonance-gui`. The
   desktop app starts the daemon, which it calls the sound engine. If the
   window says the sound engine is not running, press Start the sound engine
   and tick the box to start it at login.
2. In Simple mode, type your headphone model and pick it from the list. For
   speakers, or a model that is not listed, use the tone sliders or the
   listening test.
3. Save the result as a profile on the Presets page and tie it to the output
   device, so it comes back whenever you use that device.

From a terminal:

```sh
resonance daemon enable      # start the daemon now and at every login
resonance status             # power, profile, effects, bands and levels
```

See **[Installation](Installation)** for the details of each platform.
