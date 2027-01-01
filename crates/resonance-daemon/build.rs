//! Embeds the Windows file properties.

#[path = "../../contrib/windows/resource.rs"]
mod resource;

fn main() -> std::io::Result<()> {
    resource::embed(
        "resonanced",
        "Resonance audio equalizer background service",
        None,
    )
}
