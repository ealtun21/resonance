//! The Setup page: appearance, the sound engine, the tray, what runs, and which advanced
//! features show. Short sections in columns, without boxes; the page scrolls as one.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, DispatchPhase, Div, Entity, FocusHandle,
    Focusable, IntoElement, MouseMoveEvent, Pixels, Point, Render, SharedString, Stateful,
    Subscription, Window, anchored, canvas, deferred, div, point, prelude::*,
};
use resonance_ipc::tray::{LeftClick, RECENT_MAX};
use resonance_ipc::{DaemonState, service};

use super::{Columns, WidthClass, WindowClass, columns_that_fit};
use crate::app::AppHandle;
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Button, Checkbox, IconButton, Link, NumberField, Pill, ScrollArea, SectionHead, Select,
    Toggle, ValueRange,
};
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::{self, AdvancedFeature};
use crate::model::prefs::{Page, Prefs, UiMode, Zoom, ZoomStep};
use crate::model::profiles::Phase;
use crate::model::service::{
    ServiceAction, ServiceFailure, ServiceManager, ServiceSnapshot, Watch,
};
use crate::theme::{self, ActiveTheme, ControlSize, TextRole, TextStyleExt, Theme, Tokens};

const WIKI: &str = "https://github.com/ealtun21/resonance/wiki";
const ROADMAP: &str = "https://github.com/ealtun21/resonance/blob/master/docs/ROADMAP.md";
/// The DSP load changes with every meter frame, and each new figure redraws the window.
const LOAD_INTERVAL: Duration = Duration::from_secs(1);
const POLL: &str = "Check for changes every (seconds)";
const NO_PHASE: &str = "Start the sound engine to change the EQ phase mode.";

/// How many columns the sections stand in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Appearance, sound engine, tray, about, advanced features.
    One,
    /// Appearance, sound engine, advanced features | tray, about.
    Two,
    /// Appearance, advanced features | sound engine, about | tray.
    Three,
}

impl Layout {
    fn of(window: &Window, cx: &App) -> Self {
        let most = match WindowClass::of(window, cx).width {
            WidthClass::Compact | WidthClass::Regular => 2,
            WidthClass::Wide => 3,
        };
        match columns_that_fit(window, cx, most) {
            1 => Self::One,
            2 => Self::Two,
            _ => Self::Three,
        }
    }
}

const FEATURES: [(AdvancedFeature, &str); 5] = [
    (
        AdvancedFeature::Slope,
        "Filter slope column (12/24/48 dB/oct)",
    ),
    (AdvancedFeature::Scope, "Stereo scope column (Mid/Side)"),
    (
        AdvancedFeature::Dynamics,
        "Dynamic EQ column (level-driven bands)",
    ),
    (AdvancedFeature::Dither, "Output dither section"),
    (
        AdvancedFeature::Convolution,
        "Convolution section (WAV impulse response)",
    ),
];

const fn feature_flag(prefs: &mut Prefs, feature: AdvancedFeature) -> &mut bool {
    match feature {
        AdvancedFeature::Slope => &mut prefs.show_slope,
        AdvancedFeature::Scope => &mut prefs.show_scope,
        AdvancedFeature::Dynamics => &mut prefs.show_dynamics,
        AdvancedFeature::Dither => &mut prefs.show_dither,
        AdvancedFeature::Convolution => &mut prefs.show_ir,
        AdvancedFeature::Channels => &mut prefs.per_channel_eq,
    }
}

/// The added delay linear phase has now, or would have once switched on.
fn linear_latency_ms(state: &DaemonState) -> f64 {
    let rate = state.sample_rate.max(1.0);
    let frames = if state.phase_mode_linear && state.eq_fir_latency_frames > 0 {
        state.eq_fir_latency_frames
    } else {
        resonance_dsp::convolution::BLOCK + resonance_dsp::linphase::grid_len(rate) / 2
    };
    format::frames_to_ms(frames, rate)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lamp {
    On,
    Off,
    Busy,
}

/// The daemon's status line.
fn daemon_line(
    service: Option<&ServiceSnapshot>,
    connected: bool,
    busy: Option<ServiceAction>,
) -> (Lamp, String) {
    match busy.filter(|action| !action.is_tray()) {
        Some(ServiceAction::Start) => return (Lamp::Busy, "Daemon starting…".into()),
        Some(_) => return (Lamp::Busy, "Daemon working…".into()),
        None => {}
    }
    let status = service.and_then(|s| match s.daemon {
        ServiceManager::Available(status) => Some(status),
        ServiceManager::Missing => None,
    });
    let running = connected || status.is_some_and(|s| s.active);
    let lamp = if running { Lamp::On } else { Lamp::Off };
    let word = if running { "running" } else { "stopped" };
    let text = match status {
        Some(s) => {
            let autostart = if s.enabled { "on" } else { "off" };
            format!("Daemon {word} · autostart {autostart}")
        }
        None => format!("Daemon {word}"),
    };
    (lamp, text)
}

/// DSP load, drawn from its own copy: reading the meters in a draw redraws the window on every frame.
struct Load {
    app: AppHandle,
    shown: String,
    updated: Option<Instant>,
}

impl Render for Load {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.app.model(cx).state().is_some();
        let text = if connected {
            self.shown.clone()
        } else {
            "—".into()
        };
        div()
            .text_spec(cx.theme().role(TextRole::MonoControl))
            .child(text)
    }
}

