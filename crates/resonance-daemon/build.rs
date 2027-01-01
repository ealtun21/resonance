//! Embeds the Windows file properties.

#[path = "../../contrib/windows/resource.rs"]
mod resource;

fn main() -> std::io::Result<()> {
    resource::embed(
        "resonanced",
        "Resonance audio equalizer background service",
        // Task Manager lists the daemon under Startup apps.
        Some("resonance.ico"),
    )
}
