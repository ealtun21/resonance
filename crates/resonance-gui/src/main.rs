// A GUI-subsystem program on Windows: no console window behind the app.
// `--dump-iconset` still works there, as it only writes files.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod curve;
mod dialogs;
mod gallery;
mod icon;
mod icons;
mod kit;
mod model;
mod pages;
mod shell;
#[cfg(test)]
mod testing;
mod theme;

use std::cell::Cell;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, Pixels, Size, TitlebarOptions,
    WindowBounds, WindowDecorations, WindowOptions, actions, px, size,
};

use app::AppHandle;
use model::prefs::{Page, Prefs};
use model::profiles::with_causes;
use model::session::Startup;
use model::startup::{self, Instance, RunMode};
use shell::{Opened, Shell};
use theme::Theme;

const DEFAULT_SIZE: Size<Pixels> = size(px(1240.0), px(760.0));
const MIN_SIZE: Size<Pixels> = size(px(720.0), px(480.0));
/// Room for the title bar that Windows draws above the size we ask for.
const OS_TITLE_BAR: Pixels = px(if cfg!(target_os = "windows") {
    40.0
} else {
    0.0
});
/// Also the name of the desktop file, which is where a Wayland desktop finds the icon.
const APP_ID: &str = "io.github.ealtun21.Resonance";
/// Pixels of the window icon (X11; other systems take it from the bundle or the exe).
const WINDOW_ICON: u32 = 128;
const ICONSET_FLAG: &str = "--dump-iconset";
const GALLERY_ENVS: [&str; 2] = ["RESONANCE_KIT_GALLERY", "RESONANCE_ICON_GALLERY"];
const SIZE_ENV: &str = "RESONANCE_WINDOW_SIZE";
const OPEN_ENV: &str = "RESONANCE_OPEN";
const OPEN_NAMES: &str = "settings, help, manage, browse, customize, load-preset, load-ir, \
                          load-measurement, import-target, export, confirm";
/// How often the window looks for a second launch asking it to come forward.
const RAISE_POLL: Duration = Duration::from_millis(250);

actions!(resonance, [Quit]);

fn main() -> ExitCode {
    // First, and without the UI framework: the packaging scripts call it where there
    // is no display.
    let args: Vec<OsString> = std::env::args_os().collect();
    if let Some(flag) = args.iter().position(|arg| arg == ICONSET_FLAG) {
        return dump_iconset(args.get(flag + 1));
    }
    if GALLERY_ENVS
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        run(gallery::open);
        return ExitCode::SUCCESS;
    }
    let startup = Startup::from_env();
    let instance = match startup.run {
        // Sample data is not the app: it neither stands in for a running one nor raises it.
        RunMode::Demo => None,
        RunMode::Normal | RunMode::NoAutostart => match startup::acquire_instance() {
            Instance::Only(guard) => Some(guard),
            Instance::AlreadyRunning => {
                eprintln!("GUI: already running; asked its window to come forward");
                return ExitCode::SUCCESS;
            }
            Instance::Unchecked(error) => {
                eprintln!("GUI: singleton check failed ({error}); continuing without it");
                None
            }
        },
    };
    let single = instance.is_some();
    let exit = Rc::new(Cell::new(ExitCode::SUCCESS));
    let outcome = Rc::clone(&exit);
    run(move |cx| open_app(startup, single, outcome, cx));
    drop(instance);
    exit.get()
}

/// `--dump-iconset <dir>`: write the icon files a macOS or Windows package is built from.
fn dump_iconset(dir: Option<&OsString>) -> ExitCode {
    let Some(dir) = dir else {
        eprintln!("{ICONSET_FLAG} requires a path argument");
        return ExitCode::from(2);
    };
    let wrote = |path: &Path, size: u32| println!("wrote {} ({size}×{size})", path.display());
    match icon::write_iconset(Path::new(dir), wrote) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", with_causes(&error));
            ExitCode::FAILURE
        }
    }
}

fn run(open: impl FnOnce(&mut App) + 'static) {
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            if let Err(error) = theme::init(Theme::default(), cx) {
                eprintln!("resonance-gui: loading the embedded fonts failed: {error:#}");
            }
            kit::init(cx);
            open(cx);
        });
}

/// The menu at the top of a Mac's screen. Quitting asks about unsaved changes, as the close
/// button does.
fn app_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| {
        // The window is busy while it dispatches the key.
        cx.defer(|cx| {
            let Some(window) = cx.windows().first().copied() else {
                cx.quit();
                return;
            };
            // Closed in between is as good.
            let _closed = window.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(kit::chrome::CloseWindow), cx);
            });
        });
    });
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus([Menu::new("Resonance").items([MenuItem::action("Quit Resonance", Quit)])]);
}