/// The size button clicked last. Everything moves with the size, so the buttons float with
/// this one under the pointer until the pointer leaves them: the next click then lands too.
struct Held {
    step: ZoomStep,
    at: Point<Pixels>,
    /// A key puts the buttons back: Escape, or Ctrl+Plus, which needs no pointer.
    _keys: Subscription,
}

pub(crate) struct Setup {
    app: AppHandle,
    held: Option<Held>,
    focus: FocusHandle,
    load: Entity<Load>,
}

impl Setup {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(
            Changes::PREFS | Changes::SERVICE | Changes::STATE | Changes::CONNECTION,
            cx,
        );
        // tray.toml can be changed by others: read it again each time the page is opened.
        let mut shown = app.read(cx).page() == Page::Setup;
        if shown {
            app.update(cx, |s| s.model.watch_services(Watch::On));
        }
        app.subscribe_in(window, cx, move |this, changes, _, cx| {
            if changes.contains(Changes::PREFS) {
                let now = this.app.read(cx).page() == Page::Setup;
                if now != shown {
                    this.app.update(cx, |s| {
                        if now {
                            s.model.reload_tray();
                            s.model.watch_services(Watch::On);
                        } else {
                            s.model.watch_services(Watch::Off);
                        }
                    });
                }
                shown = now;
            }
        })
        .detach();
        let load = cx.new(|cx| {
            cx.observe(app.meters(), |this: &mut Load, meters, cx| {
                if this.updated.is_some_and(|at| at.elapsed() < LOAD_INTERVAL) {
                    return;
                }
                this.updated = Some(Instant::now());
                let load = meters.read(cx).frame.meters.dsp_load;
                let text = format::load(load).trim_start().to_owned();
                if text != this.shown {
                    this.shown = text;
                    cx.notify();
                }
            })
            .detach();
            Load {
                app: app.clone(),
                shown: String::new(),
                updated: None,
            }
        });
        Self {
            app,
            held: None,
            focus: cx.focus_handle(),
            load,
        }
    }

    fn appearance(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let current = theme::current(cx);
        let pills = Theme::ALL.into_iter().map(|choice| {
            let app = self.app.clone();
            let label = choice.label();
            div()
                .debug_selector(move || format!("theme-{label}"))
                .child(
                    Pill::new(label, label, choice == current)
                        .swatch(choice.swatch())
                        .on_change(move |_, _, cx| {
                            app.update(cx, |s| {
                                s.model.update_prefs(|p| label.clone_into(&mut p.theme));
                            });
                        }),
                )
        });
        part("Appearance", "setup-appearance", cx)
            // Above the themes: they wrap differently at another size and would push it away.
            .child(self.zoom(cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(t.space.s8)
                    .pt(t.space.s4)
                    .children(pills),
            )
            .children(theme::problem(cx).map(|problem| {
                div()
                    .debug_selector(|| "theme-problem".into())
                    .flex()
                    .gap(t.space.s8)
                    .pt(t.space.s12)
                    .child(icon(Icon::Warning).size(t.size.icon_md).color(t.warn))
                    .child(note(problem, cx).min_w_0().text_color(t.text))
            }))
            .child(
                note(
                    "Native follows your desktop's accent and light/dark mode; Matugen \
                     live-reloads from a matugen / pywal colors file.",
                    cx,
                )
                .pt(t.space.s12),
            )
    }

    fn zoom(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let buttons = self.zoom_buttons(cx);
        kit::FormRow::new("Interface size").child(match &self.held {
            None => buttons.into_any_element(),
            Some(held) => {
                let half = t.size.icon_button / 2.0;
                // From the right edge of the card to the middle of the button.
                let from_right = t.space.s10
                    + match held.step {
                        ZoomStep::In | ZoomStep::Reset => half,
                        ZoomStep::Out => half * 3.0 + zoom_value_w(t) + t.space.s8 * 2.0,
                    };
                let corner = held.at + point(from_right, -(t.height.input / 2.0 + t.space.s6));
                let page = cx.weak_entity();
                let card = div()
                    .debug_selector(|| "zoom-held".into())
                    .relative()
                    .occlude()
                    .px(t.space.s10)
                    .py(t.space.s6)
                    .bg(t.popover)
                    .rounded(t.radius.control)
                    .shadow(t.shadow_popover())
                    .child(buttons)
                    // Over the padding, or the buttons would sit beside the pointer by its width.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(t.radius.control)
                            .border(t.size.border)
                            .border_color(t.border_strong),
                    )
                    .child(on_leave(move |cx| {
                        let _closed = page.update(cx, Self::put_back);
                    }))
                    .on_mouse_down_out(cx.listener(|page, _, _, cx| page.put_back(cx)));
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .position(corner)
                        .child(card),
                )
                .into_any_element()
            }
        })
    }

    fn put_back(&mut self, cx: &mut Context<Self>) {
        self.held = None;
        cx.notify();
    }

    fn zoom_buttons(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let zoom = self.app.model(cx).prefs().zoom;
        let mark = |mark: &'static str| div().debug_selector(move || mark.into());
        div()
            .flex()
            .items_center()
            .gap(t.space.s8)
            .h(t.height.input)
            // First: the right edge stays put, so the steps next to it move the least.
            .child(
                mark("zoom-reset").child(
                    Button::new("zoom-reset", "Reset")
                        .when(zoom == Zoom::default(), Button::disabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |s| s.zoom(ZoomStep::Reset));
                            this.put_back(cx);
                        })),
                ),
            )
            .child(mark("zoom-out").child(self.zoom_button("zoom-out", ZoomStep::Out, cx)))
            .child(
                div()
                    .flex_none()
                    .w(zoom_value_w(t))
                    .text_center()
                    .text_spec(t.role(TextRole::MonoControl))
                    .child(format!("{} %", zoom.percent())),
            )
            .child(mark("zoom-in").child(self.zoom_button("zoom-in", ZoomStep::In, cx)))
    }

    fn zoom_button(&self, id: &'static str, step: ZoomStep, cx: &Context<Self>) -> IconButton {
        let zoom = self.app.model(cx).prefs().zoom;
        let (icon, tip) = match step {
            ZoomStep::In => (Icon::Plus, "Larger"),
            ZoomStep::Out | ZoomStep::Reset => (Icon::Minus, "Smaller"),
        };
        IconButton::new(id, icon, tip)
            .when(zoom.stepped(step) == zoom, IconButton::disabled)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.held = event.mouse_position().map(|at| {
                    let page = cx.weak_entity();
                    let keys = cx.intercept_keystrokes(move |_, _, cx| {
                        let _closed = page.update(cx, Self::put_back);
                    });
                    Held {
                        step,
                        at,
                        _keys: keys,
                    }
                });
                this.app.update(cx, |s| s.zoom(step));
                cx.notify();
            }))
    }

    /// The linear phase switch with what it costs, or why it cannot be set.
    fn phase(&self, cx: &App) -> Vec<AnyElement> {
        let t = cx.theme();
        let Some(state) = self.app.model(cx).state() else {
            return vec![note(NO_PHASE, cx).pt(t.space.s8).into_any_element()];
        };
        let linear = state.phase_mode_linear;
        let ms = linear_latency_ms(state);
        let latency = if linear {
            format!("(+{ms:.1} ms)")
        } else {
            format!("(+{ms:.1} ms when on)")
        };
        let tooltip = format!(
            "Off — minimum phase: reacts like a real headphone would, with no delay. \
             Recommended.\n\nOn — linear phase: exactly the same tone, but attacks soften \
             slightly (filters ring before each hit, which no physical speaker does) and \
             playback lags by {ms:.0} ms. Mid/Side and dynamic bands stay minimum-phase either \
             way."
        );
        let app = self.app.clone();
        let row = switch("linear-phase", "Linear phase", linear, cx, move |on, cx| {
            let phase = if on { Phase::Linear } else { Phase::Minimum };
            app.update(cx, |s| s.model.set_phase(phase));
        })
        .child(
            div()
                .flex_none()
                .text_spec(t.role(TextRole::MonoSmall))
                .child(latency),
        );
        vec![
            kit::with_tooltip(row, Some(tooltip.into()), cx).into_any_element(),
            note(
                format!(
                    "Both modes produce the same tone. Off is truest to a physically tuned \
                     headphone; On trades {ms:.0} ms of delay and softer attacks for zero \
                     phase rotation."
                ),
                cx,
            )
            .into_any_element(),
        ]
    }

    fn features(&self, cx: &App) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let mut prefs = model.prefs().clone();
        let channels = model.state().map_or(0, |s| s.channels);
        let row = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(t.height.row_compact)
        };
        let boxes = FEATURES.into_iter().map(|(feature, label)| {
            let on = *feature_flag(&mut prefs, feature);
            row()
                .debug_selector(move || format!("feature-{feature:?}").to_lowercase())
                .child(self.feature(feature, label, on))
        });
        let boxes: Vec<_> = boxes.collect();
        let multichannel = channels > 2;
        let per_channel = self.feature(
            AdvancedFeature::Channels,
            if multichannel {
                "Per-channel EQ (multichannel)"
            } else {
                "Per-channel EQ"
            },
            multichannel || prefs.per_channel_eq,
        );
        let head = SectionHead::new("Advanced features").note("shown in Advanced mode");
        part_with(head, "setup-features", cx)
            .child(note("Hidden by default to keep the main view clean.", cx).pb(t.space.s4))
            .children(boxes)
            .child(row().child(if channels == 2 {
                per_channel
            } else {
                per_channel.disabled()
            }))
            .child(note(
                "Aim individual bands at specific channels (e.g. left- or right-only).",
                cx,
            ))
    }

    fn feature(&self, feature: AdvancedFeature, label: &'static str, on: bool) -> Checkbox {
        let app = self.app.clone();
        Checkbox::new(label_id(feature), label, on).on_change(move |on, _, cx| {
            let on = *on;
            app.update(cx, |s| {
                s.model.update_prefs(|p| {
                    *feature_flag(p, feature) = on;
                });
            });
        })
    }

    /// A button that asks for `action` on the sound engine or the tray.
    fn service_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: ServiceAction,
    ) -> Button {
        let app = self.app.clone();
        Button::new(id, label).on_click(move |_, _, cx| {
            app.update(cx, |s| match action {
                // Also stops a daemon that no service manager runs.
                ServiceAction::Stop => s.model.stop_daemon(),
                _ => s.model.run_service(action),
            });
        })
    }

    /// The daemon: whether it runs, with the buttons that apply to that; whether it starts
    /// at login; and the phase mode it filters in.
    fn engine(&self, cx: &App) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let service = model.service();
        let busy = model.service_busy();
        let connected = model.connection().is_connected();
        let (lamp, text) = daemon_line(service, connected, busy);
        // Only what applies can be pressed: a stopped engine is started, a running one is
        // restarted or stopped. Nothing while an action runs.
        let offered = |wanted: Lamp| busy.is_none() && lamp == wanted;
        let button = |id, label, action, wanted| {
            let button = self.service_button(id, label, action);
            marked(id, button.when(!offered(wanted), Button::disabled))
        };
        let start = self
            .service_button("daemon-start", "Start", ServiceAction::Start)
            // The next step of a stopped engine.
            .when(lamp == Lamp::Off, Button::primary)
            .when(!offered(Lamp::Off), Button::disabled);
        let buttons = div()
            .flex()
            .flex_none()
            .gap(t.space.s8)
            .child(marked("daemon-start", start))
            .child(button(
                "daemon-restart",
                "Restart",
                ServiceAction::Restart,
                Lamp::On,
            ))
            .child(button("daemon-stop", "Stop", ServiceAction::Stop, Lamp::On));
        let failure = model.service_failure().filter(|f| !f.action.is_tray());
        let section = part("Sound engine", "setup-engine", cx)
            .child(status_row(lamp, text, buttons, cx))
            .children(failure.map(|failure| failure_line(failure, cx)));
        let section = match service.map(|s| s.daemon) {
            Some(ServiceManager::Available(state)) => {
                let app = self.app.clone();
                let toggle = switch(
                    "daemon-autostart",
                    "Autostart at login",
                    state.enabled,
                    cx,
                    move |on, cx| {
                        let action = if on {
                            ServiceAction::EnableAutostart
                        } else {
                            ServiceAction::DisableAutostart
                        };
                        app.update(cx, |s| s.model.run_service(action));
                    },
                );
                section.child(toggle).child(
                    note(
                        "Turning autostart on also starts the sound engine; turning it off \
                         also stops it.",
                        cx,
                    )
                    .pb(t.space.s8),
                )
            }
            Some(ServiceManager::Missing) => {
                section.child(note(service::manager_unavailable_message(), cx).pb(t.space.s8))
            }
            None => section,
        };
        section.children(self.phase(cx))
    }

    fn tray(&self, cx: &App) -> Div {
        let model = self.app.model(cx);
        let config = model.tray();
        let busy = model.service_busy();
        let tray = model.service().map(|s| s.tray);
        let running = tray.is_some_and(|s| s.running);
        let (lamp, text) = match (busy, tray) {
            (Some(action), _) if action.is_tray() => (Lamp::Busy, "Tray working…"),
            (_, None) => (Lamp::Busy, "Checking the tray…"),
            (_, Some(_)) if running => (Lamp::On, "Tray running"),
            (_, Some(_)) => (Lamp::Off, "Tray stopped"),
        };
        let (label, action) = if running {
            ("Stop tray", ServiceAction::StopTray)
        } else {
            ("Start tray", ServiceAction::StartTray)
        };
        let run = self
            .service_button("tray-run", label, action)
            .when(busy.is_some() || tray.is_none(), Button::disabled);
        let head = status_row(lamp, text.into(), marked("tray-run", run), cx);

        let app = self.app.clone();
        let at_login = switch(
            "tray-autostart",
            "Start tray at login",
            tray.is_some_and(|s| s.autostart),
            cx,
            move |on, cx| {
                let action = if on {
                    ServiceAction::EnableTrayAutostart
                } else {
                    ServiceAction::DisableTrayAutostart
                };
                app.update(cx, |s| s.model.run_service(action));
            },
        );
        let app = self.app.clone();
        let with_gui = switch(
            "tray-with-gui",
            "Start the tray when the GUI launches",
            config.start_tray_with_gui,
            cx,
            move |on, cx| {
                app.update(cx, |s| s.model.update_tray(|c| c.start_tray_with_gui = on));
            },
        );
        let app = self.app.clone();
        let quit = switch(
            "tray-quit",
            "Tray \u{201c}Quit Resonance\u{201d} stops the sound engine too",
            config.quit_stops_daemon,
            cx,
            move |on, cx| {
                app.update(cx, |s| s.model.update_tray(|c| c.quit_stops_daemon = on));
            },
        );

        let app = self.app.clone();
        let left_click = Select::new(
            "tray-left-click",
            Some(match config.left_click {
                LeftClick::ToggleUi => 0,
                LeftClick::Menu => 1,
            }),
        )
        .items(["Toggle window", "Open menu"])
        .label("Tray left click")
        .on_change(move |index, _, cx| {
            let choice = if *index == 0 {
                LeftClick::ToggleUi
            } else {
                LeftClick::Menu
            };
            app.update(cx, |s| s.model.update_tray(|c| c.left_click = choice));
        });

        let app = self.app.clone();
        let poll = NumberField::new(
            "tray-poll",
            config.poll_secs as f64,
            ValueRange::new(1.0, 60.0, 1.0),
        )
        .decimals(0)
        .label(POLL)
        .on_change(move |secs, _, cx| {
            let secs = secs.round() as u64;
            app.update(cx, |s| s.model.update_tray(|c| c.poll_secs = secs));
        });

        let app = self.app.clone();
        let recent = NumberField::new(
            "tray-recent",
            labels::recent_to_slider(config.recent_count) as f64,
            ValueRange::new(0.0, RECENT_MAX as f64, 1.0),
        )
        .decimals(0)
        .label("Recent presets in menu")
        .format(|v| labels::recent_label(v.round() as usize))
        .parse(|text| {
            if text.trim().eq_ignore_ascii_case("all") {
                Some(RECENT_MAX as f64)
            } else {
                kit::parse_number(text)
            }
        })
        .on_change(move |v, _, cx| {
            let count = labels::slider_to_recent(v.round() as usize);
            app.update(cx, |s| s.model.update_tray(|c| c.recent_count = count));
        });

        part("Tray", "setup-tray", cx)
            .child(head)
            .children(
                model
                    .service_failure()
                    .filter(|f| f.action.is_tray())
                    .map(|failure| failure_line(failure, cx)),
            )
            .child(at_login)
            .child(kit::with_tooltip(
                with_gui,
                Some(
                    "On: launching the GUI also starts the tray, unless it is already running \
                     (e.g. from autostart) — no duplicate. Off: the GUI never starts the tray."
                        .into(),
                ),
                cx,
            ))
            .child(kit::with_tooltip(
                quit,
                Some(
                    "Governs the tray's \u{201c}Quit Resonance\u{201d} item only. On: it also \
                     stops the sound engine, so nothing keeps running. Off: it exits just the \
                     tray. Closing this window never stops the sound engine either way — it \
                     is a background service."
                        .into(),
                ),
                cx,
            ))
            .child(field_row(
                "Tray left click",
                "tray-left-click-row",
                left_click,
            ))
            .child(field_row(POLL, "tray-poll-row", poll))
            .child(field_row(
                "Recent presets in menu",
                "tray-recent-row",
                recent,
            ))
    }

    /// What runs: the backend, the format, the load, the version, and where to read more.
    fn about(&self, cx: &App) -> Div {
        let t = cx.theme();
        let state = self.app.model(cx).state();
        let dash = || String::from("—");
        let rate = state.map_or_else(dash, |s| {
            if (s.capture_rate - s.sample_rate).abs() > 1.0 {
                format!(
                    "{} (input {})",
                    format::rate_long(s.sample_rate),
                    format::rate_long(s.capture_rate)
                )
            } else {
                format::rate_long(s.sample_rate)
            }
        });
        let channels = state.map_or_else(dash, |s| {
            if s.out_channels > 0 && s.out_channels != s.channels {
                format!("{} → {}", s.channels, s.out_channels)
            } else {
                s.channels.to_string()
            }
        });
        let value = |text: String| {
            div()
                .text_spec(t.role(TextRole::MonoControl))
                .child(text)
                .into_any_element()
        };
        let rows: [(&str, AnyElement); 6] = [
            ("Backend", value(labels::backend_label().into())),
            ("Sample rate", value(rate)),
            ("Channels", value(channels)),
            ("Processing", value("64-bit float".into())),
            ("DSP load", self.load.clone().into_any_element()),
            ("Version", value(env!("CARGO_PKG_VERSION").into())),
        ];
        let height = ControlSize::H28.height(t);
        part("About", "setup-about", cx)
            .children(rows.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .flex_none()
                    .justify_between()
                    .items_center()
                    .gap(t.space.s16)
                    .h(height)
                    .text_spec(t.role(TextRole::Body))
                    .child(label)
                    .child(value)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_x(t.space.s12)
                    .min_h(height)
                    .text_spec(t.role(TextRole::Help))
                    .child("Resonance · GPL-3.0-or-later")
                    .child(
                        div()
                            .flex()
                            .gap(t.space.s12)
                            .child(
                                div()
                                    .debug_selector(|| "link-wiki".into())
                                    .child(Link::new("wiki", "Wiki", WIKI)),
                            )
                            .child(Link::new("roadmap", "Roadmap", ROADMAP)),
                    ),
            )
    }
}

