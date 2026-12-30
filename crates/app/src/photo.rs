//! An account's photo: a picture placed in a circle, and what of it is kept, small, in the encrypted
//! store.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Cursor, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, Bounds, DevicePixels, Point, RenderImage, Size, point, size};
use image::{ImageFormat, ImageReader, RgbaImage, imageops};

use crate::attachments::render_image;
use crate::reasons::said;
use crate::thumbnail::{limits, png_size, thumbnail_within};

/// Why a picture can't be a photo.
#[derive(Debug)]
pub(crate) enum NoPhoto {
    NotAPicture,
    /// A side is over this many pixels.
    TooLarge(u32),
    Damaged,
    Unread(std::io::Error),
}

/// The side of the photo in the store: the largest avatar ([`crate::theme::accounts::settings_photo`]) at 2x.
pub(crate) const SIDE: u32 = 176;
/// The side of what is kept of a Gravatar, which is only drawn as a [`crate::theme::accounts::settings_avatar`].
const GRAVATAR_SIDE: u32 = SIDE / 2;
/// How far a picture can be zoomed in.
pub(crate) const MAX_ZOOM: f32 = 4.;
/// The short side a picture is placed at, so that zoomed all the way in the circle still holds [`SIDE`] pixels.
const PLACED_SIDE: u32 = SIDE * 4;
/// The longest side a picture is placed at, whatever its shape.
const PLACED_MAX: u32 = 4096;
/// The largest file read.
const MAX_FILE: u64 = 20 << 20;
/// The longest side decoded.
const MAX_SIDE: u32 = 16_384;
/// What decoding may hold at once: a 12-megapixel WebP or progressive JPEG.
const DECODE_BUDGET: u64 = 100 << 20;

/// The side of a sender's photo, as it is asked for and kept.
pub(crate) const SENDER_SIDE: u32 = 128;
/// The longest side a sender's picture is decoded to, whatever its shape.
const SENDER_MAX: u32 = SENDER_SIDE * 4;
/// The longest side a sender's picture can have: a few KB can hold far more pixels than are worth reading.
const SENDER_MAX_SOURCE: u32 = 4096;
/// The largest picture of a sender decoded, encoded.
const SENDER_MAX_BYTES: usize = 1 << 20;
/// What decoding a sender's picture may hold at once by the decoders' own count: whoever sent it chose
/// it. What they don't count keeps it under 4 MB.
const SENDER_BUDGET: u64 = 2 << 20;
/// How many parts of a JPEG can hold its colour profile and metadata: those of a profile are numbered in
/// one byte.
const JPEG_PARTS: usize = 255;

/// The photo as GPUI draws it, at its full size, half and a quarter: the renderer skips pixels when
/// it shrinks an image to less than half.
#[derive(Debug, Clone)]
pub struct Photo([Arc<RenderImage>; 3]);

impl PartialEq for Photo {
    fn eq(&self, other: &Self) -> bool {
        let [ours, theirs] = [self, other].map(|Self([.., full])| full);
        ours.size(0) == theirs.size(0) && ours.as_bytes(0) == theirs.as_bytes(0)
    }
}

impl Photo {
    /// The photo [`encode`] made, from the store.
    pub(crate) fn decode(png: &[u8]) -> Option<Self> {
        let image = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?;
        Some(Self::of(image.into_rgba8()))
    }

    fn of(full: RgbaImage) -> Self {
        let shrunk = |by: u32| {
            let (width, height) = full.dimensions();
            render_image(imageops::thumbnail(
                &full,
                (width / by).max(1),
                (height / by).max(1),
            ))
        };
        Self([shrunk(4), shrunk(2), render_image(full)])
    }

    /// The smallest copy whose short side covers `side` device pixels.
    pub(crate) fn covering(&self, side: DevicePixels) -> Arc<RenderImage> {
        let [small, half, full] = &self.0;
        let covers = |image: &&Arc<RenderImage>| {
            let size = image.size(0);
            size.width.min(size.height) >= side
        };
        [small, half].into_iter().find(covers).unwrap_or(full).clone()
    }

    /// How much memory it takes.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        let images = self.0.iter();
        images
            .filter_map(|image| image.as_bytes(0))
            .map(<[u8]>::len)
            .sum()
    }

    /// Frees its place in the windows' texture atlases.
    pub(crate) fn drop_images(self, cx: &mut App) {
        for image in self.0 {
            cx.drop_image(image, None);
        }
    }
}

