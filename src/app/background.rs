//! Background image decoding (runs on a background thread).

use std::path::Path;
use std::time::SystemTime;

use anyhow::Context as _;
use gpui::RenderImage;

/// Larger images are scaled down: GPU textures have size limits, and a wallpaper bigger
/// than any screen only costs memory.
const MAX_SIDE: u32 = 4096;

/// What identifies a loaded image: its path and modification time.
pub type ImageStamp = (std::path::PathBuf, Option<SystemTime>);

pub fn stamp(path: &Path) -> ImageStamp {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    (path.to_path_buf(), modified)
}

pub fn decode(path: &Path) -> anyhow::Result<RenderImage> {
    let image = image::ImageReader::open(path)
        .context("cannot open the file")?
        .with_guessed_format()
        .context("cannot read the file")?
        .decode()
        .context("unsupported or corrupt image")?;
    let image = if image.width() > MAX_SIDE || image.height() > MAX_SIDE {
        image.thumbnail(MAX_SIDE, MAX_SIDE)
    } else {
        image
    };
    let mut pixels = image.into_rgba8();
    // GPUI textures are BGRA.
    for p in pixels.pixels_mut() {
        p.0.swap(0, 2);
    }
    Ok(RenderImage::new(vec![image::Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_png_and_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!("fenstr-bg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("red.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255]))
            .save(&png)
            .unwrap();
        let decoded = decode(&png).unwrap();
        let size = decoded.size(0);
        assert_eq!((size.width.0, size.height.0), (3, 2));
        assert_eq!(
            &decoded.as_bytes(0).unwrap()[..4],
            &[0, 0, 255, 255],
            "BGRA"
        );

        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(decode(&bad).is_err());
        assert!(decode(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