fn label_id(feature: AdvancedFeature) -> SharedString {
    SharedString::from(format!("feature-{feature:?}"))
}

/// A section of the page: its heading, then rows that bring their own height. `mark` is
/// its selector in tests.
fn part(title: &'static str, mark: &'static str, cx: &App) -> Div {
    part_with(SectionHead::new(title), mark, cx)
}

fn part_with(head: SectionHead, mark: &'static str, cx: &App) -> Div {
    div()
        .debug_selector(move || mark.into())
        .flex()
        .flex_col()
        // A row has its own air around its control: the heading stands close to the first.
        .child(div().flex_none().pb(cx.theme().space.s4).child(head))
}

fn marked(mark: &'static str, element: impl IntoElement) -> Div {
    div().debug_selector(move || mark.into()).child(element)
}

/// Room for three digits, so that the size buttons keep their distance.
fn zoom_value_w(t: &Tokens) -> Pixels {
    t.size.icon_button * 1.5
}

/// Fills its parent and calls `left` when the pointer moves outside of it.
fn on_leave(left: impl Fn(&mut App) + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                    left(cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Help text: quiet, and no longer than a line reads well.
fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .max_w(t.size.prose_max_w)
        .text_spec(t.role(TextRole::Help))
        .child(text.into())
}

/// Why the last action did not work, under the status it belongs to; what the system said
/// is in the tooltip.
fn failure_line(failure: &ServiceFailure, cx: &App) -> Stateful<Div> {
    let t = cx.theme();
    let line = div()
        .id("service-failure")
        .debug_selector(|| "service-failure".into())
        .flex()
        .gap(t.space.s8)
        .pb(t.space.s8)
        // The icon says "warning"; the colour alone never does.
        .child(icon(Icon::Warning).size(t.size.icon_md).color(t.warn))
        .child(note(failure.text(), cx).min_w_0().text_color(t.text));
    kit::with_tooltip(line, failure.detail.clone().map(Into::into), cx)
}

/// A status at the left and what can be done about it at the right. Where both do not fit
/// one line, the buttons go under the status.
fn status_row(lamp: Lamp, text: String, actions: impl IntoElement, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(t.space.s12)
        .gap_y(t.space.s4)
        .min_h(t.height.row)
        .py(t.space.s6)
        .child(status_line(lamp, text, cx))
        .child(actions)
}

fn status_line(lamp: Lamp, text: String, cx: &App) -> Div {
    let t = cx.theme();
    let color = match lamp {
        Lamp::On => t.boost,
        Lamp::Off => t.cut,
        Lamp::Busy => t.warn,
    };
    div()
        .flex()
        .items_center()
        .gap(t.space.s8)
        .text_spec(t.role(TextRole::RowTitle))
        .child(
            div()
                .flex_none()
                .size(t.size.dot)
                .rounded(t.size.dot)
                .bg(color),
        )
        .child(text)
}

/// A row with a switch and its label; the label is part of the target.
fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &App,
    set: impl Fn(bool, &mut App) + 'static,
) -> Stateful<Div> {
    let t = cx.theme();
    let set = Rc::new(set);
    let by_label = Rc::clone(&set);
    div()
        .id(SharedString::from(format!("{id}-row")))
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s10)
        .min_h(ControlSize::H36.height(t))
        .child(Toggle::new(id, label, on).on_change(move |on, _, cx| set(*on, cx)))
        .child(
            div()
                .id("label")
                .min_w_0()
                .cursor_pointer()
                .text_spec(t.role(TextRole::RowTitle))
                .on_click(move |_, _, cx| by_label(!on, cx))
                .child(label),
        )
}

