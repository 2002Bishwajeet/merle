//! Image previews decoded at thumbnail size, so a 20 MB photo costs a few hundred kilobytes:
//! PNG row by row, JPEG at an eighth of its size or less, other formats only when small. Each
//! is turned the way its EXIF orientation says, as a phone photo stored on its side asks.

use std::io::{BufRead, Seek, SeekFrom};

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use jpeg_decoder::{CodingProcess, PixelFormat};

/// What decoding may hold at once beside the thumbnail.
const DECODE_BUDGET: u64 = 8 << 20;

/// The image `source` holds, scaled to fit `max` × `max` pixels, keeping its aspect ratio and
/// never enlarged; `None` when it can't be read or can't be read within [`DECODE_BUDGET`].
pub fn thumbnail(source: impl BufRead + Seek, max: u32) -> Option<RgbaImage> {
    thumbnail_within(DECODE_BUDGET, source, max)
}

/// [`thumbnail`] when decoding may hold `budget` bytes instead.
pub fn thumbnail_within(budget: u64, mut source: impl BufRead + Seek, max: u32) -> Option<RgbaImage> {
    let format = ImageReader::new(&mut source)
        .with_guessed_format()
        .ok()?
        .format()?;
    source.seek(SeekFrom::Start(0)).ok()?;
    let (image, orientation) = match format {
        ImageFormat::Png => png(budget, source, max),
        ImageFormat::Jpeg => jpeg(budget, source, max),
        format => small_image(budget, source, format, max),
    }?;
    let mut image = DynamicImage::ImageRgba8(image);
    image.apply_orientation(orientation.unwrap_or(Orientation::NoTransforms));
    Some(image.into_rgba8())
}

/// What a decoder of `image` may hold at once: `budget` bytes.
pub(crate) fn limits(budget: u64) -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(budget);
    limits
}

/// `width` × `height` scaled to fit `max` × `max`, at least 1 × 1.
fn fitted(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width <= max && height <= max {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(max) / f64::from(width.max(height));
    #[allow(clippy::cast_sign_loss)] // guard: both factors are positive, and a float cast saturates
    let side = |n: u32| ((f64::from(n) * scale).round() as u32).clamp(1, max);
    (side(width), side(height))
}

fn fit(image: RgbaImage, max: u32) -> RgbaImage {
    let (width, height) = fitted(image.width(), image.height(), max);
    if (width, height) == image.dimensions() {
        return image;
    }
    imageops::thumbnail(&image, width, height)
}

/// A decoded thumbnail and the EXIF orientation it is still to be turned by.
type Unturned = (RgbaImage, Option<Orientation>);

fn small_image(budget: u64, source: impl BufRead + Seek, format: ImageFormat, max: u32) -> Option<Unturned> {
    let mut reader = ImageReader::with_format(source, format);
    reader.limits(limits(budget));
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) * 8 > budget {
        return None;
    }
    let orientation = decoder.orientation().ok();
    let image = DynamicImage::from_decoder(decoder).ok()?;
    Some((fit(image.into_rgba8(), max), orientation))
}

/// The size of the PNG `source` holds, from its header alone.
pub(crate) fn png_size(source: impl BufRead + Seek) -> Option<(u32, u32)> {
    Some(png::Decoder::new(source).read_header_info().ok()?.size())
}

