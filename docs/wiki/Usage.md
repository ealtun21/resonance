# Usage

The daemon `resonanced` does the work. The command line tool, the terminal app
and the desktop app all talk to the same daemon, so you can use any of them, or
several at once.

Start the daemon in one of these ways:

```sh
resonance daemon enable      # start now and at every login
resonance daemon start       # start now only
```

The desktop app also starts the daemon when it opens. See
[Installation → Run at login](Installation#run-at-login).

- [CLI reference](#cli-reference)
- [TUI](#tui)
- [GUI](#gui)
- [Keyboard & mouse shortcuts](#keyboard--mouse-shortcuts)
- [Socket & environment](#socket--environment)

---

## CLI reference

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/cli.png" alt="Output of the resonance command" width="720">
</div>

`resonance` with no arguments is the same as `resonance status`.
`resonance --help` and `resonance <command> --help` list every option. On
Windows the tool is `resonance.exe` in the install folder.

### State

```sh
resonance status              # output, profile, preamp, format, levels, effects, bands
resonance power on|off        # process the sound, or pass it through unchanged
resonance preamp -3.5         # preamp gain in dB (the daemon limits it to -60 … +24)
resonance reset               # no bands, all effects off, 0 dB preamp
resonance phase linear|minimum   # EQ phase mode, see Effects & DSP
resonance dither off|16|20|24    # output dither to that bit depth
resonance ir room.wav         # load a WAV impulse response for convolution
resonance ir bypass|on|off    # keep it loaded but skip it | use it again | unload it
```

### Effects

```sh
resonance set fidelity 70     # amount 0–100
```

The effect names are `fidelity`, `ambience`, `surround`, `dynamic_boost` (or
`dynamic`), `bass` and `crossfeed`.

`set` changes the amount only. It does not switch an effect on. After
`resonance reset`, or when an effect was switched off in one of the apps,
`resonance status` shows it as `off`; switch it on in the desktop app or the
terminal app. Surround and Bass also have negative amounts (narrower, less
bass); those can only be set in the apps.

### Bands

The command line changes bands that exist. To add, move or remove bands, use
the terminal app or the desktop app, or load a preset file. Band numbers start
at 1 and are the ones `resonance status` shows.

```sh
resonance band-slope 2 24             # 12 | 24 | 48 dB per octave (shelves, low-pass, high-pass)
resonance band-scope 2 mid            # stereo | mid | side
resonance band-dyn 3 -30 -6           # dynamic EQ: threshold in dBFS, range in dB
resonance band-dyn 3 -30 -6 10 200    # … with attack and release in ms (default 5 and 150)
resonance band-dyn 3 off              # back to a normal band
resonance audition 3                  # hear only band 3 (solo)
resonance audition 3 listen           # hear only the frequency range band 3 works on
resonance audition off
```

Dynamic EQ works on peaking bands only. An audition is never saved and ends
when the band list changes.

### Presets and profiles

```sh
resonance load preset.fac         # load a .fac or EqualizerAPO .txt file and apply it
resonance import preset.txt name  # save a preset file as a profile, without applying it
resonance export my-eq.txt        # write the current EQ as an EqualizerAPO .txt file
resonance list [dir]              # list preset files (default: the preset library)
resonance meta preset.fac         # show a preset's author, description and tags
resonance autoeq "HD 600"         # download an AutoEq correction and save it as a profile

resonance save <name>             # save the current sound as a profile
resonance profile <name>          # load a profile
resonance profiles                # list profiles
resonance rename <from> <to>      # rename a profile
resonance rm-profile <name>       # delete a profile

resonance store a|b               # keep the current sound in slot A or B
resonance recall a|b              # bring a slot back
```

File paths are read relative to the folder your shell is in. `import` and
`autoeq` only save a profile; load it with `resonance profile <name>`. See
[Presets](Presets) for the formats.

### Output devices

```sh
resonance devices             # list output devices; the active one is marked
resonance output <id>         # always use this device
resonance output auto         # follow the system default again
resonance map <profile>       # load <profile> whenever the current output is used
resonance unmap               # remove that link for the current output
resonance maps                # list the links
```

`devices` prints a friendly name and, next to it, the device id. `output` takes
the id. On Windows `output` changes the system's default playback device.
`map` also loads the profile right away. See
[Configuration](Configuration#profiles--per-output-mappings).

### Volumes

```sh
resonance apps                        # applications that are playing, with their keys
resonance app <key> volume 150        # 0–400 percent, 100 is unchanged
resonance app <key> mute on|off
resonance sinks                       # output devices with their volume
resonance sink <name> volume 80
resonance sink <name> mute on|off
```

### Channels

```sh
resonance channel                 # show the channel layout and routing
resonance channel swap 0 1        # swap two channels (0 and 1 are left and right)
resonance channel clear           # back to straight routing
resonance channel band 3 FL,FR    # band 3 works on these channels only (or: all)
```

### Daemon, tray and checks

```sh
resonance daemon start|stop|restart|enable|disable|install|uninstall|status
resonance tray   start|stop|restart|enable|disable|install|uninstall|status
resonance tray config [key [value]]   # tray settings, see Configuration
resonance shutdown                    # ask the running daemon to exit
resonance verify                      # test the live audio path, see Troubleshooting
resonance completions bash|zsh|fish|elvish|powershell   # print a shell completion script
resonance --version
```

`enable` turns autostart on and starts the program now. `disable` turns
autostart off and stops it.

---

## TUI

```sh
resonance-tui
```

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/tui.png" alt="The terminal app" width="820">
</div>

The terminal app shows the EQ curve with its bands, the band table and the
effects, and it has panels for application and output volumes. It works with
the keyboard and the mouse. Press `?` for the key list.

| Key | Action |
| --- | --- |
| `Tab` | Switch panel: effects, bands, graph |
| `↑` `↓` | Move the selection |
| `←` `→` | Change the selected value (`Shift` for a larger step) |
| `Space` / `Enter` | Switch the selected effect or band on or off |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `+` / `-` | Preamp up / down by 0.5 dB |
| `p` | Power on / off |
| `l` | Load a preset file (file browser) |
| `o` | Choose the output device |
| `A` / `O` | Show or hide the Applications / Outputs volume panel |
| `s` | Settings |
| `?` | Help |
| `q` / `Ctrl+C` | Quit |

With the bands or the graph selected:

| Key | Action |
| --- | --- |
| `a` | Add a band |
| `d` / `Del` | Remove the band |
| `t` | Change the band type |
| `L` | Audition the band: off, solo, listen |
| `[` `]` | Graph: select the previous / next band |
| arrows | Graph: `↑` `↓` change gain, `←` `→` change frequency |
| mouse | Graph: left-drag moves a band, right-drag changes Q, the wheel changes gain |

More keys appear when you switch the feature on under Settings, Preferences:

| Key | Action | Feature |
| --- | --- | --- |
| `S` | Band slope 12 / 24 / 48 dB per octave | Slope |
| `M` | Band scope stereo / mid / side | Scope |
| `y` / `Y` | Switch dynamic EQ on a band / edit it | Dynamics |
| `c` | Choose the channels a band works on | Channels |
| `w` | Swap left and right | Channels |
| `D` | Output dither off / 16 / 20 / 24 bit | Dither |
| `I` | Impulse response picker (`Enter` load, `t` bypass, `x` remove) | IR |

**Settings** (`s`) has seven tabs; switch with `Tab`, the arrow keys or the
number keys `1` to `7`:

| Tab | What it is for |
| --- | --- |
| Profiles | Load (`Enter`), save (`n`), export (`e`), rename (`r`), delete (`d`) |
| Mappings | Link the current output to a profile (`m`), remove a link (`d`) |
| Devices | Choose the output device (`Enter`), link it to a profile (`m`) |
| Preferences | Show or hide the advanced features |
| Daemon | Start, stop, restart, autostart |
| Reference | Target curve, headphone measurement, squig.link browser, Auto-EQ |
| Tray | Tray settings |

---

## GUI

```sh
resonance-gui
```

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/gui-light.png" alt="The Equalize page in Simple mode, Light theme" width="820">
</div>

The desktop app has five pages and two modes. Power, preamp, the output device,
the profile menu, the mode switch and undo / redo are available on every page.
The app also shows the input and output levels, the DSP load and a clip
warning. When the sound can clip, it offers to lower the preamp for you.

The app calls the daemon the sound engine. If it is not running, the app shows
"The sound engine is not running" with a **Start the sound engine** button and
a **Start automatically at login** box.

Only one window runs at a time; starting the app again brings the open window
to the front.

### Modes

- **Simple** is what a new install starts in. It has two ways to tune:
  - **Tune for me**: choose Headphones or Speakers. For headphones, type the
    model and pick it from the list; the app downloads its measurement and sets
    the equalizer. There is also a listening test of about two minutes. If you
    already have a preset from FxSound, EqualizerAPO or AutoEq, "Import it"
    takes you to the Presets page.
  - **Tune by ear**: eight tone sliders (Rumble, Bass, Warmth, Voice, Presence,
    Clarity, Sparkle, Air) and a few starting points.
- **Advanced** shows the bands on a graph and in a table beside it (under it
  in a small window). A row of the table holds one band: its on switch, filter
  type, frequency, gain and Q. Solo, Listen, Remove and Add band are buttons
  above the table. The reference curves and Auto-EQ are here too.

### Pages

| Page | What it does |
| --- | --- |
| **Equalize** | The equalizer, in Simple or Advanced mode. |
| **Effects** | The six effects, each with an on switch and an amount, and "Reset all". Convolution and output dither appear here in Advanced mode once they are switched on in Setup. |
| **Mixer** | Master volume and mute, the output device, volume and mute for each application and each output, and in Advanced mode the channel tools (swap left and right, clear routing, per-channel EQ). |
| **Presets** | Your profiles, preset files, AutoEq and squig.link, the link between an output device and a profile, and A/B compare. |
| **Setup** | Theme, interface size, advanced features, EQ phase, sound engine and tray control, engine information. |

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/gui-nord.png" alt="The Mixer page, Nord theme" width="820">
</div>

**Presets page.** Click a profile to load it, double-click to rename it.
Right-click it, or press the "···" button at the end of its row, for Load,
Rename, Duplicate, Export and Delete. "Save as…" saves the sound as a profile
under the name you give it. Under "Import and export" you can load a preset
file (`.fac`, `.txt`, `.toml`), export a profile as `.toml`, and search
headphone measurements with "AutoEq / squig.link…". "Devices" lists the output
devices and the profile each one loads. For A/B compare, store the current
sound in B and hold `Space` to hear the other side.

<div align="center">
<img src="https://raw.githubusercontent.com/wiki/ealtun21/resonance/gui-gruvbox.png" alt="The Presets page, Gruvbox theme" width="820">
</div>

**Setup page.** Eleven themes: Ember (the default), Nocturne, Native (auto),
Native Dark, Native Light, Breeze Dark, Gruvbox, Nord, Matrix, Light and
Matugen (auto). The interface size goes from 70 % to 200 %. The advanced
features (filter slope, stereo scope, dynamic EQ, output dither, convolution,
per-channel EQ) are hidden until you switch them on here, in Advanced mode; see
[Configuration](Configuration#advanced-feature-visibility).

If you quit with unsaved changes to a profile, the app asks whether to save or
discard them.

---

## Keyboard & mouse shortcuts

These are for the desktop app. Press **F1** or **?** to see the list in the
app. On macOS use **Cmd** where the table says Ctrl.

| Action | Shortcut |
| --- | --- |
| Undo / redo | Ctrl+Z / Ctrl+Y or Ctrl+Shift+Z |
| Save the profile | Ctrl+S |
| Equalize, Effects, Mixer, Presets, Setup | Ctrl+1 … Ctrl+5 |
| Larger / smaller interface, back to 100 % | Ctrl+Plus / Ctrl+Minus / Ctrl+0 |
| Show or hide the help | F1 / ? |
| Close a dialog or menu | Esc |
| Next / previous control | Tab / Shift+Tab |

Sliders and numbers:

| Action | Shortcut |
| --- | --- |
| Change a value | Drag, or the arrow keys for one step |
| Fine step | Shift+arrows or Shift+scroll wheel |
| Ten steps | PageUp / PageDown |
| Lowest / highest value | Home / End |
| Reset a slider, type into a number | Double-click |
| Type into the focused number | Enter |

The EQ graph in Advanced mode:

| Action | Shortcut |
| --- | --- |
| Select a band | Click its node |
| Move a band (frequency and gain) | Left-drag the node |
| Change Q | Right-drag the node (up is narrower) |
| Add a peaking band | Double-click an empty spot of the graph |
| Lock the frequency / the gain of a band | Double-right-click / Shift+double-right-click the node |
| Remove the selected band | Delete or Backspace |
| Zoom the frequency axis | Scroll wheel |
| Zoom to a range | Shift+left-drag |
| Back to 20 Hz–20 kHz | Click the round arrow next to the zoomed range |
| Show or hide a curve | Click its legend entry |

The band table in Advanced mode:

| Action | Shortcut |
| --- | --- |
| Select a band | Click its row |
| Previous / next band | Up / Down or Left / Right |
| First / last band | Home / End |
| Type the frequency of the selected band | Enter or F2 |
| Remove the selected band | Delete |

The listening test: `A` and `B` play the two tunings, `S` says they sound the
same, `Left` / `Right` move between the answers and `Enter` chooses.

---

## Socket & environment

The clients reach the daemon on this machine only.

- **Linux**: a Unix socket, `$XDG_RUNTIME_DIR/resonance.sock`
- **macOS**: a Unix socket, `$TMPDIR/resonance.sock`
- **Windows**: a TCP port on `127.0.0.1`. The port number is in the file
  `resonance.port` in `%TEMP%`.

| Variable | Effect |
| --- | --- |
| `RESONANCE_SOCKET` | Use this path for the socket (or the port file on Windows). Set it for the daemon and the clients alike. |
| `RUST_LOG` | Log level of the daemon: `info` (the default), `debug`, `warn`. |
| `RESONANCE_NO_AUTOSTART` | The desktop app connects to a running daemon but starts nothing. |

Only one daemon runs at a time. A second `resonanced` exits straight away.
