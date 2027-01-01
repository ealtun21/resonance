# Installation

Resonance runs on **Linux (PipeWire)**, **macOS (Core Audio)** and **Windows
(an audio-engine plugin)**. Pick your platform below.

- [Release files](#release-files)
- [Linux](#linux)
- [macOS](#macos)
- [Windows](#windows)
- [Checking a download](#checking-a-download)
- [From source](#from-source)
- [Run at login (autostart)](#run-at-login)
- [Uninstall](#uninstall)

---

## Release files

Every [release](https://github.com/ealtun21/resonance/releases) carries these
files. `<ver>` is the version number, for example `0.12.0`.

| File | For |
| --- | --- |
| `resonance-setup.exe` | Windows 10 (version 1703 or later) and Windows 11, 64-bit. |
| `resonance-<ver>-x86_64-linux.tar.gz` | Linux, x86_64: the five programs. |
| an `.rpm` file | Linux distributions that use RPM, x86_64. |
| `PKGBUILD` | Arch Linux: the recipe for the `resonance-eq-bin` package. The install script uses it. |
| `resonance-<ver>-arm64-macos.tar.gz` | macOS on Apple silicon: `Resonance.app`. |

The archives, the RPM and the Windows installer each have a `.sha256` file next
to them. There is no release file for Intel Macs; see [macOS](#macos).

---

## Linux

### One-liner (prebuilt)

```sh
curl -fsSL https://raw.githubusercontent.com/ealtun21/resonance/master/install.sh | bash
```

The script downloads the latest release and checks its SHA-256. The release
binaries are for x86_64. What the script does next depends on the system:

- **Arch Linux and derivatives** (where `pacman` exists): it builds a pacman
  package named `resonance-eq-bin` from the release binaries and installs it.
  Nothing is compiled. Run the script as your normal user. As root, `makepkg`
  cannot be used and the script copies the plain binaries instead, as on other
  distributions.
- **Other distributions**: it copies `resonanced`, `resonance`, `resonance-tui`
  and `resonance-gui` into `/usr/local/bin` (asking for sudo if needed), or into
  `~/.local/bin` when there is no sudo. It also adds the application menu entry
  and the icon. The tray program `resonance-tray` is in the release archive but
  this path does not install it; copy it next to the other programs if you want
  the tray icon.
- **Steam Deck and other immutable systems** (SteamOS, Fedora Silverblue): the
  script sees the read-only system partition and installs into `~/.local`
  instead. No `steamos-readonly disable` is needed.

Options are environment variables for `bash`:

```sh
curl -fsSL https://raw.githubusercontent.com/ealtun21/resonance/master/install.sh | RESONANCE_VERSION=v0.12.0 bash
```

| Variable | Effect |
| --- | --- |
| `RESONANCE_VERSION=v0.12.0` | Install this release tag instead of the latest. |
| `PREFIX=~/.local` | Install under this prefix (programs go to `PREFIX/bin`). |
| `NO_PACMAN=1` | On Arch, skip pacman and copy the plain binaries. |
| `PACMAN_BUILD=1` | On Arch, download the source of the release and compile a pacman package. |
| `FROM_SOURCE=1` | Build from source instead of using the release binaries. |

### Arch Linux

The package is called **`resonance-eq`** (built from source) or
**`resonance-eq-bin`** (release binaries). The name `resonance` on the AUR
belongs to an unrelated music player; do not install that.

- The one-liner above installs `resonance-eq-bin`.
- Inside a checkout of the repository, `./install.sh` runs `makepkg -si` and
  installs `resonance-eq`. This compiles everything and runs the tests, so it
  takes a while.

```sh
git clone https://github.com/ealtun21/resonance && cd resonance
./install.sh
```

Both packages install all five programs, the application menu entry and the
systemd user unit.

### RPM

Download the `.rpm` from the release page and install it with your package
manager, for example:

```sh
sudo dnf install ./<downloaded file>.rpm
```

The package is named `resonance`. It installs all five programs, the
application menu entry and the systemd user unit, and it requires `pipewire`,
`libwayland-client`, `vulkan-loader` and `fontconfig`.

### Prebuilt release binaries

`resonance-<ver>-x86_64-linux.tar.gz` holds `resonanced`, `resonance`,
`resonance-tui`, `resonance-gui` and `resonance-tray`. The binaries are built on
Ubuntu 24.04, so they need glibc 2.39 or later. The daemon needs PipeWire. The
desktop app needs libxcb, libxkbcommon (with the X11 part), Wayland, fontconfig
and a Vulkan loader with a driver for your graphics card. The tray needs D-Bus.

### How it works (Linux)

The daemon creates a virtual output named **"Resonance EQ"** and makes it the
default output through WirePlumber. Applications play into it, the daemon
processes the sound and sends it to your real device.

---

## macOS

Needs **macOS 14.2 or later**. No extra audio driver (BlackHole, Loopback) is
needed; the daemon uses Apple's own system audio tap.

### Install

The one-liner from the Linux section also works on a Mac:

```sh
curl -fsSL https://raw.githubusercontent.com/ealtun21/resonance/master/install.sh | bash
```

- On **Apple silicon** it downloads `Resonance.app`, checks its SHA-256 and
  copies it to `/Applications` (or to `~/Applications` when it cannot use sudo
  without a password).
- On **Intel** there is no release file, so the script builds the app from
  source. That needs git, Rust and a full Xcode install.

It also links `resonance` and `resonance-tui` into `~/.local/bin` for use in a
terminal. Make sure that folder is on your `PATH`.

### Build the `.app` bundle yourself

```sh
git clone https://github.com/ealtun21/resonance && cd resonance
contrib/macos/build-app.sh
mv Resonance.app ~/Applications/
```

This needs a full Xcode install, not only the Command Line Tools, because the
desktop app compiles Metal shaders. The daemon must run from inside the app
bundle: macOS does not ask for the audio permission for a plain binary and gives
it silence instead.

### Grant Screen Recording (one-time)

macOS keeps system audio capture behind a privacy permission. Resonance does not
record the screen.

1. Open System Settings, Privacy & Security, **Screen Recording** (named
   "Screen & System Audio Recording" on macOS 15).
2. Add `Resonance.app` with **+** if it is not listed, and switch it on.
3. Open Resonance from Spotlight or Launchpad, not from a terminal. Started
   from a terminal, the permission is counted for the terminal and not for
   Resonance.

```sh
open "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
```

If the permission is missing, the daemon log says so; see
[Troubleshooting](Troubleshooting#macos).

**A new build can lose the permission.** The release app and a default
`build-app.sh` build are signed ad hoc, so macOS sees each build as a new app.
After an update, check the permission again. If you build the app yourself, run
`contrib/macos/make-signing-cert.sh` once; later builds then keep the
permission. You can also pass your own identity:

```sh
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" contrib/macos/build-app.sh
```

### File locations (macOS)

- Settings and profiles: `~/Library/Application Support/resonance/`
- Logs: `~/Library/Logs/resonance/`
- Socket: `$TMPDIR/resonance.sock`

---

## Windows

Needs **Windows 10 version 1703 or later**, 64-bit. Download
`resonance-setup.exe` from the
[releases page](https://github.com/ealtun21/resonance/releases) and run it.

**The installer is not code-signed.** Windows SmartScreen asks before it runs
the file, and an antivirus can flag a new release. See
[Checking a download](#checking-a-download) to make sure the file is the one
this project built.

The installer needs administrator rights. It offers two choices:

| Choice | Default | What it does |
| --- | --- | --- |
| Start Resonance automatically at logon | on | Starts the daemon (only the daemon, no window) each time you sign in. |
| Create a desktop shortcut | off | Adds a Resonance shortcut to the desktop. |

What the installer does:

- Copies the programs to `C:\Program Files\Resonance` and adds a **Resonance**
  entry to the Start menu. It does not add the folder to `PATH`; to use the
  command line tool, run `resonance.exe` from that folder or add the folder to
  `PATH` yourself.
- Registers the Resonance **Audio Processing Object (APO)** and attaches it to
  your playback devices. This is the part that changes the sound. It runs
  inside the Windows audio engine. There is no virtual cable and no driver.
- Sets the registry value `DisableProtectedAudioDG`, because the APO is
  unsigned and Windows would not load it otherwise.
- Restarts the Windows audio service, so sound stops for a moment during the
  install.
- Offers to launch Resonance at the end.

Things to know:

- **Keep the daemon running.** The APO only processes sound while the daemon
  `resonanced.exe` runs. If the daemon stops, sound passes through unchanged
  after about two seconds. Leave "Start Resonance automatically at logon"
  ticked, or the equalizer is off after a restart until you open Resonance.
- **Protected audio.** Some applications that play protected (DRM) audio may
  go silent while Resonance is installed.
- **New playback devices.** A device added after the install plays without
  the equalizer until it is set up. The app says so in its status bar and
  offers **Set up…**, which asks Windows for administrator rights once per
  device. See [Troubleshooting](Troubleshooting#windows).
- **Updating.** Run the new `resonance-setup.exe` over the old install. It
  closes the running Resonance programs first.

---

## Checking a download

Each archive, the RPM and the Windows installer has a `.sha256` file next to it
on the release page. Download both into the same folder and compare:

```sh
# Linux
sha256sum -c resonance-<ver>-x86_64-linux.tar.gz.sha256

# macOS
shasum -a 256 -c resonance-<ver>-arm64-macos.tar.gz.sha256
```

```powershell
# Windows (PowerShell): prints True when the file matches
(Get-FileHash resonance-setup.exe -Algorithm SHA256).Hash -eq (Get-Content resonance-setup.exe.sha256).Split()[0]
```

From version **0.12.0** these files also carry a build attestation: proof that
the file was built from this repository by its release workflow on GitHub's
runners. Check it with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify resonance-setup.exe --repo ealtun21/resonance
```

Use the name of the file you downloaded. Releases before 0.12.0 have no
attestation.

The Windows programs are not code-signed. If your antivirus flags a release,
please open an [issue](https://github.com/ealtun21/resonance/issues) with the
detection name.

---

## From source

You need Rust; `rustup` reads the required version from `rust-toolchain.toml`.

Linux packages:

```sh
# Arch / CachyOS
sudo pacman -S --needed rustup clang pkgconf pipewire dbus libxcb libxkbcommon \
    libxkbcommon-x11 wayland fontconfig freetype2 vulkan-icd-loader

# Debian / Ubuntu (24.04 or later)
sudo apt install build-essential clang pkg-config libpipewire-0.3-dev libspa-0.2-dev \
    libdbus-1-dev libfontconfig1-dev libfreetype-dev libxcb1-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-client0 libvulkan1
```

The [README](https://github.com/ealtun21/resonance#building-from-source) lists
the packages for Fedora and the notes for macOS and Windows.

```sh
git clone https://github.com/ealtun21/resonance && cd resonance
cargo build --release --locked --all
```

The programs land in `target/release/`: `resonanced`, `resonance`,
`resonance-tui`, `resonance-gui` and `resonance-tray`. `./install.sh` inside the
checkout builds and installs in one step (a pacman package on Arch, the app
bundle on macOS, a plain install elsewhere).

---

## Run at login

The daemon has to run for the sound to be processed. To start it now and at
every login:

```sh
resonance daemon enable
```

`resonance daemon disable` turns autostart off and stops the daemon. The other
verbs are `start`, `stop`, `restart`, `status`, `install` and `uninstall`. The
desktop app (Setup page: Start, Restart, Stop and "Autostart at login") and the
terminal app (Settings, Daemon) control it too.

How it is done on each system:

- **Linux**: a `systemd --user` unit, `resonanced.service`. Where
  `systemctl --user` is not available, an autostart entry
  (`~/.config/autostart/resonanced.desktop`) is used instead and the daemon is
  started directly.
- **macOS**: a LaunchAgent,
  `~/Library/LaunchAgents/com.ealtun21.resonanced.plist`.
- **Windows**: a value named `Resonance` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. This is the same entry
  the installer's "Start Resonance automatically at logon" choice creates.

---

## Uninstall

| Installed with | Remove with |
| --- | --- |
| The one-liner on Arch | `sudo pacman -R resonance-eq-bin` |
| A checkout on Arch | `sudo pacman -R resonance-eq` |
| The RPM | `sudo dnf remove resonance` |
| The one-liner on other Linux systems | `resonance daemon uninstall`, then delete `resonanced`, `resonance`, `resonance-tui` and `resonance-gui` from the folder they were installed into. |
| macOS | `resonance daemon uninstall`, then delete `Resonance.app`. |
| Windows | Settings, Apps, Resonance, Uninstall (or "Uninstall Resonance" in the Start menu). |

The Windows uninstaller detaches the APO, restores the audio settings it
changed and removes the autostart entries. On every platform your profiles and
settings stay where they are; see
[Configuration](Configuration#file-locations) for the folders.
