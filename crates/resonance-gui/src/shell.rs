//! The window: top bar, rail, page area and status bar, with the dialog layer above them.

use gpui::{
    AnyView, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    Render, Role, SharedString, Stateful, Window, div, prelude::*,
};

use crate::app::AppHandle;
use crate::dialogs;
use crate::icons::{Icon, icon};
use crate::kit::{self, DialogLayer, EmptyState, Segmented, Spinner, chrome};
use crate::model::browser::{ExportSource, Purpose};
use crate::model::event::Changes;
use crate::model::prefs::{Page, UiMode};
use crate::model::{Connection, StatusKind, format};
use crate::pages::effects::Effects;
use crate::pages::equalize::Equalize;
use crate::pages::mixer::Mixer;
use crate::pages::presets::Presets;
use crate::pages::setup::Setup;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint};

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

/// The levels in the status bar. A view of its own, so that a meter frame redraws these
/// few words and nothing else.
struct Levels {
    app: AppHandle,
}

impl Levels {
    fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        cx.observe(app.meters(), |_, _, cx| cx.notify()).detach();
        Self { app }
    }
}

impl Render for Levels {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let meters = self.app.meters().read(cx);
        let frame = &meters.frame.meters;
        let (lamp, lamp_color) = if meters.clipping {
            ("CLIP", t.cut)
        } else {
            ("OK", t.boost)
        };
        div()
            .debug_selector(|| "levels".into())
            .flex()
            .flex_none()
            .gap(t.space.s12)
            .text_spec(t.role(TextRole::MonoSmall))
            .child(format!("in {}", format::level(frame.in_peak)))
            .child(format!("out {}", format::level(frame.out_peak)))
            .child(format!("dsp {}", format::load(frame.dsp_load)))
            .child(div().text_color(lamp_color).child(lamp))
    }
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
    levels: Entity<Levels>,
    dialogs: Entity<DialogLayer>,
}