/// `exit` is what the program ends with once the window is gone, or never came.
fn open_app(mut startup: Startup, single: bool, exit: Rc<Cell<ExitCode>>, cx: &mut App) {
    if cfg!(target_os = "macos") {
        app_menu(cx);
    }
    let opened = std::env::var(OPEN_ENV)
        .ok()
        .and_then(|name| opened(&name, &mut startup));
    let forced_size = std::env::var(SIZE_ENV)
        .ok()
        .and_then(|text| gallery::parse_size(&text));
    let app = AppHandle::start(&startup, cx);
    let size = forced_size
        .or_else(|| remembered_size(app.model(cx).prefs()))
        .unwrap_or(DEFAULT_SIZE);
    let bounds = Bounds::centered(None, size, cx);
    // A window that does not fit the screen would start with its edges cut off (on a laptop
    // at 150 % scale the title bar and the status bar): fill the screen instead.
    let fits = cx
        .primary_display()
        .is_none_or(|display| fits(size, display.visible_bounds().size));
    let maximized = forced_size.is_none() && (app.model(cx).prefs().maximized || !fits);
    let options = WindowOptions {
        window_bounds: Some(if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        titlebar: Some(TitlebarOptions {
            title: Some("Resonance".into()),
            // macOS draws its traffic lights on our bar. Windows keeps its own title
            // bar and caption buttons, and our bar below it only moves the window.
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(shell::traffic_lights(cx)),
        }),
        app_id: Some(APP_ID.into()),
        window_min_size: Some(MIN_SIZE),
        window_decorations: Some(WindowDecorations::Client),
        icon: icon::image(WINDOW_ICON).map(Arc::new),
        ..WindowOptions::default()
    };
    let window = cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new(app, window, cx));
        shell.update(cx, |shell, cx| {
            // A size forced for one run is not the size to come back to.
            if forced_size.is_none() {
                Shell::remember_size(window, cx);
            }
            if let Some(opened) = opened {
                shell.open(opened, window, cx);
            }
        });
        shell
    });
    // Closing the window ends the program, also where an app can live on without one.
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let window = match window.await {
            Ok(window) => window,
            Err(error) => {
                let why = format!("{error:#}").replace('\n', " ");
                eprintln!("GUI: the window could not be opened: {why}");
                exit.set(ExitCode::FAILURE);
                cx.update(|cx| cx.quit());
                return;
            }
        };
        if !single {
            // Without the instance lock nobody is told to raise this window.
            return;
        }
        loop {
            cx.background_executor().timer(RAISE_POLL).await;
            // An error means the window is gone.
            if startup::take_raise()
                && window
                    .update(cx, |_, window, _| window.activate_window())
                    .is_err()
            {
                return;
            }
        }
    })
    .detach();
}

/// Whether a window of `size`, with the title bar the system adds, fits into `room`.
fn fits(size: Size<Pixels>, room: Size<Pixels>) -> bool {
    size.width <= room.width && size.height + OS_TITLE_BAR <= room.height
}

/// The size the window had when it was last closed, if it is still a usable one.
fn remembered_size(prefs: &Prefs) -> Option<Size<Pixels>> {
    let saved = prefs.window_size?;
    Some(size(
        px(saved.width).max(MIN_SIZE.width),
        px(saved.height).max(MIN_SIZE.height),
    ))
}

/// What `RESONANCE_OPEN=name` shows at startup.
fn opened(name: &str, startup: &mut Startup) -> Option<Opened> {
    // The old settings dialog is the Setup page now.
    if name == "settings" {
        startup.forced.page = Some(Page::Setup);
        return None;
    }
    let opened = Opened::named(name);
    if opened.is_none() {
        eprintln!("GUI: {OPEN_ENV}={name} is not one of: {OPEN_NAMES}");
    }
    // Its yes button deletes a profile: only where nothing is sent to a daemon.
    opened.filter(|opened| *opened != Opened::Confirm || startup.run == RunMode::Demo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::prefs::WindowSize;
    use crate::model::session::Session;

    #[gpui::test]
    fn quitting_from_the_menu_asks_about_unsaved_changes(cx: &mut gpui::TestAppContext) {
        let app = testing::app(cx, Session::sample());
        cx.update(app_menu);
        let (_shell, cx) = cx.add_window_view(|window, cx| Shell::new(app.clone(), window, cx));
        cx.run_until_parked();
        testing::click(cx, "power");
        cx.simulate_keystrokes("cmd-q");
        cx.run_until_parked();
        assert!(testing::shown(cx, "profile-name"));
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
        cx.simulate_keystrokes("escape");

        testing::click(cx, "power");
        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        cx.update(|_, cx| cx.dispatch_action(&Quit));
        cx.run_until_parked();
        assert!(
            testing::shown(cx, "profile-name"),
            "undone is still unsaved"
        );
    }

    #[test]
    fn a_window_taller_than_the_screen_does_not_fit() {
        // The room a 1080p laptop at 150 % scale leaves above its taskbar.
        let room = size(px(1280.0), px(680.0));
        assert!(!fits(DEFAULT_SIZE, room));
        assert!(fits(MIN_SIZE, room));
        assert!(fits(DEFAULT_SIZE, size(px(1920.0), px(1040.0))));
    }

    #[test]
    fn a_remembered_size_never_goes_below_the_minimum() {
        let mut prefs = Prefs::default();
        assert_eq!(remembered_size(&prefs), None);
        prefs.window_size = Some(WindowSize {
            width: 1500.0,
            height: 100.0,
        });
        assert_eq!(
            remembered_size(&prefs),
            Some(size(px(1500.0), MIN_SIZE.height))
        );
    }
}