/// A picture to be placed in the circle.
pub(crate) struct Picture {
    image: RgbaImage,
    pub(crate) shown: Photo,
}

impl Picture {
    /// The picture at `path`, or why it can't be a photo. Reads and decodes it: call it off the UI
    /// thread.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let unread = |error: std::io::Error| text!("photo.unread", error = error);
        let file = fs::metadata(path).map_err(unread)?;
        if !file.is_file() {
            return Err(said(NoPhoto::NotAPicture));
        }
        if file.len() > MAX_FILE {
            return Err(text!("photo.file_too_large", megabytes = MAX_FILE >> 20).into());
        }
        Self::decode(BufReader::new(File::open(path).map_err(unread)?))
    }

    /// The picture `source` holds, at most [`PLACED_SIDE`] on its short side.
    pub(crate) fn decode(source: impl BufRead + Seek) -> Result<Self, String> {
        let image = decoded(DECODE_BUDGET, MAX_SIDE, source, (PLACED_SIDE, PLACED_MAX)).map_err(said)?;
        Ok(Self {
            shown: Photo::of(image.clone()),
            image,
        })
    }

    /// Its middle in the circle, as large as it goes.
    pub(crate) fn centred(&self) -> Placement {
        let (width, height) = self.image.dimensions();
        Placement::centred(width, height)
    }

    /// The square around the circle at `placement`, at most [`SIDE`] pixels a side.
    pub(crate) fn square(&self, placement: Placement) -> RgbaImage {
        let (width, height) = self.image.dimensions();
        let side = pixels(placement.side()).clamp(1, width.min(height));
        let corner = placement.corner();
        let square = imageops::crop_imm(
            &self.image,
            pixels(corner.x).min(width - side),
            pixels(corner.y).min(height - side),
            side,
            side,
        )
        .to_image();
        at_most(square, SIDE)
    }

    /// Its middle, as the PNG to keep of a Gravatar.
    pub(crate) fn gravatar_png(&self) -> Result<Vec<u8>, String> {
        encode(&at_most(self.square(self.centred()), GRAVATAR_SIDE))
    }
}

/// The picture `source` holds, at most `short_side` pixels on its short side and `longest` on the other,
/// decoded within `budget` bytes unless a side is over `max_side`.
fn decoded(
    budget: u64,
    max_side: u32,
    mut source: impl BufRead + Seek,
    (short_side, longest): (u32, u32),
) -> Result<RgbaImage, NoPhoto> {
    let mut reader = ImageReader::new(&mut source)
        .with_guessed_format()
        .map_err(NoPhoto::Unread)?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err(NoPhoto::NotAPicture);
    }
    let size = if reader.format() == Some(ImageFormat::Png) {
        png_size(reader.into_inner())
    } else {
        reader.limits(limits(budget));
        reader.into_dimensions().ok()
    };
    let (width, height) = size.ok_or(NoPhoto::NotAPicture)?;
    let (short, long) = (width.min(height), width.max(height));
    if long > max_side {
        return Err(NoPhoto::TooLarge(max_side));
    }
    source.seek(SeekFrom::Start(0)).map_err(NoPhoto::Unread)?;
    let fits = (short_side * long).div_ceil(short.max(1)).min(longest);
    thumbnail_within(budget, source, fits).ok_or(NoPhoto::Damaged)
}

/// The middle of a sender's picture, as the PNG to keep; `None` when `encoded` is over
/// [`SENDER_MAX_BYTES`] or [`SENDER_MAX_SOURCE`], no PNG or JPEG, or doesn't decode within [`SENDER_BUDGET`].
pub(crate) fn sender_png(encoded: &[u8]) -> Option<Vec<u8>> {
    if encoded.len() > SENDER_MAX_BYTES || !decodes_within_bounds(encoded) {
        return None;
    }
    let image = decoded(
        SENDER_BUDGET,
        SENDER_MAX_SOURCE,
        Cursor::new(encoded),
        (SENDER_SIDE, SENDER_MAX),
    )
    .ok()?;
    let (width, height) = image.dimensions();
    let side = width.min(height);
    let middle = imageops::crop_imm(&image, (width - side) / 2, (height - side) / 2, side, side).to_image();
    encode(&at_most(middle, SENDER_SIDE)).ok()
}

