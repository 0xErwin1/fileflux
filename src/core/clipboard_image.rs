//! The PNG a copied image file is also put on the clipboard as.
//!
//! Browsers, chat applications and image editors paste an image from
//! `image/png`, not from the file list a file manager offers. When Copy takes
//! exactly one image, the explorer puts its PNG next to the files; this
//! module decides which files qualify and produces those bytes. It reads the
//! file, so callers run it off the UI thread.

use std::path::Path;

/// Files larger than this are copied as files only.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Images with more pixels than this are copied as files only: the decoded
/// image and its PNG would take hundreds of megabytes.
pub const MAX_PIXELS: u64 = 64_000_000;

/// The extensions of the image formats Fileflux decodes.
const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// The first bytes of every PNG file.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Whether `path` names an image Copy can also put on the clipboard as PNG,
/// judged by its extension alone.
pub fn is_clipboard_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// The image at `path` as PNG bytes, upright as the viewer shows it. A PNG
/// file is passed through unchanged. `None` when the file is missing, not a
/// regular file, larger than [`MAX_FILE_BYTES`] or [`MAX_PIXELS`], or not a
/// decodable image.
pub fn png_for_clipboard(path: &Path) -> Option<Vec<u8>> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let reader = || {
        image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
    };
    let (width, height) = reader()?.into_dimensions().ok()?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    if bytes.starts_with(&PNG_SIGNATURE) {
        return Some(bytes);
    }
    let mut decoder = reader()?.into_decoder().ok()?;
    let orientation = image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let mut png = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A directory of its own under the temporary directory, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fileflux-clipboard-image-{name}-{}",
                std::process::id()
            ));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).expect("scratch directory is created");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn picture(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 40) as u8, (y * 40) as u8, 200])
        })
    }

    #[test]
    fn image_extensions_qualify_in_any_case() {
        for name in ["a.png", "a.JPG", "a.jpeg", "a.webp", "a.gif", "a.Bmp"] {
            assert!(is_clipboard_image(Path::new(name)), "{name}");
        }
        for name in ["a.pdf", "a.svg", "a", "png", "a.png.txt"] {
            assert!(!is_clipboard_image(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn a_png_file_is_passed_through_unchanged() {
        let scratch = Scratch::new("png");
        let path = scratch.0.join("shot.png");
        picture(3, 2).save(&path).expect("png is written");
        let written = std::fs::read(&path).expect("png is read");

        assert_eq!(png_for_clipboard(&path), Some(written));
    }

    #[test]
    fn a_jpeg_becomes_a_png_of_the_same_size() {
        let scratch = Scratch::new("jpeg");
        let path = scratch.0.join("photo.jpg");
        picture(5, 4).save(&path).expect("jpeg is written");

        let png = png_for_clipboard(&path).expect("jpeg converts");
        assert!(png.starts_with(&PNG_SIGNATURE));
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .expect("the bytes are a png");
        assert_eq!((decoded.width(), decoded.height()), (5, 4));
    }

    #[test]
    fn missing_folders_and_undecodable_files_give_nothing() {
        let scratch = Scratch::new("bad");
        let broken = scratch.0.join("broken.png");
        std::fs::write(&broken, b"not an image").expect("file is written");

        assert_eq!(png_for_clipboard(&broken), None);
        assert_eq!(png_for_clipboard(&scratch.0.join("missing.png")), None);
        assert_eq!(png_for_clipboard(&scratch.0), None);
    }
}