/// A PNG averaged down row by row as it inflates, so only one row of it is held at a time, unless it is
/// interlaced. Its colour profile and texts, which can unpack to far more than they take, are skipped.
fn png(budget: u64, source: impl BufRead + Seek, max: u32) -> Option<Unturned> {
    let limits = png::Limits {
        bytes: usize::try_from(budget).unwrap_or(usize::MAX),
    };
    let mut decoder = png::Decoder::new_with_limits(source, limits);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_ignore_text_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    let orientation = info
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk);
    let mut interlaced = None;
    if info.interlaced {
        if u64::from(width) * u64::from(height) * 8 > budget {
            return None;
        }
        let mut pixels = vec![0; reader.output_buffer_size()?];
        reader.next_frame(&mut pixels).ok()?;
        interlaced = Some(pixels);
    }
    let line = reader.output_line_size(width)?;
    let channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let (out_width, out_height) = fitted(width, height, max);
    let mut sums = vec![0u32; out_width as usize * 4];
    let mut counts = vec![0u32; out_width as usize];
    let mut out = RgbaImage::new(out_width, out_height);
    let mut out_row = 0;
    for y in 0..height {
        let next;
        let row = match &interlaced {
            Some(pixels) => &pixels[y as usize * line..][..line],
            None => {
                next = reader.next_row().ok()??;
                next.data()
            }
        };
        let target = (u64::from(y) * u64::from(out_height) / u64::from(height)) as u32;
        if target != out_row {
            flush(&mut out, out_row, &mut sums, &mut counts);
            out_row = target;
        }
        for (x, pixel) in row.chunks_exact(channels).enumerate() {
            let rgba = match *pixel {
                [gray] => [gray, gray, gray, 255],
                [gray, alpha] => [gray, gray, gray, alpha],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => return None,
            };
            let column = (x as u64 * u64::from(out_width) / u64::from(width)) as usize;
            counts[column] += 1;
            for (sum, channel) in sums[column * 4..][..4].iter_mut().zip(rgba) {
                *sum += u32::from(channel);
            }
        }
    }
    flush(&mut out, out_row, &mut sums, &mut counts);
    Some((out, orientation))
}

/// Writes the averages in `sums` to `row` of `out` and clears them.
fn flush(out: &mut RgbaImage, row: u32, sums: &mut [u32], counts: &mut [u32]) {
    for (x, count) in counts.iter_mut().enumerate() {
        if *count > 0 && row < out.height() {
            let sum = &sums[x * 4..][..4];
            let pixel = std::array::from_fn(|channel| (sum[channel] / *count) as u8);
            out.put_pixel(x as u32, row, image::Rgba(pixel));
        }
        *count = 0;
    }
    sums.fill(0);
}

