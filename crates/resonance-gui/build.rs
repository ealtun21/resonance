//! Embeds the Windows file properties.

#[path = "../../contrib/windows/resource.rs"]
mod resource;

fn main() -> std::io::Result<()> {
    resource::embed(
        "resonance-gui",
        "Resonance audio equalizer",
        Some("resonance.ico"),
    )
}
