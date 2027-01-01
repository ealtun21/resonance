//! The window: top bar, rail, page area and status bar, with the dialog layer above them.

mod save;
mod start_card;
mod status_bar;
mod top_bar;

use gpui::{
    AnyView, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    KeyBinding, Render, Role, SharedString, Stateful, Window, WindowBounds, actions, div,
    prelude::*,
};

use crate::app::AppHandle;
use crate::dialogs::{self, confirm};
use crate::icons::{Icon, icon};
use crate::kit::{
    self, DialogLayer, FocusNext, FocusPrev, ScrollArea, Spinner, ToastTone, chrome, dialog,
};
use crate::model::browser::{ExportSource, Purpose};
use crate::model::event::Changes;
use crate::model::labels::MODIFIER;
use crate::model::library::QuitDecision;
use crate::model::prefs::{Page, UiMode, WindowSize, ZoomStep};
use crate::model::{Connection, Model, StatusKind};
use crate::pages::effects::Effects;
use crate::pages::equalize::{Equalize, tour};
use crate::pages::mixer::Mixer;
use crate::pages::presets::Presets;
use crate::pages::setup::Setup;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint};
use status_bar::StatusBar;

pub(crate) use top_bar::traffic_lights;

actions!(
    shell,
    [
        Undo,
        Redo,
        SaveProfile,
        ToggleHelp,
        ShowEqualize,
        ShowEffects,
        ShowMixer,
        ShowPresets,
        ShowSetup,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

/// A keystroke with that key, as gpui spells it. Its `cmd` is the Super key on Linux.
macro_rules! with_modifier {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

/// The shortcuts of the window. The pages have their own; Escape belongs to the dialogs.
fn bind_keys(cx: &mut App) {
    // Not in a dialog, and not while typing: there the same keys edit the text.
    let on_page = Some("Shell && !TextInput");
    cx.bind_keys([
        KeyBinding::new(with_modifier!("z"), Undo, on_page),
        KeyBinding::new(with_modifier!("y"), Redo, on_page),
        KeyBinding::new(with_modifier!("shift-z"), Redo, on_page),
        KeyBinding::new(with_modifier!("s"), SaveProfile, on_page),
        KeyBinding::new(with_modifier!("1"), ShowEqualize, on_page),
        KeyBinding::new(with_modifier!("2"), ShowEffects, on_page),
        KeyBinding::new(with_modifier!("3"), ShowMixer, on_page),
        KeyBinding::new(with_modifier!("4"), ShowPresets, on_page),
        KeyBinding::new(with_modifier!("5"), ShowSetup, on_page),
        // These two also close the help again, so they work inside it. F1 is no text.
        KeyBinding::new("f1", ToggleHelp, Some("Window")),
        KeyBinding::new("?", ToggleHelp, Some("Window && !TextInput")),
        // Everywhere. Plus with and without Shift, and the one on the number pad.
        KeyBinding::new(with_modifier!("="), ZoomIn, Some("Window")),
        KeyBinding::new(with_modifier!("shift-="), ZoomIn, Some("Window")),
        KeyBinding::new(with_modifier!("+"), ZoomIn, Some("Window")),
        KeyBinding::new(with_modifier!("-"), ZoomOut, Some("Window")),
        KeyBinding::new(with_modifier!("0"), ZoomReset, Some("Window")),
    ]);
}

/// The pages at the top of the rail: page, icon, label.
const RAIL: [(Page, Icon, &str); 4] = [
    (Page::Equalize, Icon::ChartLine, "Equalize"),
    (Page::Effects, Icon::SlidersHorizontal, "Effects"),
    (Page::Mixer, Icon::Faders, "Mixer"),
    (Page::Presets, Icon::Bookmarks, "Presets"),
];

/// What the page area shows.
enum Body {
    Page(Page),
    /// The page as it was when the daemon went away, out of reach.
    Reconnecting(Page),
    Connecting,
    Disconnected,
}

/// Something `RESONANCE_OPEN` can show at startup.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Opened {
    Help,
    ManageTargets,
    Squig,
    Customize,
    Files(Purpose),
    /// The delete question for the first profile.
    Confirm,
}

impl Opened {
    /// The dialog `name` stands for. `settings` is not one: it is the Setup page.
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "help" => Self::Help,
            "manage" => Self::ManageTargets,
            "browse" => Self::Squig,
            "customize" => Self::Customize,
            "load-preset" => Self::Files(Purpose::LoadPreset),
            "load-ir" => Self::Files(Purpose::LoadIr),
            "load-measurement" => Self::Files(Purpose::LoadMeasurement),
            "import-target" => Self::Files(Purpose::ImportTarget),
            "export" => Self::Files(Purpose::Export(ExportSource::Live)),
            "confirm" => Self::Confirm,
            _ => return None,
        })
    }
}