impl Shell {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.subscribe_in(window, cx, |this, changes, window, cx| {
            if changes.intersects(Changes::CONNECTION | Changes::PREFS | Changes::STATUS) {
                cx.notify();
            }
            // The page area may have changed hands.
            if changes.contains(Changes::CONNECTION) && this.focus.is_focused(window) {
                this.focus_page(window, cx);
            }
        })
        .detach();
        // A closed text field or a removed control leaves nothing focused, and then no
        // shortcut reaches the page.
        cx.on_focus_lost(window, Self::focus_page).detach();
        let mut shell = Self {
            focus: cx.focus_handle(),
            equalize: cx.new(|cx| Equalize::new(app.clone(), window, cx)),
            effects: cx.new(|cx| Effects::new(app.clone(), window, cx)),
            mixer: cx.new(|cx| Mixer::new(app.clone(), window, cx)),
            presets: cx.new(|cx| Presets::new(app.clone(), window, cx)),
            setup: cx.new(|cx| Setup::new(app.clone(), window, cx)),
            levels: cx.new(|cx| Levels::new(app.clone(), cx)),
            dialogs: cx.new(DialogLayer::new),
            app,
        };
        shell.focus_page(window, cx);
        shell
    }

    /// Show one of the dialogs, as `RESONANCE_OPEN` asks.
    pub(crate) fn open(&self, what: Opened, window: &mut Window, cx: &mut App) {
        let app = &self.app;
        match what {
            Opened::Help => dialogs::help::open(app, window, cx),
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
            (Connection::Connected(_) | Connection::Reconnecting(_), page)
            // Setup has the daemon controls: it works without a daemon.
            | (Connection::Connecting | Connection::Disconnected, page @ Page::Setup) => {
                Body::Page(page)
            }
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

    /// Give the keyboard to the page on screen, so that its shortcuts work.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match self.body(cx) {
            Body::Page(Page::Equalize) => self.equalize.focus_handle(cx),
            Body::Page(Page::Effects) => self.effects.focus_handle(cx),
            Body::Page(Page::Mixer) => self.mixer.focus_handle(cx),
            Body::Page(Page::Presets) => self.presets.focus_handle(cx),
            Body::Page(Page::Setup) => self.setup.focus_handle(cx),
            Body::Connecting | Body::Disconnected => self.focus.clone(),
        };
        window.focus(&focus, cx);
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

    fn set_mode(&mut self, mode: UiMode, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.set_mode(mode));
        self.release_focus(window, cx);
    }

    fn top_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s14)
            .h(t.height.top_bar)
            .px(t.space.card_x)
            .border_b(t.size.border)
            .border_color(t.border);
        let brand = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s9)
            .text_spec(t.role(TextRole::Wordmark))
            .child(icon(Icon::BrandWave).size(t.size.icon_nav).color(t.accent))
            .child("Resonance");
        let selected = match self.app.read(cx).mode() {
            UiMode::Simple => 0,
            UiMode::Advanced => 1,
        };
        let mode = Segmented::new("mode", selected)
            .label("Mode")
            .option("Simple")
            .option("Advanced")
            .on_change(cx.listener(|this, index: &usize, window, cx| {
                let mode = if *index == 0 {
                    UiMode::Simple
                } else {
                    UiMode::Advanced
                };
                this.set_mode(mode, window, cx);
            }));
        chrome::drag_region("top-bar", bar, window, cx)
            .child(brand)
            .child(div().flex_1())
            .child(chrome::no_drag(
                div().debug_selector(|| "mode".into()).child(mode),
            ))
            .child(chrome::WindowButtons)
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
            .gap(t.space.s3)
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
                dialogs::help::open(&this.app, window, cx);
            },
        );
        let setup = Self::rail_item(
            "Setup",
            Icon::Gear,
            "Settings",
            current == Page::Setup,
            window,
            cx,
            |this, window, cx| this.go_to(Page::Setup, window, cx),
        );
        let t = cx.theme();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(t.space.s4)
            .w(t.height.rail)
            .py(t.space.s10)
            .border_r(t.size.border)
            .border_color(t.border)
            .children(pages)
            .child(div().flex_1())
            .child(help)
            .child(setup)
    }

    fn page_area(&self, cx: &App) -> impl IntoElement + use<> {
        let area = div().flex_1().min_w_0().min_h_0();
        match self.body(cx) {
            Body::Page(page) => area.child(self.page_view(page)),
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
                .child(
                    EmptyState::new(Icon::Plugs, "Resonance is not running")
                        .hint("Start the daemon from Setup, or with: resonanced"),
                ),
        }
    }

    fn status_bar(&self, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let model = self.app.model(cx);
        let connection = match model.connection() {
            Connection::Connecting => "Connecting…",
            Connection::Connected(_) => "Connected",
            Connection::Reconnecting(_) => "Reconnecting…",
            Connection::Disconnected => "Not connected",
        };
        let status = model.status().map(|status| {
            let color = match status.kind {
                StatusKind::Info => t.neutral.s200,
                StatusKind::Error => t.cut,
            };
            div()
                .debug_selector(|| "status".into())
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(status.text.clone())
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .h(t.height.status)
            .px(t.space.card_x)
            .border_t(t.size.border)
            .border_color(t.border)
            .text_spec(t.role(TextRole::Caption))
            .child(div().flex_none().child(connection))
            .children(status)
            .child(div().flex_1())
            .children(model.state().map(|_| self.levels.clone()))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (bg, text) = (t.bg, t.role(TextRole::Body));
        let content = div()
            .track_focus(&self.focus)
            .key_context("Shell")
            .size_full()
            .flex()
            .flex_col()
            .child(self.top_bar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(window, cx))
                    .child(self.page_area(cx)),
            )
            .child(self.status_bar(cx));
        div()
            .relative()
            .size_full()
            .bg(bg)
            .text_spec(text)
            .child(content)
            // Last, so that dialogs and toasts cover everything.
            .child(self.dialogs.clone())
    }
}

#[cfg(test)]
mod tests;
