/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Copying to the system clipboard: text as it is, images as PNG so chat and office apps paste them.
// Pasting an image keeps PNG, JPEG, GIF and WebP as they come and stores anything else, such as
// the bitmap a browser's Copy Image puts on the Windows clipboard, as PNG.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::{App, ClipboardItem};
#[cfg(not(windows))]
use gpui_kit::{Image, ImageFormat};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// Something to put on the clipboard.
pub enum Copy {
    Text(String),
    /// An image's encoded bytes, in a format named by its media type or extension.
    Image {
        bytes: Vec<u8>,
        kind: String,
    },
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Puts `item` on the clipboard, replacing what was there. Images are re-encoded as PNG.
pub fn copy(item: Copy, cx: &mut App) -> Result<(), String> {
    match item {
        Copy::Text(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            Ok(())
        }
        Copy::Image { bytes, kind } => {
            let png = png(&bytes, &kind)?;
            #[cfg(windows)]
            {
                let _ = cx;
                windows::write(&png)
            }
            #[cfg(not(windows))]
            {
                cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, png)));
                Ok(())
            }
        }
    }
}

/// Whether a file of this media type or extension can be copied as an image.
pub fn is_image(kind: &str) -> bool {
    format_of(kind).is_some()
}

/// Whether a pasted image wins over the clipboard's `text`: when there is no text, or only blank
/// text or the image's own address, as a browser's Copy Image puts beside the picture.
pub fn image_over_text(text: Option<&str>) -> bool {
    let Some(text) = text.map(str::trim) else { return true };
    if text.is_empty() {
        return true;
    }
    !text.contains(char::is_whitespace)
        && ["http://", "https://", "data:image/", "blob:", "file:"].iter().any(|scheme| text.starts_with(scheme))
}

/// A pasted image's bytes and extension as stored: kept as they came in a format every app reads,
/// and re-encoded as PNG otherwise, such as a Windows bitmap.
pub fn pasted_image(bytes: Vec<u8>, extension: &str) -> Result<(Vec<u8>, String), String> {
    match format_of(extension) {
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::WebP) => {
            Ok((bytes, extension.to_owned()))
        }
        _ => {
            let decoded = image::load_from_memory(&bytes).map_err(|error| format!("Cannot read the pasted image: {error}"))?;
            let mut png = Vec::new();
            decoded
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|error| format!("Cannot encode the pasted image: {error}"))?;
            Ok((png, "png".to_owned()))
        }
    }
}

/* === Private Functions === */

fn format_of(kind: &str) -> Option<image::ImageFormat> {
    let kind = kind.rsplit(['/', '.']).next().unwrap_or(kind).to_ascii_lowercase();
    match kind.as_str() {
        "png" => Some(image::ImageFormat::Png),
        "jpg" | "jpeg" => Some(image::ImageFormat::Jpeg),
        "gif" => Some(image::ImageFormat::Gif),
        "webp" => Some(image::ImageFormat::WebP),
        "bmp" => Some(image::ImageFormat::Bmp),
        _ => None,
    }
}

fn png(bytes: &[u8], kind: &str) -> Result<Vec<u8>, String> {
    let format = format_of(kind).ok_or_else(|| format!("Cannot copy a {kind} file as an image."))?;
    if format == image::ImageFormat::Png {
        return Ok(bytes.to_vec());
    }
    let decoded = image::load_from_memory_with_format(bytes, format).map_err(|error| format!("Cannot read the image: {error}"))?;
    let mut png = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| format!("Cannot encode the image: {error}"))?;
    Ok(png)
}

/// The Windows clipboard, written directly: apps such as Teams and Office read a bitmap (`CF_DIB`)
/// rather than PNG, so both go on together.
#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_DIB: u32 = 8;

    pub fn write(png: &[u8]) -> Result<(), String> {
        let rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .map_err(|error| format!("Cannot read the image: {error}"))?
            .to_rgba8();
        let (width, height) = rgba.dimensions();
        // A Bottom-Up 32-Bit BGRA Bitmap After a 40-Byte BITMAPINFOHEADER.
        let mut dib = Vec::with_capacity(40 + rgba.len());
        for value in [40_u32, width, height] {
            dib.extend_from_slice(&value.to_le_bytes());
        }
        dib.extend_from_slice(&1_u16.to_le_bytes());
        dib.extend_from_slice(&32_u16.to_le_bytes());
        for value in [0_u32, (rgba.len()) as u32, 2835, 2835, 0, 0] {
            dib.extend_from_slice(&value.to_le_bytes());
        }
        for row in rgba.rows().rev() {
            for pixel in row {
                dib.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        let png_format: Vec<u16> = "PNG".encode_utf16().chain([0]).collect();
        // SAFETY: The clipboard is opened and closed here, each handle is filled before it is
        // handed over, and a handle the clipboard did not take is freed.
        #[allow(unsafe_code)]
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("Cannot open the clipboard.".to_owned());
            }
            let result = (|| {
                if EmptyClipboard() == 0 {
                    return Err("Cannot clear the clipboard.".to_owned());
                }
                put(CF_DIB, &dib)?;
                put(RegisterClipboardFormatW(png_format.as_ptr()), png)
            })();
            CloseClipboard();
            result
        }
    }

    #[allow(unsafe_code)]
    unsafe fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
        // SAFETY: The block is allocated with room for `bytes`, locked while written, and owned by
        // the clipboard once SetClipboardData succeeds.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if handle.is_null() {
                return Err("Out of memory copying the image.".to_owned());
            }
            let target = GlobalLock(handle).cast::<u8>();
            if target.is_null() {
                GlobalFree(handle);
                return Err("Cannot copy the image.".to_owned());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            GlobalUnlock(handle);
            if SetClipboardData(format, handle as HANDLE).is_null() {
                GlobalFree(handle);
                return Err("Cannot copy the image.".to_owned());
            }
        }
        Ok(())
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn images_become_png_and_other_files_are_refused() {
        let mut jpeg = Vec::new();
        image::RgbImage::new(3, 2).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        let png = png(&jpeg, "image/jpeg").unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), image::ImageFormat::Png);
        assert!(is_image("photo.JPG") && !is_image("application/pdf"));
        assert!(super::png(b"%PDF", "application/pdf").is_err());
    }

    #[::core::prelude::v1::test]
    fn a_browsers_copied_image_pastes_as_an_image() {
        assert!(image_over_text(None), "a screenshot has no text");
        assert!(image_over_text(Some("  ")));
        assert!(image_over_text(Some("https://example.com/chart.png")), "a browser puts the image's address beside it");
        assert!(!image_over_text(Some("see https://example.com/chart.png")), "text with an address in it stays text");
        assert!(!image_over_text(Some("Quarterly numbers")));
        let mut bmp = Vec::new();
        image::RgbaImage::new(4, 3).write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp).unwrap();
        let (stored, extension) = pasted_image(bmp, "bmp").unwrap();
        assert_eq!(
            (image::guess_format(&stored).unwrap(), extension.as_str()),
            (image::ImageFormat::Png, "png"),
            "a bitmap is stored as PNG"
        );
        let (kept, extension) = pasted_image(b"\x89PNG".to_vec(), "png").unwrap();
        assert_eq!((kept.as_slice(), extension.as_str()), (b"\x89PNG".as_slice(), "png"), "a PNG is stored as it came");
    }
}
