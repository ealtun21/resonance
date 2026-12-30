mod curve;
mod model;

use gpui::{App, Context, Window, WindowOptions, div, prelude::*, rgb};

struct Hello;

impl Render for Hello {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x0020_2020))
            .text_color(rgb(0x00ff_ffff))
            .child("hello")
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Hello))
            .detach_and_log_err(cx);
    });
}
