//! The brand icon as pixels: the window icon and the files of `--dump-iconset`. One picture
//! of `contrib/io.github.ealtun21.Resonance.svg`, scaled to the size asked for, so the app
//! reads the same everywhere.

use std::path::{Path, PathBuf};

use image::RgbaImage;

/// The files Apple's `iconutil` expects in an `.iconset`: pixel size and name.
pub(crate) const ICONSET: [(u32, &str); 10] = [
    (16, "icon_16x16.png"),
    (32, "icon_16x16@2x.png"),
    (32, "icon_32x32.png"),
    (64, "icon_32x32@2x.png"),
    (128, "icon_128x128.png"),
    (256, "icon_128x128@2x.png"),
    (256, "icon_256x256.png"),
    (512, "icon_256x256@2x.png"),
    (512, "icon_512x512.png"),
    (1024, "icon_512x512@2x.png"),
];

#[derive(Debug, thiserror::Error)]
pub(crate) enum IconError {
    #[error("failed to create {path}")]
    Folder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write {path}")]
    File {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
}

/// The SVG at 1024 px:
/// `rsvg-convert -w 1024 contrib/io.github.ealtun21.Resonance.svg -o crates/resonance-gui/assets/icon.png`
const PICTURE: &[u8] = include_bytes!("../assets/icon.png");

/// The icon at `size` x `size` pixels.
pub(crate) fn image(size: u32) -> Option<RgbaImage> {
    let full = image::load_from_memory_with_format(PICTURE, image::ImageFormat::Png).ok()?;
    Some(image::imageops::resize(
        &full.into_rgba8(),
        size,
        size,
        image::imageops::FilterType::Triangle,
    ))
}

/// Write the ten files of [`ICONSET`] into `dir`; `wrote` hears of each one.
pub(crate) fn write_iconset(
    dir: &Path,
    mut wrote: impl FnMut(&Path, u32),
) -> Result<(), IconError> {
    std::fs::create_dir_all(dir).map_err(|source| IconError::Folder {
        path: dir.to_owned(),
        source,
    })?;
    for (size, name) in ICONSET {
        let path = dir.join(name);
        if let Some(picture) = image(size) {
            picture.save(&path).map_err(|source| IconError::File {
                path: path.clone(),
                source,
            })?;
        }
        wrote(&path, size);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_is_opaque_inside_and_clear_at_the_corners() {
        let icon = image(64).expect("the picture decodes");
        assert_eq!(icon.dimensions(), (64, 64));
        let alpha = |x, y| icon.get_pixel(x, y).0[3];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(63, 63), 0);
        assert_eq!(alpha(32, 32), 255);
    }

    #[test]
    fn the_iconset_has_the_ten_files_iconutil_wants() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut seen = Vec::new();
        write_iconset(dir.path(), |path, size| seen.push((path.to_owned(), size)))
            .expect("written");
        assert_eq!(seen.len(), ICONSET.len());
        for (path, size) in seen {
            assert_eq!(image::image_dimensions(&path).expect("a png"), (size, size));
        }
        assert!(dir.path().join("icon_512x512@2x.png").is_file());
    }
}