/// Whether `encoded` is of a type whose decoder can't be made to hold far more than it counts. A small WebP
/// can declare codes that take 18 MB, and a JPEG tens of thousands of parts.
fn decodes_within_bounds(encoded: &[u8]) -> bool {
    match image::guess_format(encoded) {
        Ok(ImageFormat::Png) => true,
        Ok(ImageFormat::Jpeg) => {
            let parts = encoded
                .windows(2)
                .filter(|marker| matches!(marker, [0xff, 0xe1 | 0xe2]));
            parts.count() <= JPEG_PARTS
        }
        _ => false,
    }
}

/// `square`, scaled down to `side` pixels when it is larger.
fn at_most(square: RgbaImage, side: u32) -> RgbaImage {
    match square.width() > side {
        true => imageops::thumbnail(&square, side, side),
        false => square,
    }
}

#[allow(clippy::cast_sign_loss)] // guard: a placement is never negative, and a float cast saturates
fn pixels(length: f32) -> u32 {
    length.round() as u32
}

/// Where the circle is on a picture, which always covers all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    /// The picture's size and the circle's centre on it, in its pixels.
    picture: Size<f32>,
    centre: Point<f32>,
    zoom: f32,
}

impl Placement {
    fn centred(width: u32, height: u32) -> Self {
        let picture = size(width as f32, height as f32);
        Self {
            picture,
            centre: point(picture.width / 2., picture.height / 2.),
            zoom: 1.,
        }
    }

    pub(crate) fn zoom(self) -> f32 {
        self.zoom
    }

    /// The circle's diameter in the picture's pixels.
    fn side(self) -> f32 {
        self.picture.width.min(self.picture.height) / self.zoom
    }

    /// The top left of the square around the circle, in the picture's pixels.
    fn corner(self) -> Point<f32> {
        let radius = self.side() / 2.;
        point(self.centre.x - radius, self.centre.y - radius)
    }

    /// The placement after the picture is moved by `by` circle diameters.
    pub(crate) fn moved(self, by: Point<f32>) -> Self {
        let side = self.side();
        let centre = point(self.centre.x - by.x * side, self.centre.y - by.y * side);
        Self { centre, ..self }.covered()
    }

    /// The placement at `zoom`, 1 to [`MAX_ZOOM`], around the same centre.
    pub(crate) fn zoomed(self, zoom: f32) -> Self {
        let zoom = zoom.clamp(1., MAX_ZOOM);
        Self { zoom, ..self }.covered()
    }

    /// The nearest placement with the picture under all of the circle.
    fn covered(mut self) -> Self {
        let radius = self.side() / 2.;
        let within = |centre: f32, side: f32| centre.min(side - radius).max(radius);
        self.centre = point(
            within(self.centre.x, self.picture.width),
            within(self.centre.y, self.picture.height),
        );
        self
    }

    /// Where the whole picture lies from the top left of the circle's square, in circle diameters.
    pub(crate) fn bounds(self) -> Bounds<f32> {
        let (side, corner) = (self.side(), self.corner());
        Bounds {
            origin: point(-corner.x / side, -corner.y / side),
            size: size(self.picture.width / side, self.picture.height / side),
        }
    }
}

