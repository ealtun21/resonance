# Resonance GUI on GPUI: design

**Date:** 2026-12-30
**Scope:** `crates/resonance-gui`, the test tooling in `contrib/dev` and the packaging dependency
lists. No daemon, DSP or IPC protocol changes. TUI, CLI and tray are untouched.

## Goal

Replace the egui GUI with one built on GPUI (`gpui` 0.3.0), keeping the binary name
`resonance-gui`. The look and page structure follow the "Resonance Overhaul" mockup. Every feature
of the egui GUI stays reachable unless it is listed under "Dropped on purpose".

## Decisions

| Topic | Decision |
|---|---|
| Framework | `gpui = "=0.3.0"` and `gpui_platform = "=0.3.0"` from crates.io. No component library: the widget kit lives in `src/kit`. |
| Layout | Left rail with five pages: Equalize, Effects, Mixer, Presets, Setup. Top bar and status bar are always visible. |
| Modes | Simple and Advanced, switched in the top bar and remembered. Advanced is the full tool. Simple shows "Tune for me" and "Tune by ear". |
| Window frame | The top bar is the title bar: drag to move, double-click to maximise. Linux draws its own minimise, maximise and close buttons; macOS keeps the native buttons at the left; Windows keeps the native caption area. |
| Window size | Default 1400x900, minimum 720x480 (the egui GUI allowed 360x420). Pages reflow to one column when narrow. Size and maximised state are remembered. |
| Interface size | Ctrl with plus, minus or 0 scales the whole interface from 70 % to 200 %, remembered. Every length comes from the theme tokens, which are multiplied once; the 1 px border stays 1 px. |
| Icons and fonts | Phosphor icons (MIT) as embedded SVG, tinted with the text colour. Inter for text, JetBrains Mono for numbers, both embedded. No emoji, no icon font. |
| Themes | Nocturne (default), Native (auto, dark, light), Breeze Dark, Gruvbox, Nord, Matrix, Light, Matugen (auto, reloads when its file changes). |
| Settings | `<config_dir>/gui.toml`. On first run the old eframe store `<data_dir>/resonance/app.ron` is imported (theme, reference state with the per-profile measurements, feature switches, mode) and left in place. |
| Undo | One step per gesture, from press to release. Quick repeats on the same control within 400 ms are one step. A gesture that ends where it began leaves no step. The status bar says what was undone. The history ends when the daemon goes away. |
| Undo across a profile load | Undo may step back past a load, which rescues unsaved work. The earlier profile's name and unsaved mark come back with its sound, so a save writes the file the sound belongs to. |
| Drags | A value is computed from the value at the start of the gesture plus the total pointer travel, never from the polled value plus a per-frame delta. |
| Scroll wheel | The wheel scrolls the page. Over a slider or number it changes the value only when that control was clicked or tabbed to, or when the page has nothing to scroll. |
| Response curve | Drawn from the real filter cascade, so 24 and 48 dB/oct bands look right. |
| Profile preview and recent activity | The GUI reads profile `.toml` files from the config folder directly, read-only, for previews, row details and the differences from the saved profile. |
| Unsaved state | Derived from the difference between the running sound and the saved profile, so it survives a restart of the GUI. After such a restart the first save asks before it overwrites, because the daemon's profile name may be stale. |
| Tone layer (Simple, "Tune by ear") | Eight named sliders, 1 dB steps, ±8 dB. Each owns one EQ band recognised by its exact frequency, type and Q. Other bands, for example an Auto-EQ correction, are left alone. |
| Listening test | Eight rounds of A against B on the tone layer. The whole test is one undo step and can be discarded. |
| Lost connection | For three seconds the window says "Reconnecting" and takes no edits; after that the page area shows the start card. |

## Dropped on purpose

- Arrange mode, hidden panes, the card layout and the wide/narrow split: pages replace them.
- The Loudness card: the effect is no longer in the DSP.
- The tinted native title bar on Windows: GPUI does not expose it.

## Frame

- **Top bar:** brand, power, preamp (slider and field), output picker (pin a device or follow the
  system), Simple | Advanced, undo, redo, profile switcher (current profile, unsaved mark, saved
  profiles, "Save current…"), window buttons.
