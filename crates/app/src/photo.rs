//! An account's photo: a picture the user picks, cropped to a centred square and kept small in the
//! encrypted store.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, DevicePixels, RenderImage};
use image::{ImageFormat, ImageReader, RgbaImage, imageops};

use crate::attachments::render_image;
use crate::thumbnail::thumbnail_within;

/// The side of the photo in the store: the largest avatar ([`crate::theme::accounts::page_avatars`]) at 2x.
const SIDE: u32 = 128;
/// The largest file read.
const MAX_FILE: u64 = 20 << 20;
/// The longest side decoded.
const MAX_SIDE: u32 = 16_384;
/// What decoding may hold at once: a 12-megapixel WebP or progressive JPEG.
const DECODE_BUDGET: u64 = 100 << 20;

/// The photo as GPUI draws it, at its full side, half and a quarter: the renderer skips pixels when
/// it shrinks an image to less than half.
#[derive(Clone)]
pub struct Photo([Arc<RenderImage>; 3]);

impl Photo {
    /// The photo [`read`] made, from the store.
    pub(crate) fn decode(png: &[u8]) -> Option<Self> {
        let image = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?;
        let full = image.into_rgba8();
        let shrunk = |by: u32| {
            let side = (full.width() / by).max(1);
            render_image(imageops::thumbnail(&full, side, side))
        };
        Some(Self([shrunk(4), shrunk(2), render_image(full)]))
    }

    /// The smallest copy that covers `side` device pixels.
    pub(crate) fn covering(&self, side: DevicePixels) -> Arc<RenderImage> {
        let [small, half, full] = &self.0;
        let covers = |image: &&Arc<RenderImage>| image.size(0).width >= side;
        [small, half].into_iter().find(covers).unwrap_or(full).clone()
    }

    /// Frees its place in the windows' texture atlases.
    pub(crate) fn drop_images(self, cx: &mut App) {
        for image in self.0 {
            cx.drop_image(image, None);
        }
    }
}

/// The picture at `path` as the PNG to keep, or why it can't be a photo. Reads and decodes it: call
/// it off the UI thread.
pub(crate) fn read(path: &Path) -> Result<Vec<u8>, String> {
    let unread = |error: std::io::Error| format!("That file can't be read: {error}");
    let file = File::open(path).map_err(unread)?;
    if file.metadata().map_err(unread)?.len() > MAX_FILE {
        return Err(format!(
            "That file is over {} MB. Choose a smaller one.",
            MAX_FILE >> 20
        ));
    }
    let square = square(BufReader::new(file))?;
    let mut png = Cursor::new(Vec::new());
    square
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

/// The middle of the image `source` holds, at most [`SIDE`] pixels a side.
fn square(mut source: impl BufRead + Seek) -> Result<RgbaImage, String> {
    let not_an_image = "That file isn't a PNG, JPEG or WebP image.";
    let reader = ImageReader::new(&mut source)
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err(not_an_image.into());
    }
    let (width, height) = reader.into_dimensions().map_err(|_| not_an_image)?;
    let (short, long) = (width.min(height), width.max(height));
    if long > MAX_SIDE {
        return Err(format!(
            "That image is over {MAX_SIDE} pixels wide or tall. Choose a smaller one."
        ));
    }
    source
        .seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    let fits = (SIDE * long).div_ceil(short.max(1));
    let mut image = thumbnail_within(DECODE_BUDGET, source, fits)
        .ok_or("That image is damaged or too large to open. Choose another one.")?;
    let side = image.width().min(image.height());
    let (left, top) = ((image.width() - side) / 2, (image.height() - side) / 2);
    let square = imageops::crop(&mut image, left, top, side, side).to_image();
    Ok(match side > SIDE {
        true => imageops::thumbnail(&square, SIDE, SIDE),
        false => square,
    })
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgb, RgbImage};

    use super::*;

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];

    /// Green in the middle square, red on both sides of it.
    fn wide(width: u32, height: u32) -> DynamicImage {
        let edge = (width - height) / 2;
        let image = RgbImage::from_fn(width, height, |x, _| {
            Rgb(if (edge..width - edge).contains(&x) {
                GREEN
            } else {
                RED
            })
        });
        image.into()
    }

    fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn file_of(bytes: &[u8]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        file
    }

    fn read_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
        read(file_of(bytes).path())
    }

    /// Whether `png` is a green square, and its side.
    fn green_square(png: &[u8]) -> (u32, bool) {
        let image = image::load_from_memory(png).unwrap().into_rgb8();
        let green = image
            .pixels()
            .all(|pixel| pixel.0.iter().zip(GREEN).all(|(a, b)| a.abs_diff(b) < 24));
        (image.width(), green && image.width() == image.height())
    }

    #[test]
    fn a_photo_is_the_middle_of_the_picture_at_the_size_kept() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            for picture in [wide(900, 300), wide(900, 300).rotate90(), wide(960, 640)] {
                let kept = read_bytes(&encoded(&picture, format)).unwrap();
                assert_eq!(
                    green_square(&kept),
                    (SIDE, true),
                    "{format:?} {}",
                    picture.width()
                );
            }
        }
    }

    #[test]
    fn a_small_picture_is_cropped_and_not_enlarged() {
        let kept = read_bytes(&encoded(&wide(60, 40), ImageFormat::Png)).unwrap();
        assert_eq!(green_square(&kept), (40, true));
    }

    #[test]
    fn a_file_that_cannot_be_a_photo_is_refused_with_the_reason() {
        let huge = tempfile::NamedTempFile::new().unwrap();
        huge.as_file().set_len(MAX_FILE + 1).unwrap();
        let picture = encoded(&wide(60, 40), ImageFormat::Png);
        let refused = [
            read_bytes(b"%PDF-1.7"),
            read_bytes(&encoded(&wide(60, 40), ImageFormat::Gif)),
            read_bytes(&picture[..picture.len() / 2]),
            read_bytes(&encoded(&wide(MAX_SIDE + 1, 1), ImageFormat::Png)),
            read(huge.path()),
        ];
        assert_eq!(
            refused.map(Result::unwrap_err),
            [
                "That file isn't a PNG, JPEG or WebP image.",
                "That file isn't a PNG, JPEG or WebP image.",
                "That image is damaged or too large to open. Choose another one.",
                "That image is over 16384 pixels wide or tall. Choose a smaller one.",
                "That file is over 20 MB. Choose a smaller one.",
            ]
        );
    }

    #[test]
    fn a_photo_is_drawn_from_the_smallest_copy_that_covers_it() {
        let photo = Photo::decode(&read_bytes(&encoded(&wide(900, 300), ImageFormat::Png)).unwrap()).unwrap();
        let widths =
            [24, 32, 40, 64, 112, 400].map(|side: i32| i32::from(photo.covering(side.into()).size(0).width));
        assert_eq!(widths, [32, 32, 64, 64, 128, 128]);
    }
}