/// A dialog the shell put up itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Own {
    Help,
    Quit,
}

/// Where Tab goes while the page has the keyboard and none of its controls does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TabStart {
    /// The window has just opened: from the top.
    #[default]
    Window,
    /// The page was asked for or clicked: into it.
    Page,
}

pub(crate) struct Shell {
    app: AppHandle,
    /// Holds the keyboard while no page is on screen.
    focus: FocusHandle,
    equalize: Entity<Equalize>,
    effects: Entity<Effects>,
    mixer: Entity<Mixer>,
    presets: Entity<Presets>,
    setup: Entity<Setup>,
    status: Entity<StatusBar>,
    dialogs: Entity<DialogLayer>,
    /// The dialogs of ours that are open, each with how many were open with it.
    own: Vec<(Own, usize)>,
    tab_start: TabStart,
    /// The error that is on screen as a toast, so that it is shown once.
    toasted: Option<String>,
    /// Whether the current output's missing set-up was pointed out already.
    setup_toasted: bool,
}

impl Shell {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        app.subscribe_in(window, cx, |this, changes, window, cx| {
            let shown = Changes::STATE
                | Changes::PROFILES
                | Changes::CONNECTION
                | Changes::PREFS
                | Changes::SERVICE;
            if changes.intersects(shown) {
                cx.notify();
            }
            // The page area may have changed hands.
            if changes.contains(Changes::CONNECTION) {
                this.connection_changed(window, cx);
            }
            // The system leaves its buttons where they were put for the old bar height.
            #[cfg(target_os = "macos")]
            if changes.contains(Changes::PREFS) {
                window.set_traffic_light_position(traffic_lights(cx));
            }
            if changes.contains(Changes::STATUS) {
                this.toast_error(cx);
                this.toast_setup(cx);
            }
        })
        .detach();
        // A closed text field or a removed control leaves nothing focused, and then no
        // shortcut reaches the page.
        cx.on_focus_lost(window, Self::focus_page).detach();
        // The close request of the window manager; our own button sends `CloseWindow`.
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell
                .update(cx, |shell, cx| shell.may_close(window, cx))
                .unwrap_or(true)
        });
        let dialogs = cx.new(DialogLayer::new);
        cx.observe(&dialogs, |this, dialogs, cx| {
            let open = dialogs.read(cx).open_dialogs();
            this.own.retain(|(_, depth)| *depth <= open);
        })
        .detach();
        let mut shell = Self {
            focus: cx.focus_handle(),
            equalize: cx.new(|cx| Equalize::new(app.clone(), window, cx)),
            effects: cx.new(|cx| Effects::new(app.clone(), window, cx)),
            mixer: cx.new(|cx| Mixer::new(app.clone(), window, cx)),
            presets: cx.new(|cx| Presets::new(app.clone(), window, cx)),
            setup: cx.new(|cx| Setup::new(app.clone(), window, cx)),
            status: cx.new(|cx| StatusBar::new(app.clone(), cx)),
            dialogs,
            own: Vec::new(),
            tab_start: TabStart::default(),
            toasted: None,
            setup_toasted: false,
            app,
        };
        shell.focus_page(window, cx);
        shell
    }

    /// Show one of the dialogs, as `RESONANCE_OPEN` asks.
    pub(crate) fn open(&mut self, what: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let app = &self.app.clone();
        match what {
            Opened::Help => self.show_help(window, cx),
            Opened::ManageTargets => dialogs::manage_targets::open(app, window, cx),
            Opened::Squig => dialogs::squig::open(app, window, cx),
            Opened::Customize => dialogs::customize::open(app, window, cx),
            Opened::Files(purpose) => dialogs::file_browser::open(app, purpose, window, cx),
            Opened::Confirm => {
                let model = app.model(cx);
                if let Some(name) = model.profiles().first() {
                    let action = model.delete_profile(name);
                    dialogs::confirm::resolve(app, action, window, cx);
                }
            }
        }
    }

    fn body(&self, cx: &App) -> Body {
        let session = self.app.read(cx);
        match (session.model.connection(), session.page()) {
            // Setup has the daemon controls: it works without a daemon.
            (Connection::Connected(_), page) | (_, page @ Page::Setup) => Body::Page(page),
            (
                Connection::Reconnecting(_),
                page @ (Page::Equalize | Page::Effects | Page::Mixer | Page::Presets),
            ) => Body::Reconnecting(page),
            (
                Connection::Connecting,
                Page::Equalize | Page::Effects | Page::Mixer | Page::Presets,
            ) => Body::Connecting,
            (
                Connection::Disconnected,
                Page::Equalize | Page::Effects | Page::Mixer | Page::Presets,
            ) => Body::Disconnected,
        }
    }

    fn page_view(&self, page: Page) -> AnyView {
        match page {
            Page::Equalize => self.equalize.clone().into(),
            Page::Effects => self.effects.clone().into(),
            Page::Mixer => self.mixer.clone().into(),
            Page::Presets => self.presets.clone().into(),
            Page::Setup => self.setup.clone().into(),
        }
    }

    /// Give the keyboard to the page on screen, so that its shortcuts work. A dialog in
    /// front of it keeps the keyboard.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_dialog = self
            .dialogs
            .update(cx, |dialogs, cx| dialogs.focus_top(window, cx));
        if in_dialog {
            return;
        }
        let focus = self.body_focus(cx);
        window.focus(&focus, cx);
    }

    fn body_focus(&self, cx: &App) -> FocusHandle {
        match self.body(cx) {
            Body::Page(page) => self.page_focus(page, cx),
            Body::Reconnecting(_) | Body::Connecting | Body::Disconnected => self.focus.clone(),
        }
    }

    fn page_focus(&self, page: Page, cx: &App) -> FocusHandle {
        match page {
            Page::Equalize => self.equalize.focus_handle(cx),
            Page::Effects => self.effects.focus_handle(cx),
            Page::Mixer => self.mixer.focus_handle(cx),
            Page::Presets => self.presets.focus_handle(cx),
            Page::Setup => self.setup.focus_handle(cx),
        }
    }

    fn connection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lost = match self.body(cx) {
            Body::Reconnecting(page) => {
                // An open list lies above the cover of the page.
                kit::dismiss(window, cx);
                self.page_focus(page, cx).contains_focused(window, cx)
            }
            Body::Page(_) | Body::Connecting | Body::Disconnected => false,
        };
        if lost || self.focus.is_focused(window) {
            self.focus_page(window, cx);
        }
    }

    /// Tab or Shift+Tab. In a new window the page has the keyboard for its shortcuts, but
    /// the way through the controls starts at the top.
    fn tab(
        &mut self,
        step: fn(&mut Window, &mut App),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = std::mem::replace(&mut self.tab_start, TabStart::Page);
        if start == TabStart::Window && self.body_focus(cx).is_focused(window) {
            window.blur(cx);
            step(window, cx);
        } else if let Body::Reconnecting(page) = self.body(cx) {
            // Past the controls under the cover; those on the rail are always there.
            let covered = self.page_focus(page, cx);
            step(window, cx);
            while covered.contains_focused(window, cx) {
                step(window, cx);
            }
        } else {
            cx.propagate();
        }
    }

    /// After a control on the bars was used: the pointer leaves the keyboard with the
    /// page, a keyboard user stays on the control.
    fn release_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.last_input_was_keyboard() {
            self.focus_page(window, cx);
        }
    }

    fn go_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.go_to(page));
        self.release_focus(window, cx);
    }

    /// A page shortcut: the keyboard that asked for the page gets it.
    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_start = TabStart::Page;
        self.app.update(cx, |session| session.go_to(page));
        self.focus_page(window, cx);
    }

    fn set_mode(&mut self, mode: UiMode, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.set_mode(mode));
        self.release_focus(window, cx);
    }

    fn zoom(&self, step: ZoomStep, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.zoom(step));
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.model.undo());
        self.release_focus(window, cx);
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.model.redo());
        self.release_focus(window, cx);
    }

    /// Save over the profile that is loaded, or ask for a name when there is none.
    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Before a name is typed for nothing.
        if !matches!(self.app.model(cx).connection(), Connection::Connected(_)) {
            self.app.update(cx, |session| {
                session.model.say_error(top_bar::NOT_CONNECTED);
            });
            return;
        }
        let Some(name) = self.app.model(cx).current_profile().map(str::to_owned) else {
            save::ask_for_name(&self.app, window, cx);
            return;
        };
        let action = self.app.update(cx, |session| {
            save::save_as(&mut session.model, &name, Model::save_profile)
        });
        confirm::resolve(&self.app, action, window, cx);
    }

    /// The dialog of ours that is in front, if one is.
    fn in_front(&self, cx: &App) -> Option<Own> {
        let &(own, depth) = self.own.last()?;
        (self.dialogs.read(cx).open_dialogs() == depth).then_some(own)
    }

    fn opened(&mut self, own: Own, cx: &App) {
        self.own.push((own, self.dialogs.read(cx).open_dialogs()));
    }

    fn show_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let take_tour = cx.listener(|this, (), window, cx| this.take_tour(window, cx));
        let take_tour = move |window: &mut Window, cx: &mut App| take_tour(&(), window, cx);
        dialogs::help::open(&self.app, take_tour, window, cx);
        self.opened(Own::Help, cx);
    }

    /// Start the tour of the graph from wherever the user is, or say what keeps it from starting.
    fn take_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let obstacle = if self.dialogs.read(cx).open_dialogs() > 0 {
            Some("Close this dialog first, then take the tour from Help")
        } else if !matches!(
            self.app.model(cx).connection(),
            Connection::Connected(_) | Connection::Reconnecting(_)
        ) {
            Some("Start the sound engine first, then take the tour from Help")
        } else if !tour::has_room(window, cx) {
            Some("The window is too low for the tour: make it taller or the interface smaller")
        } else {
            None
        };
        if let Some(obstacle) = obstacle {
            dialog::toast(obstacle, ToastTone::Info, cx);
            return;
        }
        self.show_page(Page::Equalize, window, cx);
        self.equalize
            .update(cx, |page, cx| page.take_tour(window, cx));
    }

    fn toggle_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.in_front(cx) {
            Some(Own::Help) => dialog::close(window, cx),
            // In front of another dialog, which waits behind it.
            Some(Own::Quit) | None => self.show_help(window, cx),
        }
    }

    /// Whether the window may close now. With unsaved changes it may not: the user is
    /// asked what to do with them first.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let asked = self.own.iter().any(|(own, _)| *own == Own::Quit);
        match self.app.model(cx).request_quit() {
            QuitDecision::Close => return true,
            QuitDecision::Ask { .. } | QuitDecision::AskSlot(_) if asked => {
                // Asked already: bring the question to the front.
                if self.in_front(cx) == Some(Own::Help) {
                    dialog::close(window, cx);
                }
                return false;
            }
            QuitDecision::Ask {
                suggested_name,
                other_slot,
            } => save::ask_before_quit(&self.app, &suggested_name, other_slot, window, cx),
            QuitDecision::AskSlot(slot) => save::ask_about_slot(&self.app, slot, window, cx),
        }
        self.opened(Own::Quit, cx);
        false
    }

    /// The hint in the status bar is easy to miss, and the sound is not the one on screen:
    /// point at it once for each output that needs its set-up.
    fn toast_setup(&mut self, cx: &mut Context<Self>) {
        let needed = self.app.model(cx).output_setup().is_some();
        if needed && !self.setup_toasted {
            let text = "This output plays without the equalizer until it is set up";
            dialog::toast(text, ToastTone::Warn, cx);
        }
        self.setup_toasted = needed;
    }

    /// An error is easy to miss in the status bar, and a dialog may cover that: show it
    /// as a toast as well.
    fn toast_error(&mut self, cx: &mut Context<Self>) {
        let error = self
            .app
            .model(cx)
            .status()
            .filter(|status| matches!(status.kind, StatusKind::Error))
            .map(|status| status.text.clone());
        // The bar goes on showing the error, so the same one can be news again.
        let again = error.is_some() && !self.status.read(cx).leaves_to_toast();
        if error != self.toasted || again {
            dialog::clear_error_toasts(cx);
            if let Some(text) = &error {
                dialog::toast(text.clone(), ToastTone::Error, cx);
                self.status
                    .update(cx, |bar, cx| bar.leave_to_toast(text.clone(), cx));
            }
            self.toasted = error;
        }
    }

    /// Keep the size of the window in the settings, for the next start.
    pub(crate) fn remember_size(window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |this, window, cx| {
            let (bounds, maximized) = match window.window_bounds() {
                WindowBounds::Maximized(bounds) => (bounds, true),
                WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => {
                    (bounds, false)
                }
            };
            let size = Some(WindowSize {
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
            });
            let prefs = this.app.model(cx).prefs();
            if (prefs.window_size, prefs.maximized) != (size, maximized) {
                this.app.update(cx, |session| {
                    session.model.update_prefs(|prefs| {
                        (prefs.window_size, prefs.maximized) = (size, maximized);
                    });
                });
            }
        })
        .detach();
    }

    fn rail_item(
        label: &'static str,
        glyph: Icon,
        tooltip: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let id = ElementId::from(label);
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let (lit, radius) = (t.accent_ramp.s200, t.radius.card);
        let item = div()
            .id(id)
            .track_focus(&focus)
            .debug_selector(move || format!("rail-{}", label.to_lowercase()))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(t.space.s4)
            .size(t.height.rail_item)
            .rounded(radius)
            .text_spec(t.role(TextRole::RailLabel))
            .cursor_pointer()
            .hover(|s| s.bg(t.accent_tint(Tint::Hover)).text_color(lit))
            .when(on, |s| s.bg(t.accent_tint(Tint::Pressed)).text_color(lit))
            .role(Role::Button)
            .aria_label(SharedString::from(tooltip))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(icon(glyph).size(t.size.icon_nav))
            .child(label)
            .children(kit::focus_ring(&focus, radius, window, cx));
        kit::with_tooltip(item, Some(tooltip.into()), cx)
    }

    fn rail(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.app.read(cx).page();
        let pages = RAIL.map(|(page, glyph, label)| {
            Self::rail_item(
                label,
                glyph,
                label,
                page == current,
                window,
                cx,
                move |this, window, cx| this.go_to(page, window, cx),
            )
        });
        let help = Self::rail_item(
            "Help",
            Icon::Question,
            "Help",
            false,
            window,
            cx,
            |this, window, cx| {
                // First, so that the dialog gives the keyboard back to the page.
                this.release_focus(window, cx);
                this.show_help(window, cx);
            },
        );
        let setup = Self::rail_item(
            "Setup",
            Icon::Gear,
            "Setup",
            current == Page::Setup,
            window,
            cx,
            |this, window, cx| this.go_to(Page::Setup, window, cx),
        );
        let t = cx.theme();
        // It scrolls where the window is too low for it: a large interface size.
        ScrollArea::new("rail")
            .flex_none()
            .w(t.height.rail)
            .border_r(t.size.border)
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.space.s4)
                    .min_h_full()
                    .py(t.space.s10)
                    .children(pages)
                    .child(div().flex_1())
                    .child(help)
                    .child(setup),
            )
    }

    fn page_area(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let area = div().flex_1().min_w_0().min_h_0();
        match self.body(cx) {
            Body::Page(page) => area.child(self.page_view(page)),
            Body::Reconnecting(page) => {
                let t = cx.theme();
                area.relative()
                    .child(
                        div()
                            .size_full()
                            .opacity(t.disabled_opacity)
                            .child(self.page_view(page)),
                    )
                    .child(Self::reconnecting_cover(t))
            }
            Body::Connecting => area
                .flex()
                .items_center()
                .justify_center()
                .debug_selector(|| "connecting".into())
                .child(Spinner::new()),
            Body::Disconnected => area
                .flex()
                .items_center()
                .justify_center()
                .debug_selector(|| "disconnected".into())
                .child(self.start_card(cx)),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top_bar = self.top_bar(window, cx);
        let rail = self.rail(window, cx);
        let page_area = self.page_area(cx);
        let t = cx.theme();
        let (bg, text) = (t.bg, t.role(TextRole::Body));
        let content = div()
            .track_focus(&self.focus)
            .key_context("Shell")
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &Undo, window, cx| this.undo(window, cx)))
            .on_action(cx.listener(|this, _: &Redo, window, cx| this.redo(window, cx)))
            .on_action(cx.listener(|this, _: &SaveProfile, window, cx| {
                this.save_profile(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowEqualize, window, cx| {
                this.show_page(Page::Equalize, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowEffects, window, cx| {
                this.show_page(Page::Effects, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowMixer, window, cx| {
                this.show_page(Page::Mixer, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowPresets, window, cx| {
                this.show_page(Page::Presets, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSetup, window, cx| {
                this.show_page(Page::Setup, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                this.tab(Window::focus_next, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                this.tab(Window::focus_prev, window, cx);
            }))
            .child(top_bar)
            .child(div().flex().flex_1().min_h_0().child(rail).child(page_area))
            .child(self.status.clone());
        div()
            // A shortcut needs a context to be found in, also from inside a dialog.
            .key_context("Window")
            .capture_key_down(dialog::key_pressed)
            .capture_key_up(dialog::key_released)
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.tab_start = TabStart::Page))
            .relative()
            .size_full()
            .bg(bg)
            .text_spec(text)
            .on_action(cx.listener(|this, _: &ToggleHelp, window, cx| {
                this.toggle_help(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(ZoomStep::In, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(ZoomStep::Out, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(ZoomStep::Reset, cx)))
            .on_action(cx.listener(|this, _: &chrome::CloseWindow, window, cx| {
                if this.may_close(window, cx) {
                    window.remove_window();
                }
            }))
            .child(content)
            // Above the page, so that dialogs and toasts cover everything.
            .child(self.dialogs.clone())
            // Last: the edges answer before whatever lies under them.
            .children(chrome::resize_strips(window, cx))
    }
}

// After the shortcut macro, which the tests use.
#[cfg(test)]
mod tests;
