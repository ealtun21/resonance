# Development helpers

## testd: a test daemon that cannot touch your audio

`testd` runs the daemon built from this tree inside a podman container with its own D-Bus,
PipeWire and WirePlumber, no network and no real sound devices. A client on the host connects to it
through the socket in the session's runtime directory. The daemon you use every day is not involved.

The container sees two fake outputs, `Speakers` (default) and `Headphones`, and two applications
playing quiet noise, `Test Music` and `Test Browser`.

| Command | What it does |
|---------|--------------|
| `testd build` | build the daemon, the CLI and the container image |
| `testd start [--surround]` | start the session's container; `--surround` adds a 6-channel `Surround` output |
| `testd seed [--reset]` | save a known set of profiles and a device mapping; `--reset` empties the config first |
| `testd cli <args>` | run `resonance` against this daemon (`daemon`, `tray` and `verify` are refused) |
| `testd status` | container, daemon, outputs, applications and the container's PipeWire nodes |
| `testd logs [lines]` | daemon log |
| `testd stop` | stop and remove the container |

With `contrib/dev/ui` present, run `ui start` first: `testd` uses that session's directories, and a
program started with `ui run` finds the daemon by itself. Without it, set `XDG_RUNTIME_DIR` (a
short path), `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` to private directories.
`UI_SESSION` names the session (default `main`); several can run at once.

`TESTD_CARGO` replaces `cargo` in `testd build`. Test files (presets, an impulse response, a
measurement curve) are copied from `fixtures/` into `$XDG_DATA_HOME/testd-files`, which has the
same path inside and outside the container, so the daemon can open them.

Known gaps:

- Output volume and mute have no effect: the fake outputs have no hardware volume control.
- The CLI cannot edit a band's frequency, gain or Q, or switch an effect on.

Cleaning up: `testd stop` for each session (`podman ps -a --filter name=rsn-testd` lists them), then
`ui stop`. `podman rmi resonance-gui-test` removes the image; the next `testd build` recreates it
with current packages.
