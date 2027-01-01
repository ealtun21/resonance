![Resonance, a system-wide equalizer for Linux, macOS and Windows](docs/media/banner.png)

Resonance is an equalizer for everything your computer plays, on Linux, macOS
and Windows. It runs in the background, puts a parametric equalizer and a set of
effects between your applications and your speakers or headphones, and you
control it from a desktop app, a terminal UI or the command line.

[![CI](https://github.com/ealtun21/resonance/actions/workflows/ci.yml/badge.svg)](https://github.com/ealtun21/resonance/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/ealtun21/resonance?sort=semver&label=release&color=555)](https://github.com/ealtun21/resonance/releases)

![The Equalize page in Advanced mode, with a headphone measurement and a target curve on the graph](docs/media/gui-reference.png)

More pictures are on the [project page](https://ealtun21.github.io/resonance/).
The [wiki](https://github.com/ealtun21/resonance/wiki) is the manual, and the
[roadmap](docs/ROADMAP.md) lists what is planned.

## Install

There is no virtual cable and no kernel driver to install. The
[installation page](https://github.com/ealtun21/resonance/wiki/Installation)
has every option.

### Linux

```sh
curl -fsSL https://raw.githubusercontent.com/ealtun21/resonance/master/install.sh | bash
```

Needs PipeWire; prebuilt for x86_64 with glibc 2.39 or later. The
[script](install.sh) downloads the latest release, checks its SHA-256 and
installs the daemon and the clients. On Arch it builds a pacman package from
those binaries, `resonance-eq-bin`. Elsewhere they go to `/usr/local/bin`, or to
`~/.local/bin` without sudo and on immutable systems such as SteamOS and Fedora
Silverblue. An RPM is attached to each
[release](https://github.com/ealtun21/resonance/releases).

### macOS

Needs macOS 14.2 or later. The command above also works on a Mac: on Apple
silicon it downloads `Resonance.app`, on Intel it builds it, which needs Xcode
and Rust. Or build it from a checkout:

```sh
git clone https://github.com/ealtun21/resonance && cd resonance
contrib/macos/build-app.sh && mv Resonance.app ~/Applications/
```

Then allow Resonance under System Settings, Privacy & Security, Screen
Recording, and open it from Spotlight or Launchpad, not from a terminal. macOS
keeps system audio capture behind that permission; Resonance does not record
the screen.

### Windows

Needs Windows 10 version 1703 or later. Download `resonance-setup.exe` from the
latest [release](https://github.com/ealtun21/resonance/releases) and run it. It
attaches an Audio Processing Object to your playback device. The object is
unsigned, so the installer sets the `DisableProtectedAudioDG` registry value to
let it load, and some applications that play protected audio may go silent
while it is installed. Uninstalling restores the audio settings.

### Checking a download

The archives, the RPM and the Windows installer each have a `.sha256` file next
to them on the release page. From version 0.12.0 they also carry a build
attestation: proof that the file was built from this repository by its release
workflow on GitHub's runners. Check it with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify resonance-setup.exe --repo ealtun21/resonance
```

The Windows programs are not code-signed. SmartScreen asks before it runs the
installer, and an antivirus can flag a new release until it has seen the file
often enough. If yours does, please open an
[issue](https://github.com/ealtun21/resonance/issues) with the detection name.

## First steps

1. Open Resonance from your application menu, or run `resonance-gui`. If the
   window says the sound engine is not running, press Start the sound engine
   and tick the box to start it at login.
2. In Simple mode, type your headphone model and pick it from the list. For
   speakers, or a model that is not listed, use the tone sliders or the
   listening test.
3. Save the result as a profile on the Presets page and tie it to the output
   device, so it comes back whenever you use that device.

## What it can do

### Desktop app

Simple mode tunes the sound for your headphone model, by ear with eight tone
sliders, or with a listening test of about two minutes. Advanced mode hands you
the bands on a graph: double-click to add one, drag it for frequency and gain,
right-drag for Q. There are eleven themes.

### Equalizer

Parametric, with as many bands as you add and fourteen filter types. Slopes of
12, 24 or 48 dB per octave, mid/side and per-channel bands, and bands that
follow the level of the music. Minimum phase, or linear phase at about 176 ms of
latency at 48 kHz. More than two channels work on Linux; macOS and Windows are
stereo.

### Effects

Fidelity, Ambience, Surround, Dynamic Boost and Bass, tuned to match FxSound so
that its presets sound the same here. Headphone crossfeed, convolution with a
WAV impulse response, and output dither.

### Mixer

Volume and mute for each application and each output device, in step with the
system mixer.

### Presets and profiles

A profile holds the equalizer, the effects and the preamp. Compare two in the A
and B slots, and tie one to an output device so that it loads when that device
becomes active.

### Reference curves and Auto-EQ

Load a headphone measurement from squig.link or from a file, choose a target
(Diffuse Field, Harman, PEQdB or your own), and Auto-EQ fits the bands to it.
`resonance autoeq "HD 600"` downloads a ready-made correction from the AutoEq
project instead.

### Terminal UI and command line

`resonance-tui` has the curve, the bands, the effects and the volumes, with
mouse and keyboard. `resonance` does one thing per command:

```sh
resonance status                  # power, profile, effects, bands and levels
resonance load preset.fac         # load an FxSound .fac or EqualizerAPO .txt
resonance set fidelity 70         # set an effect, 0 to 100
resonance preamp -3.5             # preamp gain in dB
resonance save night              # keep the current sound as a profile
resonance map night               # load that profile whenever this output is active
```

<table>
<tr>
<td width="56%"><img src="docs/media/tui.png" alt="The terminal UI: response curve, spectrum, band table, effects and volumes"></td>
<td width="44%"><img src="docs/media/cli.png" alt="Output of resonance status"></td>
</tr>
</table>

### Tray

`resonance-tray` is optional and a separate program. It switches the power,
picks a recent preset, opens the UI you chose, and starts or stops the daemon.

## Preset formats

Resonance reads FxSound `.fac` and EqualizerAPO `.txt`, including the filter
lines that Room EQ Wizard exports. It writes EqualizerAPO `.txt`.

## Documentation

The wiki covers [usage](https://github.com/ealtun21/resonance/wiki/Usage),
[presets](https://github.com/ealtun21/resonance/wiki/Presets),
[effects and DSP](https://github.com/ealtun21/resonance/wiki/Effects),
[configuration](https://github.com/ealtun21/resonance/wiki/Configuration),
[troubleshooting](https://github.com/ealtun21/resonance/wiki/Troubleshooting)
and the [architecture](https://github.com/ealtun21/resonance/wiki/Architecture).
The [roadmap](docs/ROADMAP.md) lists what is planned.

## Building from source

Rust 1.100; rustup picks the version up from `rust-toolchain.toml`. Linux
packages:

```sh
# Arch / CachyOS
sudo pacman -S --needed rustup clang pkgconf pipewire dbus libxcb libxkbcommon \
    libxkbcommon-x11 wayland fontconfig freetype2 vulkan-icd-loader

# Debian / Ubuntu (24.04 or later)
sudo apt install build-essential clang pkg-config libpipewire-0.3-dev libspa-0.2-dev \
    libdbus-1-dev libfontconfig1-dev libfreetype-dev libxcb1-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-client0 libvulkan1

# Fedora
sudo dnf install gcc clang pkgconf-pkg-config pipewire-devel dbus-devel fontconfig-devel \
    freetype-devel libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel \
    libwayland-client vulkan-loader
```

The desktop app also needs a Vulkan driver at run time (for example
`vulkan-radeon`, `vulkan-intel` or `nvidia-utils` on Arch, `mesa-vulkan-drivers`
on Debian, Ubuntu and Fedora).

macOS needs a full Xcode install (the Metal shader compiler is not in the Command
Line Tools). Windows needs the MSVC build tools and a Windows 10/11 SDK; the
desktop app runs on Windows 10 1703 or later with a DirectX 10.1 capable GPU.

```sh
cargo build --release --all       # -> target/release/{resonanced,resonance,resonance-tui,resonance-gui}
```

Inside a checkout, `./install.sh` builds and installs in one go; on Arch that
makes the `resonance-eq` package. Issues and pull requests are welcome: run
`make check` (rustfmt, clippy and the tests) before a commit, and write commits
as [Conventional Commits](https://www.conventionalcommits.org/).

## License

[GPL-3.0-or-later](LICENSE).

The desktop app is built with [GPUI](https://github.com/zed-industries/gpui)
(Apache-2.0) and embeds the Inter and JetBrains Mono fonts (SIL OFL 1.1) and
[Phosphor](https://phosphoricons.com) icons (MIT). Their licence files sit next to
the assets in `crates/resonance-gui/assets/`.
