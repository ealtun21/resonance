# Presets & ecosystem

Resonance reads presets from other equalizers and keeps your own sound as
**profiles**.

- A **preset file** is a file from another tool: FxSound, EqualizerAPO, REW,
  AutoEq.
- A **profile** is a sound saved inside Resonance under a name.

## Supported formats

| Format | Extension | Notes |
| --- | --- | --- |
| FxSound preset | `.fac` | The effect knobs (Fidelity, Ambience, Surround, Dynamic Boost, Bass) and the equalizer bands. The bands become peaking bands with Q 1.41. |
| EqualizerAPO config | `.txt` | `Preamp`, `Filter` lines (`Filter 1: ON PK Fc 1000 Hz Gain -3 dB Q 1.41`), `GraphicEQ`, `Channel` and `Convolution`. `Include` lines are ignored. |
| REW correction export | `.txt` | Read as EqualizerAPO `Filter` lines. |
| AutoEq correction | `.txt` | EqualizerAPO syntax. `resonance autoeq` downloads one for you. |
| Resonance profile | `.toml` | A profile exported from Resonance. Carries everything a profile holds. |

A `GraphicEQ` line is turned into a set of parametric bands that follow the
same curve. A `Convolution` line loads the named impulse response; a relative
path is looked up next to the preset file.

## Loading, importing, exporting

```sh
resonance load preset.fac         # apply a .fac or .txt file now
resonance import preset.txt name  # save it as a profile, do not apply it
resonance import night.toml       # also takes a profile .toml
resonance export my-eq.txt        # write the current EQ as an EqualizerAPO .txt
```

`load` reads `.fac` and `.txt` files. For a `.toml` profile use `import`, then
`resonance profile <name>`. Without a name, `import` uses the file name.

`export` writes the preamp, the bands (`PK`, `LS`, `HS`, `LPQ`, `HPQ`, `BP`,
`NO`, `AP`), the channels a band is limited to, and the impulse response if one
is loaded. Frequencies are written in whole Hz. The effects, filter slopes,
mid/side scope, dynamic EQ, dither and the phase mode are not part of the
EqualizerAPO format and are left out; export a profile as `.toml` from the
desktop app or the terminal app to keep those.

In the desktop app loading, importing and the `.toml` export are on the
Presets page; in the terminal app press `l` to load a file and `s` for the
profile list.

## AutoEq

```sh
resonance autoeq "HD 600"
```

This looks the headphone up in the [AutoEq](https://github.com/jaakkopasanen/AutoEq)
project on GitHub, downloads its parametric correction, keeps the file in your
preset library and saves it as a profile. When several measurements match, it
prefers oratory1990, then crinacle, then Rtings. The profile is not applied;
load it with `resonance profile <name>` (the command prints the name).

It needs an internet connection.

## squig.link + reference measurements

In the desktop app (Advanced mode) and the terminal app (Settings, Reference)
you can:

- overlay a **target curve** on the graph: Diffuse Field, Harman, PEQdB, or one
  you added;
- load a headphone or IEM **measurement** from **squig.link** or from a file;
- shade the **listener-preference bounds** around the target;
- run **Auto-EQ**, which fits the bands so the measurement matches the target;
- **Customize** the target with tilt, bass, ear gain and treble.

In Simple mode the desktop app does these steps for you when you pick your
headphone model.

Your own curve files (`.txt` or `.csv`) go into the `curves` folder listed
under [library locations](#preset-library-locations).

See [Effects & DSP](Effects) for how the bands are applied.

## Profiles

A profile holds the preamp, the power state, the equalizer bands (with their
slope, scope, dynamic EQ and channels), the six effects, the dither setting,
the impulse response and the phase mode. The desktop app also remembers which
headphone measurement was loaded with each profile.

```sh
resonance save night              # save the current sound
resonance profile night           # load it
resonance profiles                # list
resonance rename night evening
resonance rm-profile evening
```

Profiles are `.toml` files in the `profiles` folder of the settings folder; see
[Configuration](Configuration#file-locations). A profile can be linked to an
output device so it loads when that device is used; see
[Configuration](Configuration#profiles--per-output-mappings).

## Preset metadata (sidecar)

A preset file can have a small file next to it with an author, a description
and tags. It is named after the whole preset file name plus `.toml`: for
`Rock.fac` it is `Rock.fac.toml`.

```sh
resonance meta Rock.fac                                   # show
resonance meta Rock.fac --author "Me" --desc "Loud" --tag rock --tag live
resonance meta Rock.fac --clear                           # remove the sidecar
```

`resonance list` shows the metadata, and the file browser of the terminal app
previews it. `meta` works without the daemon.

## Preset library locations

`resonance list` and the file browsers look for `.fac` and `.txt` files in
these folders. A file in your own folder wins over a system file with the same
name.

| | Your own presets | System-wide presets |
| --- | --- | --- |
| Linux | `~/.local/share/resonance/presets/` | `/usr/local/share/resonance/presets/`, `/usr/share/resonance/presets/` |
| macOS | `~/Library/Application Support/resonance/presets/` | `/Library/Application Support/resonance/presets/`, `/usr/local/share/resonance/presets/` |
| Windows | `%LOCALAPPDATA%\resonance\presets\` | `%ProgramData%\resonance\presets\` |

Your own curve files live next to it in `resonance/curves/`. If
`XDG_DATA_HOME` or `XDG_DATA_DIRS` are set, they are used instead on every
platform.
