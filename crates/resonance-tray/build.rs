//! Embeds the Windows file properties.

#[path = "../../contrib/windows/resource.rs"]
mod resource;

fn main() -> std::io::Result<()> {
    resource::embed(
        "resonance-tray",
        "Resonance audio equalizer tray icon",
        Some("resonance.ico"),
    )
}
