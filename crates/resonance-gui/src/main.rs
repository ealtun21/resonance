mod curve;
mod gallery;
mod icons;
mod kit;
mod model;
mod theme;

use gpui::{App, Context, Window, WindowOptions, div, prelude::*};

use theme::{ActiveTheme, TextRole, TextStyleExt, Theme};

struct Placeholder;

impl Render for Placeholder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(t.space.s9)
            .bg(t.bg)
            .text_spec(t.role(TextRole::Wordmark))
            .child(
                icons::icon(icons::Icon::BrandWave)
                    .size(t.size.icon_nav)
                    .color(t.accent),
            )
            .child("Resonance")
    }
}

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
            cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Placeholder))
                .detach_and_log_err(cx);
        });
}
