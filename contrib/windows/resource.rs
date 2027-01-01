//! Shared by the build scripts of the five executables: on Windows targets, embeds the version
//! information (and the icon) that Explorer shows in a file's properties.

use std::path::Path;
use std::{env, fs, io};

/// This file's folder.
const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../contrib/windows");

/// `name` is the executable without `.exe`; `description` is what Task Manager calls it;
/// `icon` is a file in this folder.
pub(crate) fn embed(name: &str, description: &str, icon: Option<&str>) -> io::Result<()> {
    println!("cargo::rerun-if-changed=../../contrib/windows/resource.rs");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return Ok(());
    }
    let icon = icon.map_or_else(String::new, |file| {
        println!("cargo::rerun-if-changed={FOLDER}/{file}");
        // A resource script treats a backslash in a string as an escape. Id 1 is the one gpui
        // loads for its windows.
        format!("1 ICON \"{}/{file}\"\n", FOLDER.replace('\\', "/"))
    });
    let version = env!("CARGO_PKG_VERSION");
    let numeric = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    let licence = env!("CARGO_PKG_LICENSE");
    // 0x40004 is VOS_NT_WINDOWS32, 1 is VFT_APP, 0x409/1200 is US English in UTF-16.
    let script = format!(
        r#"{icon}1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Resonance"
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "{name}"
      VALUE "LegalCopyright", "Copyright Resonance contributors, licensed under {licence}"
      VALUE "OriginalFilename", "{name}.exe"
      VALUE "ProductName", "Resonance"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out_dir = env::var("OUT_DIR").map_err(io::Error::other)?;
    let path = Path::new(&out_dir).join("resonance.rc");
    fs::write(&path, script)?;
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .map_err(io::Error::other)
}
