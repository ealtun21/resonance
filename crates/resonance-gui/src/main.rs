mod app;
mod curve;
mod dialogs;
mod gallery;
mod icons;
mod kit;
mod model;
mod pages;
mod shell;
#[cfg(test)]
mod testing;
mod theme;

use gpui::{
    App, AppContext, Bounds, Pixels, Size, TaskExt, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

use app::AppHandle;
use model::prefs::Page;
use model::session::Startup;
use model::startup::RunMode;
use shell::{Opened, Shell};
use theme::Theme;

const DEFAULT_SIZE: Size<Pixels> = size(px(1240.0), px(760.0));
const MIN_SIZE: Size<Pixels> = size(px(720.0), px(480.0));
/// Also the name of the desktop file, which is where the desktop finds the icon.
const APP_ID: &str = "io.github.ealtun21.Resonance";
const SIZE_ENV: &str = "RESONANCE_WINDOW_SIZE";
const OPEN_ENV: &str = "RESONANCE_OPEN";
const OPEN_NAMES: &str = "settings, help, manage, browse, customize, load-preset, load-ir, \
                          load-measurement, import-target, export, confirm";

fn main() {
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(|cx: &mut App| {
            if let Err(error) = theme::init(Theme::default(), cx) {
                eprintln!("resonance-gui: loading the embedded fonts failed: {error:#}");
            }
            kit::init(cx);
            if std::env::var_os("RESONANCE_KIT_GALLERY").is_some() {
                gallery::open(cx);
                return;
            }
            open_app(cx);
        });
}

fn open_app(cx: &mut App) {
    let mut startup = Startup::from_env();
    let opened = std::env::var(OPEN_ENV)
        .ok()
        .and_then(|name| opened(&name, &mut startup));
    let size = std::env::var(SIZE_ENV)
        .ok()
        .and_then(|text| gallery::parse_size(&text))
        .unwrap_or(DEFAULT_SIZE);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: Some(TitlebarOptions {
            title: Some("Resonance".into()),
            ..TitlebarOptions::default()
        }),
        app_id: Some(APP_ID.into()),
        window_min_size: Some(MIN_SIZE),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    };
    let app = AppHandle::start(&startup, cx);
    cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new(app, window, cx));
        if let Some(opened) = opened {
            shell.update(cx, |shell, cx| shell.open(opened, window, cx));
        }
        shell
    })
    .detach_and_log_err(cx);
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
