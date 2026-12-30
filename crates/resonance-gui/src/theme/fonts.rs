//! The embedded faces: Inter for text, `JetBrains Mono` for numbers (fixed-pitch, so its
//! figures are tabular by construction).

use std::borrow::Cow;

use gpui::App;

/// Family name of the text face.
pub(crate) const UI: &str = "Inter";
/// Family name of the number face.
pub(crate) const MONO: &str = "JetBrains Mono";

const FACES: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Medium.ttf"),
];

/// Registers the embedded faces with the text system.
pub(crate) fn register(cx: &App) -> gpui::Result<()> {
    cx.text_system()
        .add_fonts(FACES.into_iter().map(Cow::Borrowed).collect())
}
