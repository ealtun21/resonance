//! For gpui tests of pages and dialogs: a headless window with one view and the dialog
//! layer above it, on a session without threads, and the usual ways to poke at it.

use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, KeyUpEvent, Keystroke, Modifiers, Pixels,
    Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
};

use crate::app::AppHandle;
use crate::kit::{self, DialogLayer};
use crate::model::session::Session;
use crate::theme::{self, ActiveTheme, TextRole, TextStyleExt, Theme};

struct Host<V> {
    view: Entity<V>,
    dialogs: Entity<DialogLayer>,
}

impl<V: Render> Render for Host<V> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .relative()
            .size_full()
            .bg(t.bg)
            .text_spec(t.role(TextRole::Body))
            .child(self.view.clone())
            .child(self.dialogs.clone())
    }
}

/// The theme, the kit bindings and a handle on `session`.
pub(crate) fn app(cx: &mut TestAppContext, session: Session) -> AppHandle {
    cx.update(|cx| {
        theme::init(Theme::default(), cx).expect("fonts");
        kit::init(cx);
        AppHandle::test(session, cx)
    })
}

/// A test window that shows the view `build` makes: `testing::open(cx, session, Mixer::new)`.
pub(crate) fn open<V: Render>(
    cx: &mut TestAppContext,
    session: Session,
    build: impl FnOnce(AppHandle, &mut Window, &mut Context<V>) -> V,
) -> (AppHandle, Entity<V>, &mut VisualTestContext) {
    let app = app(cx, session);
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        view: cx.new(|cx| build(app.clone(), window, cx)),
        dialogs: cx.new(DialogLayer::new),
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let view = host.read_with(cx, |host, _| host.view.clone());
    (app, view, cx)
}

/// Where the element marked `.debug_selector(|| selector.into())` was drawn.
pub(crate) fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element marked {selector}"))
}

pub(crate) fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

pub(crate) fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
}

/// A full key press: gpui clicks a focused control on the release of Enter or Space.
pub(crate) fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("keystroke"),
    });
}

/// Set for a test that runs alone in a child process, with folders of its own.
pub(crate) const ISOLATED_ENV: &str = "RESONANCE_TEST_ISOLATED";

/// Runs [`sandbox`] before `main`. The environment may only change while the process has one
/// thread, and the test harness starts its threads before any test could do it.
#[used]
#[cfg_attr(
    target_vendor = "apple",
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
#[cfg_attr(
    not(any(target_vendor = "apple", windows)),
    unsafe(link_section = ".init_array")
)]
#[expect(
    unsafe_code,
    reason = "the only way to run code before the threads of the test harness exist"
)]
static BEFORE_MAIN: extern "C" fn() = sandbox;

/// Points the home, settings, data and cache folders at a place of this run that nothing
/// creates, so that no test reads or writes the real ones.
extern "C" fn sandbox() {
    if std::env::var_os(ISOLATED_ENV).is_some() {
        return;
    }
    let root = std::env::temp_dir().join(format!("resonance-gui-test-{}", std::process::id()));
    let folders = [
        ("HOME", root.clone()),
        ("XDG_CONFIG_HOME", root.join("config")),
        ("XDG_DATA_HOME", root.join("data")),
        ("XDG_CACHE_HOME", root.join("cache")),
    ];
    for (name, folder) in folders {
        #[expect(unsafe_code, reason = "`set_var` is unsafe since the 2024 edition")]
        // SAFETY: `main` has not started, so no other thread exists that could read the
        // environment at the same time.
        unsafe {
            std::env::set_var(name, folder);
        }
    }
}

#[test]
fn tests_do_not_see_the_real_folders_of_the_user() {
    use resonance_ipc::paths;
    let temp = std::env::temp_dir();
    let folders = [
        paths::config_dir(),
        paths::user_curve_dir(),
        paths::curve_cache_dir(),
        crate::model::browser::home_dir(),
    ];
    for folder in folders {
        assert!(folder.starts_with(&temp), "{}", folder.display());
    }
}