fn field_row(label: &'static str, mark: &'static str, control: impl IntoElement) -> Div {
    div()
        .debug_selector(move || mark.into())
        .child(kit::FormRow::new(label).child(control))
}

impl Focusable for Setup {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let margin = WindowClass::of(window, cx).margin(t);
        let advanced = self.app.read(cx).mode() == UiMode::Advanced;
        let (appearance, engine) = (self.appearance(cx), self.engine(cx));
        let (tray, about) = (self.tray(cx), self.about(cx));
        // Always the last of its column, so that the others keep their places in Simple mode.
        let features = advanced.then(|| self.features(cx));
        // A column of label-and-control rows: the control stays near its label.
        let column = || {
            div()
                .flex()
                .flex_col()
                .gap(t.space.section)
                .w_full()
                .max_w(t.size.form_max_w)
        };
        let columns = match Layout::of(window, cx) {
            Layout::One => Columns::new().column(
                column()
                    .child(appearance)
                    .child(engine)
                    .child(tray)
                    .child(about)
                    .children(features),
            ),
            Layout::Two => Columns::new()
                .column(column().child(appearance).child(engine).children(features))
                .column(column().child(tray).child(about)),
            Layout::Three => Columns::new()
                .column(column().child(appearance).children(features))
                .column(column().child(engine).child(about))
                .column(column().child(tray)),
        };
        div()
            .track_focus(&self.focus)
            .key_context("Setup")
            .debug_selector(|| "page-setup".into())
            .size_full()
            // One page, read from top to bottom: the columns do not scroll on their own.
            .child(
                ScrollArea::new("setup-scroll")
                    .size_full()
                    .child(div().p(margin).child(columns)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::event::AppEvent;
    use crate::model::service::{ServiceEvent, ServiceRequest};
    use crate::model::session::Session;
    use crate::testing::{self, click, shown};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
    use resonance_ipc::service::Status;
    use resonance_ipc::tray::control::TrayStatus;

    #[gpui::test]
    fn picking_a_theme_recolours_and_is_saved(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        click(cx, "theme-Nord");
        cx.run_until_parked();
        assert_eq!(cx.read(theme::current), Theme::Nord);
        assert_eq!(cx.read(|cx| app.model(cx).prefs().theme.clone()), "Nord");
    }

    #[gpui::test]
    fn the_interface_size_buttons_zoom_and_reset(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        let mut after = |button| {
            click(cx, button);
            cx.run_until_parked();
            let percent = cx.read(|cx| app.model(cx).prefs().zoom.percent());
            assert_eq!(cx.read(|cx| cx.theme().scale), f32::from(percent) / 100.0);
            percent
        };
        assert_eq!(after("zoom-reset"), 100);
        assert_eq!(after("zoom-in"), 110);
        assert_eq!(after("zoom-reset"), 100);
        assert_eq!(after("zoom-out"), 90);
    }

    #[gpui::test]
    fn the_size_buttons_float_with_the_clicked_one_under_the_pointer(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        let percent =
            |cx: &mut VisualTestContext| cx.read(|cx| app.model(cx).prefs().zoom.percent());
        for (button, after) in [("zoom-in", 150), ("zoom-out", 100)] {
            let pointer = testing::bounds(cx, button).center();
            for _ in 0..5 {
                cx.simulate_mouse_move(pointer, None, Modifiers::default());
                cx.simulate_click(pointer, Modifiers::default());
                cx.run_until_parked();
                let off = testing::bounds(cx, button).center() - pointer;
                assert!(off.x.abs() < px(2.0) && off.y.abs() < px(2.0), "{off:?}");
            }
            assert_eq!(percent(cx), after);
            assert!(shown(cx, "zoom-held"));
            // Over the card but beside the buttons they stay.
            let inside = testing::bounds(cx, "zoom-held").origin + point(px(3.0), px(3.0));
            cx.simulate_mouse_move(inside, None, Modifiers::default());
            assert!(shown(cx, "zoom-held"));
            cx.simulate_mouse_move(point(px(5.0), px(5.0)), None, Modifiers::default());
            cx.run_until_parked();
            assert!(!shown(cx, "zoom-held"));
        }
        click(cx, "zoom-in");
        assert!(shown(cx, "zoom-held"));
        cx.simulate_keystrokes("escape");
        assert!(!shown(cx, "zoom-held"));
        // The keyboard needs nothing under a pointer.
        testing::press(cx, "enter");
        assert_eq!(percent(cx), 120);
        assert!(!shown(cx, "zoom-held"));
    }

    #[gpui::test]
    fn the_cards_keep_their_places_in_both_modes(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        cx.simulate_resize(size(px(1400.0), px(900.0)));
        let places = |cx: &mut VisualTestContext| {
            ["linear-phase", "tray-quit"].map(|mark| testing::bounds(cx, mark).origin)
        };
        let simple = places(cx);
        assert!(!shown(cx, "feature-slope"));
        cx.update(|_, cx| app.update(cx, |s| s.set_mode(UiMode::Advanced)));
        cx.run_until_parked();
        assert!(shown(cx, "feature-slope"));
        assert_eq!(places(cx), simple);
    }

    #[gpui::test]
    fn switches_flip_what_the_model_holds(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        cx.update(|_, cx| app.update(cx, |s| s.set_mode(UiMode::Advanced)));
        cx.run_until_parked();
        let before = cx.read(|cx| app.model(cx).tray().quit_stops_daemon);
        click(cx, "tray-quit");
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| app.model(cx).tray().quit_stops_daemon),
            !before
        );
    }