/// `square` as the PNG to keep.
pub(crate) fn encode(square: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Cursor::new(Vec::new());
    square.write_to(&mut png, ImageFormat::Png).map_err(said)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, ImageEncoder as _, Rgb, RgbImage};

    use super::*;

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const NOT_A_PICTURE: &str = "That file isn't a picture Merle can open.";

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

    fn open_bytes(bytes: &[u8]) -> Result<Picture, String> {
        Picture::open(file_of(bytes).path())
    }

    /// What is kept of the picture `bytes` hold when it is used as it opens.
    fn read_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let picture = open_bytes(bytes)?;
        encode(&picture.square(picture.centred()))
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
        for (format, picture) in [
            (ImageFormat::Jpeg, wide(720, 240)),
            (ImageFormat::WebP, wide(720, 240)),
            (ImageFormat::Png, wide(720, 240)),
            (ImageFormat::Png, wide(720, 240).rotate90()),
            (ImageFormat::Png, wide(360, 240)),
        ] {
            let kept = read_bytes(&encoded(&picture, format)).unwrap();
            assert_eq!(
                green_square(&kept),
                (SIDE, true),
                "{format:?} {}",
                picture.width()
            );
        }
    }

    #[test]
    fn a_photo_stays_sharp_in_settings_on_a_screen_at_twice_the_scale() {
        let drawn_at_twice = crate::theme::accounts::settings_photo().0 * crate::theme::REM_SIZE * 2.;
        assert!(f32::from(u16::try_from(SIDE).unwrap()) >= drawn_at_twice);
    }

    #[test]
    fn a_small_picture_is_cropped_and_not_enlarged() {
        let kept = read_bytes(&encoded(&wide(60, 40), ImageFormat::Png)).unwrap();
        assert_eq!(green_square(&kept), (40, true));
    }

    #[test]
    fn a_folder_or_a_file_that_is_no_photo_is_refused_with_the_reason() {
        let huge = tempfile::NamedTempFile::new().unwrap();
        huge.as_file().set_len(MAX_FILE + 1).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let picture = encoded(&wide(60, 40), ImageFormat::Png);
        let refused = [
            open_bytes(b"%PDF-1.7"),
            open_bytes(&encoded(&wide(60, 40), ImageFormat::Gif)),
            open_bytes(&picture[..picture.len() / 2]),
            open_bytes(&encoded(&wide(MAX_SIDE + 1, 1), ImageFormat::Png)),
            Picture::open(huge.path()),
            Picture::open(folder.path()),
        ];
        assert_eq!(
            refused.map(|refused| refused.err().unwrap()),
            [
                NOT_A_PICTURE,
                NOT_A_PICTURE,
                "That image is damaged or too large to open. Choose another one.",
                "That image is over 16384 pixels wide or tall. Choose a smaller one.",
                "That file is over 20 MB. Choose a smaller one.",
                NOT_A_PICTURE,
            ]
        );
    }

    /// `side` × `side` green pixels as a PNG with a colour profile that unpacks to 32 MB.
    #[cfg(target_os = "linux")]
    fn with_huge_profile(side: u32) -> Vec<u8> {
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(vec![0; 32 << 20]).unwrap();
        wide(side, side).write_with_encoder(encoder).unwrap();
        png
    }

    /// `jpeg` with `parts` of the kind `marker` names, each `content`.
    #[cfg(target_os = "linux")]
    fn with_parts(jpeg: &[u8], parts: usize, marker: u8, content: &[u8]) -> Vec<u8> {
        let size = u16::try_from(content.len() + 2).unwrap().to_be_bytes();
        let part = [&[0xff, marker], &size[..], content].concat();
        [&jpeg[..2], &part.repeat(parts), &jpeg[2..]].concat()
    }

    /// `jpeg` with a colour profile in `parts` of `length` bytes each.
    #[cfg(target_os = "linux")]
    fn with_profile_parts(jpeg: &[u8], parts: usize, length: usize) -> Vec<u8> {
        let content = [b"ICC_PROFILE\0\x01\x01", &vec![0; length][..]].concat();
        with_parts(jpeg, parts, 0xe2, &content)
    }

    /// `width` × `height` pixels of one colour in `channels`, as a progressive JPEG with only the first of
    /// its scans, which no encoder here writes.
    #[cfg(target_os = "linux")]
    fn progressive(width: u16, height: u16, channels: u8) -> Vec<u8> {
        let [size, scan] = [8 + 3 * channels, 6 + 2 * channels];
        let mut jpeg = b"\xff\xd8\xff\xdb\0\x43\0".to_vec();
        jpeg.extend([1; 64]);
        jpeg.extend([0xff, 0xc2, 0, size, 8]);
        jpeg.extend([height.to_be_bytes(), width.to_be_bytes()].concat());
        jpeg.push(channels);
        jpeg.extend((1..=channels).flat_map(|channel| [channel, 0x11, 0]));
        // One code of one bit: a block is as bright as the one before.
        jpeg.extend(b"\xff\xc4\0\x14\0\x01");
        jpeg.extend([0; 16]);
        jpeg.extend([0xff, 0xda, 0, scan, channels]);
        jpeg.extend((1..=channels).flat_map(|channel| [channel, 0]));
        jpeg.extend([0; 3]);
        let blocks = usize::from(width.div_ceil(8)) * usize::from(height.div_ceil(8)) * usize::from(channels);
        jpeg.extend(vec![0; blocks.div_ceil(8)]);
        jpeg.extend(b"\xff\xd9");
        jpeg
    }

    /// `side` × `side` black pixels as a PNG of one bit each.
    fn one_bit(side: u32) -> Vec<u8> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, side, side);
        encoder.set_depth(png::BitDepth::One);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![0; (side.div_ceil(8) * side) as usize];
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        png
    }

    /// 128 × 128 pixels as a lossless WebP of 164 KB, whose blocks name the last of 65,536 groups of five
    /// codes, so that its decoder holds them all.
    #[cfg(target_os = "linux")]
    fn webp_of_many_codes() -> Vec<u8> {
        const ONLY_0: (u32, usize) = (0b0001, 4);
        const ONLY_255: (u32, usize) = (0xff << 3 | 0b101, 11);
        let header = [(0x2f, 8), (127, 14), (127, 14), (0, 4)];
        // No transform and no colour cache, then groups of codes for blocks of 4 × 4 pixels.
        let groups = [(0, 1), (0, 1), (1, 1), (0, 3), (0, 1)];
        let block = [ONLY_255, ONLY_255, ONLY_0, ONLY_0, ONLY_0];
        let fields = header.into_iter().chain(groups).chain(block);
        let fields = fields.chain(std::iter::repeat_n(ONLY_0, 5 * 65_536));
        let bits: Vec<bool> = fields
            .flat_map(|(value, bits)| (0..bits).map(move |bit| value >> bit & 1 == 1))
            .collect();
        let byte = |bits: &[bool]| (0..).zip(bits).map(|(bit, &set)| u8::from(set) << bit).sum();
        let mut data: Vec<u8> = bits.chunks(8).map(byte).collect();
        data.resize(data.len().next_multiple_of(2), 0);
        let size = u32::try_from(data.len()).unwrap();
        let riff = (size + 12).to_le_bytes();
        [b"RIFF", &riff[..], b"WEBPVP8L", &size.to_le_bytes(), &data].concat()
    }

    #[test]
    fn a_senders_photo_is_the_middle_of_the_picture_at_128_pixels() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            for picture in [wide(720, 240), wide(720, 240).rotate90(), wide(128, 128)] {
                let kept = sender_png(&encoded(&picture, format)).unwrap();
                assert_eq!(green_square(&kept), (SENDER_SIDE, true), "{format:?}");
            }
        }
    }

    #[test]
    fn what_is_no_picture_of_a_sender_is_dropped() {
        let picture = encoded(&wide(128, 128), ImageFormat::Png);
        // What follows the end of a PNG isn't part of the picture.
        let padded = |length: usize| [picture.clone(), vec![0; length - picture.len()]].concat();
        assert!(sender_png(&padded(SENDER_MAX_BYTES)).is_some());
        for (what, answer) in [
            ("over 1 MB", padded(SENDER_MAX_BYTES + 1)),
            ("a page", b"<!doctype html><title>Hello</title>".to_vec()),
            ("another type", encoded(&wide(128, 128), ImageFormat::Gif)),
            ("too wide", encoded(&wide(MAX_SIDE + 1, 1), ImageFormat::Png)),
            ("of 268 million pixels", one_bit(MAX_SIDE)),
            (
                "huge",
                crate::thumbnail::tests::interlaced(&wide(2000, 2000).into_rgb8()),
            ),
            ("a WebP", encoded(&wide(128, 128), ImageFormat::WebP)),
            ("broken", picture[..picture.len() / 2].to_vec()),
        ] {
            assert!(sender_png(&answer).is_none(), "{what}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decode_a_senders_picture_and_report_growth() {
        let mut small = vec![
            encoded(&wide(160, 16), ImageFormat::Png),
            encoded(&wide(160, 16), ImageFormat::Jpeg),
            crate::thumbnail::tests::interlaced(&wide(16, 16).into_rgb8()),
        ];
        small.extend([1, 3, 4].map(|channels| with_profile_parts(&progressive(16, 16, channels), 1, 16)));
        crate::thumbnail::tests::report_growth(&small, |encoded| {
            sender_png(&encoded).map_or(0, |png| green_square(&png).0)
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn perf_a_senders_picture_is_decoded_within_4_mb() {
        let baseline = encoded(&wide(900, 225), ImageFormat::Jpeg);
        let extended_xmp = [&b"http://ns.adobe.com/xmp/extension/\0"[..], &[0; 40]].concat();
        for (what, side, picture) in [
            (
                "a large PNG",
                SENDER_SIDE,
                encoded(&wide(4000, 4000), ImageFormat::Png),
            ),
            (
                "the largest interlaced PNG",
                SENDER_SIDE,
                crate::thumbnail::tests::interlaced(&wide(512, 512).into_rgb8()),
            ),
            (
                "a large JPEG",
                SENDER_SIDE,
                encoded(&wide(2400, 2400), ImageFormat::Jpeg),
            ),
            ("a huge profile", SENDER_SIDE, with_huge_profile(128)),
            (
                "the largest JPEG with a profile in as many parts as it can have",
                SENDER_SIDE,
                with_profile_parts(&baseline, JPEG_PARTS, 4000),
            ),
            (
                "the largest progressive JPEG of four channels with such a profile",
                SENDER_SIDE,
                with_profile_parts(&progressive(608, 168, 4), JPEG_PARTS, 4000),
            ),
            (
                "a larger progressive JPEG with such a profile",
                0,
                with_profile_parts(&progressive(1016, 172, 4), JPEG_PARTS, 4000),
            ),
            (
                "the largest grey progressive JPEG with such a profile",
                SENDER_SIDE,
                with_profile_parts(&progressive(688, 688, 1), JPEG_PARTS, 4000),
            ),
            (
                "the largest progressive JPEG in colour with such a profile",
                SENDER_SIDE,
                with_profile_parts(&progressive(496, 496, 3), JPEG_PARTS, 4000),
            ),
            (
                "a JPEG with a profile in 54,000 parts",
                0,
                with_profile_parts(&baseline, 54_000, 1),
            ),
            (
                "a JPEG with extended XMP in 13,000 parts",
                0,
                with_parts(&baseline, 13_000, 0xe1, &extended_xmp),
            ),
            ("a WebP with 65,536 groups of codes", 0, webp_of_many_codes()),
        ] {
            assert!(picture.len() <= SENDER_MAX_BYTES, "{what}: {}", picture.len());
            let test = "photo::tests::decode_a_senders_picture_and_report_growth";
            let (decoded, growth) = crate::thumbnail::tests::decoded_apart(&picture, test);
            assert!(
                decoded == side && growth < 4 << 20,
                "{what}: {decoded} pixels, {growth} bytes"
            );
        }
    }

    #[test]
    fn a_photo_is_drawn_from_the_smallest_copy_that_covers_it() {
        let photo = Photo::decode(&read_bytes(&encoded(&wide(900, 300), ImageFormat::Png)).unwrap()).unwrap();
        let widths =
            [24, 44, 45, 88, 112, 400].map(|side: i32| i32::from(photo.covering(side.into()).size(0).width));
        assert_eq!(widths, [44, 44, 88, 88, 176, 176]);
    }

    #[test]
    fn the_circle_is_covered_wherever_the_picture_is_moved_and_zoomed() {
        for (width, height) in [(900, 300), (300, 900), (401, 399), (1, 1), (4096, 25)] {
            let mut placement = Placement::centred(width, height);
            for (x, y, zoom) in [
                (0., 0., 1.),
                (9., -9., 1.3),
                (-40., 40., MAX_ZOOM),
                (0.4, 0.1, 2.),
                (99., 99., 1.),
                (0., 0., 100.),
                (-0.3, -99., 0.),
            ] {
                for next in [placement.moved(point(x, y)), placement.zoomed(zoom)] {
                    placement = next;
                    let Bounds { origin, size } = placement.bounds();
                    let covers = |start: f32, length: f32| start < 1e-3 && start + length > 1. - 1e-3;
                    assert!(
                        covers(origin.x, size.width)
                            && covers(origin.y, size.height)
                            && (1. ..=MAX_ZOOM).contains(&placement.zoom()),
                        "{width}x{height}: {placement:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_photo_is_the_part_of_the_picture_in_the_circle() {
        let picture = open_bytes(&encoded(&wide(2160, 720), ImageFormat::Png)).unwrap();
        let middle = picture.centred();
        let colour = |placement: Placement| {
            let square = picture.square(placement);
            let Rgb(centre) = DynamicImage::from(square.clone())
                .into_rgb8()
                .get_pixel(SIDE / 2, SIDE / 2)
                .to_owned();
            (square.dimensions(), centre)
        };
        assert_eq!(
            [
                colour(middle),
                colour(middle.moved(point(1., 0.))),
                colour(middle.moved(point(-1., 0.))),
                colour(middle.zoomed(MAX_ZOOM)),
                colour(middle.zoomed(MAX_ZOOM).moved(point(3., 0.))),
            ],
            [GREEN, RED, RED, GREEN, RED].map(|centre| ((SIDE, SIDE), centre))
        );
    }
}
