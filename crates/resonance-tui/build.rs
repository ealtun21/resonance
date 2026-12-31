//! Embeds the Windows file properties.

#[path = "../../contrib/windows/resource.rs"]
mod resource;

fn main() -> std::io::Result<()> {
    resource::embed(
        "resonance-tui",
        "Resonance audio equalizer terminal interface",
        None,
    )
}