    #[gpui::test]
    fn advanced_features_are_hidden_in_simple_mode(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        cx.update(|_, cx| app.update(cx, |s| s.set_mode(UiMode::Simple)));
        cx.run_until_parked();
        assert!(!shown(cx, "feature-slope"));
        assert!(shown(cx, "linear-phase"));
    }

    #[gpui::test]
    fn the_services_are_watched_only_while_the_page_is_open(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::offline(), Setup::new);
        let mut asked = |page| {
            cx.update(|_, cx| app.update(cx, |s| s.go_to(page)));
            cx.run_until_parked();
            cx.update(|_, cx| app.update(cx, Session::sent_to_services))
        };
        assert_eq!(asked(Page::Mixer), []);
        assert_eq!(asked(Page::Setup), [ServiceRequest::Watch(Watch::On)]);
        assert_eq!(asked(Page::Setup), []);
        assert_eq!(asked(Page::Equalize), [ServiceRequest::Watch(Watch::Off)]);
        assert_eq!(asked(Page::Mixer), []);
    }

    #[gpui::test]
    fn a_failed_action_stays_on_the_page_until_the_next_one(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::offline(), Setup::new);
        let failed = ServiceEvent::Finished {
            action: ServiceAction::Restart,
            result: Err(std::io::Error::other("systemctl restart: no bus")),
        };
        cx.update(|_, cx| app.update(cx, |s| s.apply_event(AppEvent::Service(failed))));
        cx.run_until_parked();
        assert!(shown(cx, "service-failure"));
        // It stands under the status it belongs to, inside the section.
        let (line, engine) = (
            testing::bounds(cx, "service-failure"),
            testing::bounds(cx, "setup-engine"),
        );
        assert!(line.top() >= testing::bounds(cx, "daemon-start").bottom());
        assert!(line.left() >= engine.left() && line.right() <= engine.right());
        // A stopped engine can only be started: that is the next action.
        click(cx, "daemon-start");
        cx.run_until_parked();
        assert!(!shown(cx, "service-failure"));
    }

    #[gpui::test]
    fn only_what_applies_to_the_engine_can_be_pressed(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::offline(), Setup::new);
        let pressed = |cx: &mut VisualTestContext, button| {
            click(cx, button);
            cx.run_until_parked();
            let sent = cx.update(|_, cx| app.update(cx, Session::sent_to_services));
            let ran: Vec<_> = sent
                .into_iter()
                .filter_map(|request| match request {
                    ServiceRequest::Run(action) => Some(action),
                    _ => None,
                })
                .collect();
            // The action ends, so that the next press is not held back by it.
            for &action in &ran {
                let done = ServiceEvent::Finished {
                    action,
                    result: Ok(()),
                };
                cx.update(|_, cx| app.update(cx, |s| s.apply_event(AppEvent::Service(done))));
            }
            cx.run_until_parked();
            ran
        };
        // Stopped: it can be started, and nothing else.
        assert_eq!(pressed(cx, "daemon-restart"), []);
        assert_eq!(pressed(cx, "daemon-stop"), []);
        assert_eq!(pressed(cx, "daemon-start"), [ServiceAction::Start]);
        // Running: it can be restarted or stopped, not started again.
        cx.update(|_, cx| app.update(cx, |s| s.connect(crate::model::demo::state())));
        cx.run_until_parked();
        assert_eq!(pressed(cx, "daemon-start"), []);
        assert_eq!(pressed(cx, "daemon-restart"), [ServiceAction::Restart]);
        assert_eq!(pressed(cx, "daemon-stop"), [ServiceAction::Stop]);
    }

    #[gpui::test]
    fn the_window_decides_the_columns(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        cx.update(|_, cx| app.update(cx, |s| s.set_mode(UiMode::Advanced)));
        let parts = [
            "setup-appearance",
            "setup-engine",
            "setup-tray",
            "setup-about",
            "setup-features",
        ];
        let mut places = |width: f32, height: f32| {
            cx.simulate_resize(size(px(width), px(height)));
            cx.run_until_parked();
            let form = cx.read(|cx| cx.theme().size.form_max_w);
            parts.map(|part| {
                let bounds = testing::bounds(cx, part);
                // Never wider than a label and its control read as one.
                assert!(bounds.size.width <= form, "{part} at {width}: {bounds:?}");
                bounds
            })
        };
        // One column: everything under each other, the switches nobody needs daily last.
        let [appearance, engine, tray, about, features] = places(720.0, 480.0);
        assert_eq!(appearance.left(), engine.left());
        assert_eq!(appearance.left(), features.left());
        assert!(appearance.bottom() < engine.top() && engine.bottom() < tray.top());
        assert!(tray.bottom() < about.top() && about.bottom() < features.top());
        // Two columns.
        let [appearance, engine, tray, about, features] = places(1240.0, 760.0);
        assert_eq!(appearance.top(), tray.top());
        assert!(tray.left() > appearance.right());
        assert_eq!(engine.left(), appearance.left());
        assert_eq!(features.left(), appearance.left());
        assert!(engine.bottom() < features.top());
        assert_eq!(about.left(), tray.left());
        // Three columns: each starts at the same line.
        let [appearance, engine, tray, about, features] = places(1920.0, 1040.0);
        assert_eq!(appearance.top(), engine.top());
        assert_eq!(appearance.top(), tray.top());
        assert!(appearance.right() < engine.left() && engine.right() < tray.left());
        assert_eq!(features.left(), appearance.left());
        assert_eq!(about.left(), engine.left());
    }

    #[test]
    fn every_feature_has_its_own_preference() {
        let mut prefs = Prefs::default();
        for (feature, _) in FEATURES {
            let flag = feature_flag(&mut prefs, feature);
            assert!(!*flag, "{feature:?} shares a preference");
            *flag = true;
        }
        assert!(prefs.show_slope && prefs.show_scope && prefs.show_dynamics);
        assert!(prefs.show_dither && prefs.show_ir);
    }

    #[test]
    fn the_status_line_says_what_is_known() {
        let service = ServiceSnapshot {
            daemon: ServiceManager::Available(Status {
                installed: true,
                active: false,
                enabled: true,
            }),
            tray: TrayStatus {
                running: false,
                autostart: false,
            },
        };
        let line = |connected, busy| daemon_line(Some(&service), connected, busy).1;
        assert_eq!(line(false, None), "Daemon stopped · autostart on");
        assert_eq!(line(true, None), "Daemon running · autostart on");
        assert_eq!(line(true, Some(ServiceAction::Start)), "Daemon starting…");
        assert_eq!(line(true, Some(ServiceAction::Restart)), "Daemon working…");
        assert_eq!(
            line(true, Some(ServiceAction::StartTray)),
            "Daemon running · autostart on"
        );
        assert_eq!(daemon_line(None, false, None).1, "Daemon stopped");
    }
}