/// A JPEG decoded at the smallest scale (1/8, 1/4, 1/2) that still covers `max`, its planes, the
/// decoded pixels and their RGBA copy within the budget, together with all the coefficients of a
/// progressive one, which it holds until it is decoded. Those of a grey one count twice: they all wait for
/// its one worker thread as copies.
fn jpeg(budget: u64, source: impl BufRead + Seek, max: u32) -> Option<Unturned> {
    let mut decoder = jpeg_decoder::Decoder::new(source);
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let pixels = u64::from(info.width) * u64::from(info.height);
    let pixel_bytes = info.pixel_format.pixel_bytes() as u64;
    let coefficients = match info.coding_process {
        CodingProcess::DctSequential => 0,
        _ => pixels * pixel_bytes.max(2) * 2,
    };
    let side = u16::try_from(max).unwrap_or(u16::MAX);
    let (width, height) = decoder.scale(side, side).ok()?;
    let scaled = u64::from(width) * u64::from(height);
    if coefficients + scaled * (pixel_bytes * 2 + 4) > budget {
        return None;
    }
    decoder.set_max_decoding_buffer_size(usize::try_from(budget).unwrap_or(usize::MAX));
    let decoded = decoder.decode().ok()?;
    let rgba: Vec<u8> = match info.pixel_format {
        PixelFormat::L8 => decoded.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        PixelFormat::L16 => decoded
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[l, _]| [l, l, l, 255])
            .collect(),
        PixelFormat::RGB24 => decoded
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        PixelFormat::CMYK32 => decoded
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[c, m, y, k]| {
                let ink = |channel: u8| (u16::from(channel) * u16::from(k) / 255) as u8;
                [ink(c), ink(m), ink(y), 255]
            })
            .collect(),
    };
    let image = RgbaImage::from_raw(u32::from(width), u32::from(height), rgba)?;
    let orientation = decoder.exif_data().and_then(Orientation::from_exif_chunk);
    Some((fit(image, max), orientation))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder as _, Rgb, RgbImage};

    use super::*;

    #[cfg(target_os = "linux")]
    const MIB: usize = 1 << 20;

    fn png_of(image: &RgbImage) -> Vec<u8> {
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
            .write_image(image, image.width(), image.height(), ExtendedColorType::Rgb8)
            .unwrap();
        png
    }

    fn jpeg_of(image: &RgbImage) -> Vec<u8> {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode_image(image)
            .unwrap();
        jpeg
    }

    /// Left half red, right half blue.
    fn halves(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, _| {
            if x < width / 2 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        })
    }

    /// Pixels that compress badly, so the file is about as large as the image.
    fn noise(width: u32, height: u32) -> RgbImage {
        let mut state = 0x2545_f491_u32;
        RgbImage::from_fn(width, height, |_, _| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [r, g, b, _] = state.to_le_bytes();
            Rgb([r, g, b])
        })
    }

    /// `image` as an interlaced PNG, which no encoder here writes.
    pub(crate) fn interlaced(image: &RgbImage) -> Vec<u8> {
        const PASSES: [(u32, u32, usize, usize); 7] = [
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ];
        let (width, height) = image.dimensions();
        let mut rows = Vec::new();
        for (left, top, across, down) in PASSES {
            for y in (top..height).step_by(down) {
                rows.push(0);
                let pixels = (left..width).step_by(across);
                rows.extend(pixels.flat_map(|x| image.get_pixel(x, y).0));
            }
        }
        // As the one row of a grey picture they deflate to the bytes an interlaced one needs: a row starts
        // with its filter, 0 for none.
        let mut grey = Vec::new();
        let mut encoder = png::Encoder::new(&mut grey, u32::try_from(rows.len() - 1).unwrap(), 1);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rows[1..]).unwrap();
        writer.finish().unwrap();
        let start = grey.windows(4).position(|name| name == b"IDAT").unwrap() + 4;
        let length = u32::from_be_bytes(grey[start - 8..start - 4].try_into().unwrap());

        let mut info = png::Info::with_size(width, height);
        info.color_type = png::ColorType::Rgb;
        info.interlaced = true;
        let mut png = Vec::new();
        let encoder = png::Encoder::with_info(&mut png, info).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_chunk(png::chunk::IDAT, &grey[start..][..length as usize])
            .unwrap();
        writer.finish().unwrap();
        png
    }

    fn colour_at(image: &RgbaImage, x: u32, y: u32) -> [u8; 3] {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        [r, g, b]
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 24)
    }

    #[test]
    fn a_png_is_scaled_to_fit_keeping_its_aspect_ratio() {
        let picture = halves(400, 200);
        for png in [png_of(&picture), interlaced(&picture)] {
            let thumbnail = thumbnail(Cursor::new(png), 100).unwrap();
            assert_eq!(
                (
                    thumbnail.dimensions(),
                    colour_at(&thumbnail, 10, 25),
                    colour_at(&thumbnail, 90, 25)
                ),
                ((100, 50), [255, 0, 0], [0, 0, 255])
            );
        }
    }

    #[test]
    fn a_jpeg_is_scaled_to_fit_keeping_its_aspect_ratio() {
        let thumbnail = thumbnail(Cursor::new(jpeg_of(&halves(800, 400))), 100).unwrap();
        let (left, right) = (colour_at(&thumbnail, 10, 25), colour_at(&thumbnail, 90, 25));
        assert!(
            thumbnail.dimensions() == (100, 50) && close(left, [255, 0, 0]) && close(right, [0, 0, 255]),
            "{:?} {left:?} {right:?}",
            thumbnail.dimensions()
        );
    }

    /// `jpeg` with an EXIF APP1 segment after its SOI marker giving `orientation`.
    fn with_exif_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        tiff.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
        let segment = [b"Exif\0\0".as_slice(), &tiff].concat();
        let length = u16::try_from(segment.len() + 2).unwrap().to_be_bytes();
        [&jpeg[..2], &[0xff, 0xe1], &length, &segment, &jpeg[2..]].concat()
    }

    #[test]
    fn a_photo_stored_on_its_side_is_turned_upright() {
        let rotated = with_exif_orientation(&jpeg_of(&halves(800, 400)), 6);
        let thumbnail = thumbnail(Cursor::new(rotated), 100).unwrap();
        let (top, bottom) = (colour_at(&thumbnail, 25, 10), colour_at(&thumbnail, 25, 90));
        assert!(
            thumbnail.dimensions() == (50, 100) && close(top, [255, 0, 0]) && close(bottom, [0, 0, 255]),
            "{:?} {top:?} {bottom:?}",
            thumbnail.dimensions()
        );
    }

    #[test]
    fn a_small_image_is_not_enlarged() {
        let thumbnail = thumbnail(Cursor::new(png_of(&halves(40, 30))), 100).unwrap();
        assert_eq!(thumbnail.dimensions(), (40, 30));
    }

    #[test]
    fn a_tiny_jpeg_claiming_to_be_huge_is_not_decoded() {
        let mut jpeg = jpeg_of(&halves(16, 16));
        let frame = jpeg.windows(2).position(|marker| marker == [0xff, 0xc0]).unwrap();
        jpeg[frame + 5..frame + 9].copy_from_slice(&[0xff; 4]);
        assert!(jpeg.len() < 2048);
        assert_eq!(thumbnail(Cursor::new(jpeg), 100), None);
    }

    #[test]
    fn something_that_is_not_an_image_has_no_thumbnail() {
        assert_eq!(thumbnail(Cursor::new(b"%PDF-1.7".to_vec()), 100), None);
    }

    const FILE_VARIABLE: &str = "RUST_MAIL_THUMBNAIL_OF";

    /// What `decode` adds to peak resident memory with the image at `RUST_MAIL_THUMBNAIL_OF`, printed with
    /// the side it answers for [`decoded_apart`], which runs it in a process of its own. Without the
    /// variable it does nothing. The `small` images are decoded first, so the pages of this large test
    /// binary that the decoders run from are already resident and not counted.
    #[cfg(target_os = "linux")]
    pub(crate) fn report_growth(small: &[Vec<u8>], decode: impl Fn(Vec<u8>) -> u32) {
        let Some(path) = std::env::var_os(FILE_VARIABLE) else {
            return;
        };
        let image = std::fs::read(path).unwrap();
        for small in small {
            assert!(decode(small.clone()) > 0);
        }
        let kib = |field: &str| -> u64 {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let line = status.lines().find(|line| line.starts_with(field)).unwrap();
            line.split_whitespace().nth(1).unwrap().parse().unwrap()
        };
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        let before = kib("VmRSS:");
        let side = decode(image);
        let growth = kib("VmHWM:").saturating_sub(before) * 1024;
        println!("decoded-side {side} growth {growth}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decode_and_report_growth() {
        let small = [png_of(&noise(1600, 16)), jpeg_of(&noise(1600, 16))];
        report_growth(&small, |image| {
            thumbnail(Cursor::new(image), 160).map_or(0, |image| image.width().max(image.height()))
        });
    }

    /// The side `test`, which calls [`report_growth`], decodes the encoded `image` to, and the peak memory
    /// that added, in a process of its own: in this one, the memory that made the image could be reused
    /// unseen. It is kept on one CPU, because Linux counts resident memory per CPU and reads it wrong by up
    /// to a batch of pages for each one the process ran on.
    #[cfg(target_os = "linux")]
    pub(crate) fn decoded_apart(image: &[u8], test: &str) -> (u32, u64) {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), image).unwrap();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let allowed = status
            .lines()
            .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
            .unwrap();
        let cpu = allowed.trim().split([',', '-']).next().unwrap();
        let output = std::process::Command::new("taskset")
            .args(["--cpu-list", cpu])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(FILE_VARIABLE, file.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let report = stdout
            .lines()
            .find_map(|line| Some(line.split_once("decoded-side ")?.1))
            .unwrap_or_else(|| panic!("no report in {stdout}"));
        let (side, growth) = report.split_once(" growth ").unwrap();
        (side.parse().unwrap(), growth.parse().unwrap())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn perf_a_large_photo_is_never_decoded_whole() {
        let photo = noise(2000, 2000);
        assert!(photo.len() > 11 * MIB);
        for encoded in [png_of(&photo), jpeg_of(&photo)] {
            let (side, growth) = decoded_apart(&encoded, "thumbnail::tests::decode_and_report_growth");
            assert!(side == 160 && growth < 10 << 20, "{side} {growth}");
        }
    }
}