- **Rail:** Equalize, Effects, Mixer, Presets at the top; Help and Setup at the bottom.
- **Status bar:** backend and sample rate, channel count, input and output level, DSP load, clip
  mark, the "adv:" hint for features that are active but hidden, and at the right the connection
  state or the latest message.
- **Dialogs:** one modal layer owned by the frame. Escape closes the top dialog, keyboard focus
  stays inside it, and a question that destroys something has no Enter default.
- **Shortcuts:** Ctrl/Cmd+Z undo, Ctrl/Cmd+Y and Ctrl/Cmd+Shift+Z redo, Ctrl/Cmd+S save,
  Ctrl/Cmd+1..5 pages, Ctrl with plus, minus or 0 interface size, F1 and `?` help, Escape close.
  Editing keys go to a focused text field first.

## Pages

- **Equalize, Advanced:** graph card with band count, phase mode and the reference controls; the
  graph (drag nodes, right-drag for Q, double-click to add, wheel and box zoom, spectrum, legend
  with per-channel curves); the editor row of the selected band; the band strip.
- **Equalize, Simple:** "Tune for me" (pick headphones by name, fetch the measurement, Auto-EQ to
  the target, listening test) and "Tune by ear" (tone sliders and starting points).
- **Effects:** Fidelity, Ambience, Surround, Dynamic Boost, Bass, Crossfeed, Output dither,
  Convolution; "Reset all" and A / B in the header.
- **Mixer:** master row, applications, outputs, channels (swap, clear routing, per-channel EQ).
- **Presets:** profiles (filter, save, load, rename, duplicate, export as `.toml`, delete), import
  (preset files, APO `.txt`, squig.link, profile `.toml`), preview, A / B slots, recent activity,
  device to profile mapping.
- **Setup:** appearance, interface size, EQ phase, advanced features, daemon and tray, engine info.

## Code layout

```
crates/resonance-gui/src/
  main.rs      arguments, env hooks, single instance, daemon and tray start, window
  app.rs       the handle pages use: model, meters, session, theme, dialogs
  shell.rs     root view: top bar, rail, page switch, status bar, dialog layer, shortcuts
  model/       state without widgets: daemon snapshot, worker thread, undo, settings, profiles,
               reference and Auto-EQ jobs, tone layer, service and tray control
  theme/       palettes, ramps, tokens, native accent, matugen
  kit/         widgets
  pages/       equalize/, effects/, mixer.rs, presets.rs, setup.rs
  dialogs/     file browser, squig.link browser, manage targets, customize, confirm, help
  curve.rs     response and axis maths
```

- **Model** is one GPUI entity. Views observe it and call `send` (no undo) or `edit` (undo and
  unsaved mark). Views never talk to the worker.
- **Meters** (levels, load, spectrum, clip) are a second entity updated on every poll (33 ms). A
  view that shows them keeps the text it last drew and asks for a redraw only when it changes, so a
  poll does not redraw the pages.
- **Worker:** a plain thread that owns the socket: state every 33 ms, profiles and mappings every
  second, reconnect every 500 ms. The snapshot is compared with the last one, meters aside, and the
  model notifies only on a change. The last commands are flushed before the app quits.
- **Env hooks for development:** `RESONANCE_WINDOW_SIZE`, `RESONANCE_PAGE`, `RESONANCE_MODE`,
  `RESONANCE_THEME`, `RESONANCE_OPEN`, `RESONANCE_DEMO`, `RESONANCE_NO_AUTOSTART`,
  `RESONANCE_SOCKET`.

## Testing

- Unit tests for the model (undo grouping, optimistic values, tone layer, differences, settings
  import, theme ramps, curve maths) and GPUI tests for the kit, the frame and the pages.
- Hands-on checks through `contrib/dev/ui`, a private headless compositor that can take
  screenshots, click, drag, scroll, type and record video, against a real daemon that runs in a
  container with its own PipeWire (`contrib/dev/testd`). The app under test has its own runtime,
  config, data and home folders.
- Not exercised: output volume and mute on real hardware (the container's virtual outputs reset
  them), and the Windows and macOS builds.
