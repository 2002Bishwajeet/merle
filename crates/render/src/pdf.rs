//! Paints a slice of a laid-out document onto a PDF page. Blitz hands a painter glyph ids and
//! positions but not their characters, so each run of glyphs is looked up again in the
//! document's own lines for its text: that is what makes the PDF's text selectable.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;

use anyrender::{
    AntiAliasing, BoxShadowKind, Filter, Glyph, GlyphPixelSnap, MaskMode, NonUniformRoundedRect,
    NormalizedCoord, Paint, PaintRef, PaintScene, RenderContext,
};
use blitz_dom::node::{ListItemLayoutPosition, Marker, TextBrush};
use blitz_dom::{BaseDocument, NodeId};
use krilla::geom::{Path, PathBuilder, Point, Size, Transform};
use krilla::image::Image;
use krilla::num::NormalizedF32;
use krilla::paint::{FillRule, LinearGradient, Pattern, RadialGradient, SpreadMethod, Stop};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph, Tag};
use krilla::{blend, color::rgb};
use parley::{GlyphRun, Layout, PositionedLayoutItem, Run};
use peniko::color::Srgb;
use peniko::kurbo::{Affine, PathEl, Rect, Shape, Stroke, Vec2};
use peniko::{
    BlendMode, Color, Extend, Fill, FontData, Gradient, GradientKind, ImageBrushRef, Mix, StyleRef,
};

use crate::print::{Slice, Span};

/// Pixels per inch a picture keeps on paper: what a printer shows of a photo.
const PICTURE_DPI: f64 = 200.;
/// How finely curves are cut into the segments PDF has.
const TOLERANCE: f64 = 0.1;

/// The fonts of a PDF, each embedded once.
#[derive(Default)]
pub(crate) struct Fonts(HashMap<FontKey, Option<Font>>);

/// A font's file, its index there and its variations.
type FontKey = (u64, u32, Vec<([u8; 4], u32)>);

impl Fonts {
    fn get(&mut self, font: &FontData, variations: &[([u8; 4], f32)]) -> Option<Font> {
        let key = (
            font.data.id(),
            font.index,
            variations
                .iter()
                .map(|(tag, value)| (*tag, value.to_bits()))
                .collect(),
        );
        self.0
            .entry(key)
            .or_insert_with(|| {
                let (data, _) = font.data.clone().into_raw_parts();
                let variations: Vec<_> = variations
                    .iter()
                    .map(|(tag, value)| (Tag::new(tag), *value))
                    .collect();
                Font::new_variable(data.into(), font.index, &variations)
            })
            .clone()
    }
}

/// The text of a run of glyphs, and where it is.
struct RunText {
    text: String,
    /// The bytes of `text` each glyph stands for, in the order they are painted.
    glyphs: Vec<Range<usize>>,
    variations: Vec<([u8; 4], f32)>,
    /// Where its lines start, in logical pixels on the document.
    origin: (f32, f32),
    /// The line it is on.
    line: Span,
}

/// The runs of glyphs on a slice of a document, by what they paint. Rows of a table can paint the
/// same run at the same place of their own lines, so a key can have several.
#[derive(Default)]
pub(crate) struct Runs(HashMap<u64, Vec<RunText>>);

impl Runs {
    /// Notes the runs of `layout`, whose text is `text` and which starts at `origin`, on the lines
    /// that `slice` shows.
    pub(crate) fn add(&mut self, layout: &Layout<TextBrush>, text: &str, origin: (f32, f32), slice: &Slice) {
        for line in layout.lines() {
            let Some(span) = line_span(&line, origin.1).filter(|span| slice.shows(*span)) else {
                continue;
            };
            let mut run_index = None;
            let mut ranges = Vec::new().into_iter();
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                if run_index != Some(run.index()) {
                    run_index = Some(run.index());
                    ranges = glyph_ranges(run).into_iter();
                }
                let glyphs: Vec<_> = ranges.by_ref().take(glyph_run.glyphs().count()).collect();
                let start = glyphs.iter().map(|range| range.start).min().unwrap_or(0);
                let end = glyphs.iter().map(|range| range.end).max().unwrap_or(0);
                let shift = |range: &Range<usize>| range.start - start..range.end - start;
                let Some(shown) = text.get(start..end) else {
                    continue;
                };
                self.0.entry(run_key(&glyph_run)).or_default().push(RunText {
                    text: shown.to_owned(),
                    glyphs: glyphs.iter().map(shift).collect(),
                    variations: run
                        .synthesis()
                        .variation_settings()
                        .map(|(tag, value)| (tag.to_bytes(), value))
                        .collect(),
                    origin,
                    line: span,
                });
            }
        }
    }

    /// Notes the marker of the list item `node`, whose content starts at `origin`: Blitz lays it
    /// out apart from the item's text.
    pub(crate) fn add_marker(&mut self, doc: &BaseDocument, node: NodeId, origin: (f32, f32), slice: &Slice) {
        let item = doc
            .get_node(node)
            .and_then(|node| node.element_data()?.list_item_data.as_deref());
        if let Some(item) = item
            && let ListItemLayoutPosition::Outside(layout) = &item.position
        {
            let text = match &item.marker {
                Marker::Char(marker) => marker.to_string(),
                Marker::String(marker) => marker.clone(),
            };
            self.add(layout, &text, origin, slice);
        }
    }

    /// The run painted as `key` nearest to `origin`.
    fn find(&self, key: u64, origin: (f64, f64)) -> Option<&RunText> {
        let distance = |run: &RunText| {
            (f64::from(run.origin.0) - origin.0).powi(2) + (f64::from(run.origin.1) - origin.1).powi(2)
        };
        self.0
            .get(&key)?
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }
}

/// Where the text of `line` is, from the top of its tallest letters to the bottom of its deepest, in
/// a layout that starts at `top`; nothing for a blank line.
pub(crate) fn line_span(line: &parley::Line<'_, TextBrush>, top: f32) -> Option<Span> {
    line.items()
        .filter_map(|item| match item {
            PositionedLayoutItem::GlyphRun(run) => Some(run),
            PositionedLayoutItem::InlineBox(_) => None,
        })
        .filter(|run| run.run().font_size() > 0. && run.advance() > 0.)
        .map(|run| {
            let metrics = run.run().font_metrics();
            Span {
                top: top + run.baseline() - metrics.ascent,
                bottom: top + run.baseline() + metrics.descent,
            }
        })
        .reduce(Span::with)
}

/// The bytes of text each glyph of `run` stands for, in the order they are painted. All glyphs of a
/// ligature stand for all of its letters.
fn glyph_ranges(run: &Run<'_, TextBrush>) -> Vec<Range<usize>> {
    let mut atoms: Vec<(Range<usize>, usize)> = Vec::new();
    for cluster in run.clusters() {
        match atoms.last_mut() {
            Some((range, _)) if cluster.is_ligature_continuation() => range.end = cluster.text_range().end,
            _ => atoms.push((cluster.text_range(), cluster.glyphs().count())),
        }
    }
    if run.is_rtl() {
        atoms.reverse();
    }
    atoms
        .into_iter()
        .flat_map(|(range, glyphs)| std::iter::repeat_n(range, glyphs))
        .collect()
}

fn run_key(run: &GlyphRun<'_, TextBrush>) -> u64 {
    let glyphs = run.positioned_glyphs().map(|glyph| (glyph.id, glyph.x, glyph.y));
    glyphs_key(run.run().font(), run.run().font_size(), glyphs)
}

fn glyphs_key(font: &FontData, font_size: f32, glyphs: impl Iterator<Item = (u32, f32, f32)>) -> u64 {
    let mut hasher = DefaultHasher::new();
    (font.data.id(), font.index, font_size.to_bits()).hash(&mut hasher);
    for (id, x, y) in glyphs {
        (id, x.to_bits(), y.to_bits()).hash(&mut hasher);
    }
    hasher.finish()
}

/// What Blitz paints a slice of a document with. Shadows, filters and masks have no place here: the
/// stylesheet for printing leaves them out.
pub(crate) struct PdfPainter<'a, 'page> {
    pub(crate) surface: &'a mut Surface<'page>,
    pub(crate) fonts: &'a mut Fonts,
    /// The pictures of the document that are on the PDF already.
    pub(crate) pictures: &'a mut HashMap<(u64, u32, u32), Image>,
    pub(crate) runs: &'a Runs,
    pub(crate) slice: &'a Slice,
    /// Points per logical pixel.
    pub(crate) scale: f64,
    /// How many pushes onto the surface each open layer took.
    pub(crate) layers: Vec<u8>,
}

impl PdfPainter<'_, '_> {
    /// Fills or strokes `path` with `brush`, whose own space `brush_transform` puts on the page.
    fn draw(&mut self, path: &Path, brush: &PaintRef<'_>, brush_transform: Affine, paint: Painting) {
        let (brush, opacity) = match brush {
            Paint::Solid(color) => (krilla_color(*color).into(), color.components[3]),
            Paint::Gradient(gradient) => match krilla_gradient(gradient, brush_transform) {
                Some(gradient) => (gradient, 1.),
                None => return,
            },
            Paint::Image(image) => {
                if let Some(pattern) = self.pattern(*image, brush_transform) {
                    (pattern.into(), image.sampler.alpha)
                } else {
                    return;
                }
            }
            Paint::Resource(_) | Paint::Custom(_) | Paint::Pattern(_) => return,
        };
        let opacity = opacity_of(opacity);
        match paint {
            Painting::Fill(rule) => {
                self.surface.set_stroke(None);
                self.surface.set_fill(Some(krilla::paint::Fill {
                    paint: brush,
                    opacity,
                    rule,
                }));
            }
            Painting::Stroke(width) => {
                self.surface.set_fill(None);
                self.surface.set_stroke(Some(krilla::paint::Stroke {
                    paint: brush,
                    width,
                    opacity,
                    ..Default::default()
                }));
            }
        }
        self.surface.draw_path(path);
    }

    /// `image` repeated as a pattern, whose own space `transform` puts on the page.
    fn pattern(&mut self, image: ImageBrushRef<'_>, transform: Affine) -> Option<Pattern> {
        let (width, height) = (image.image.width as f32, image.image.height as f32);
        let picture = self.picture(image, transform)?;
        let mut builder = self.surface.stream_builder();
        let mut surface = builder.surface();
        surface.draw_image(picture, Size::from_wh(width, height)?);
        surface.finish();
        Some(Pattern {
            stream: builder.finish(),
            transform: krilla_transform(transform),
            width,
            height,
        })
    }

    /// `image` as the PDF holds it, at no more than [`PICTURE_DPI`] where `transform` puts it.
    fn picture(&mut self, image: ImageBrushRef<'_>, transform: Affine) -> Option<Image> {
        let (width, height) = (image.image.width, image.image.height);
        let [a, b, c, d, _, _] = transform.as_coeffs();
        let pixels = |length: u32, stretch: f64| {
            let shown = f64::from(length) * stretch * self.scale / 72. * PICTURE_DPI;
            crate::pixels(shown.ceil() as f32).clamp(1, length.max(1))
        };
        let size = (pixels(width, a.hypot(b)), pixels(height, c.hypot(d)));
        let key = (image.image.data.id(), size.0, size.1);
        if let Some(picture) = self.pictures.get(&key) {
            return Some(picture.clone());
        }
        let rgba = image::RgbaImage::from_raw(width, height, image.image.data.data().to_vec())?;
        let rgba = match size == (width, height) {
            true => rgba,
            false => image::imageops::thumbnail(&rgba, size.0, size.1),
        };
        let picture = Image::from_rgba8(rgba.into_raw(), size.0, size.1);
        self.pictures.insert(key, picture.clone());
        Some(picture)
    }
}

#[derive(Clone, Copy)]
enum Painting {
    Fill(FillRule),
    Stroke(f32),
}

impl RenderContext for PdfPainter<'_, '_> {}

impl PaintScene for PdfPainter<'_, '_> {
    fn reset(&mut self) {}

    fn push_layer(
        &mut self,
        fill: Fill,
        blend: impl Into<BlendMode>,
        alpha: f32,
        transform: Affine,
        clip: &impl Shape,
        _filter: Option<std::sync::Arc<Filter>>,
        _backdrop_filter: Option<std::sync::Arc<Filter>>,
    ) {
        self.push_clip_layer(fill, transform, clip);
        let mut pushed = 0;
        if let Some(blend) = krilla_blend(blend.into().mix) {
            self.surface.push_blend_mode(blend);
            pushed += 1;
        }
        // Blitz isolates a layer with an opacity just below 1.
        if alpha < 1. - f32::EPSILON * 2. {
            self.surface.push_opacity(opacity_of(alpha));
            pushed += 1;
        }
        if let Some(pushes) = self.layers.last_mut() {
            *pushes += pushed;
        }
    }

    fn push_clip_layer(&mut self, fill: Fill, transform: Affine, clip: &impl Shape) {
        // An empty clip shows nothing, but PDF has no empty path to clip to.
        let nothing = || {
            krilla_path(
                &Rect::new(-1., -1., -1., -1.).to_path(TOLERANCE),
                Affine::IDENTITY,
            )
        };
        let path = krilla_path(clip, transform).or_else(nothing);
        if let Some(path) = &path {
            self.surface.push_clip_path(path, &fill_rule(fill));
        }
        self.layers.push(u8::from(path.is_some()));
    }

    fn push_mask_layer(&mut self, fill: Fill, _mode: MaskMode, transform: Affine, clip: &impl Shape) {
        self.push_clip_layer(fill, transform, clip);
    }

    fn pop_layer(&mut self) {
        for _ in 0..self.layers.pop().unwrap_or(0) {
            self.surface.pop();
        }
    }

    fn stroke<'a>(
        &mut self,
        style: &Stroke,
        transform: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        _anti_aliasing: AntiAliasing,
    ) {
        let [a, b, c, d, _, _] = transform.as_coeffs();
        let width = style.width * (a * d - b * c).abs().sqrt();
        // Dashes become shapes of their own: PDF counts them in another space.
        let dashed;
        let path = match style.dash_pattern.is_empty() {
            true => krilla_path(shape, transform),
            false => {
                dashed = peniko::kurbo::BezPath::from_iter(peniko::kurbo::dash(
                    shape.path_elements(TOLERANCE),
                    style.dash_offset,
                    &style.dash_pattern,
                ));
                krilla_path(&dashed, transform)
            }
        };
        if let Some(path) = path {
            self.draw(
                &path,
                &brush.into(),
                transform * brush_transform.unwrap_or_default(),
                Painting::Stroke(width as f32),
            );
        }
    }

    fn fill<'a>(
        &mut self,
        style: Fill,
        transform: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        _anti_aliasing: AntiAliasing,
    ) {
        let brush = brush.into();
        let Some(path) = krilla_path(shape, transform) else {
            return;
        };
        let brush_transform = transform * brush_transform.unwrap_or_default();
        if let Paint::Image(image) = &brush {
            let (width, height) = (f64::from(image.image.width), f64::from(image.image.height));
            let bounds = shape.bounding_box();
            let repeats = |extend, length: f64, shown: f64| extend != Extend::Pad && shown > length + 0.5;
            let whole = !repeats(image.sampler.x_extend, width, bounds.x1)
                && !repeats(image.sampler.y_extend, height, bounds.y1);
            if whole {
                if let Some(size) = Size::from_wh(width as f32, height as f32)
                    && let Some(picture) = self.picture(*image, brush_transform)
                {
                    self.surface.push_clip_path(&path, &fill_rule(style));
                    self.surface.push_opacity(opacity_of(image.sampler.alpha));
                    self.surface.push_transform(&krilla_transform(brush_transform));
                    self.surface.draw_image(picture, size);
                    for _ in 0..3 {
                        self.surface.pop();
                    }
                }
                return;
            }
        }
        self.draw(&path, &brush, brush_transform, Painting::Fill(fill_rule(style)));
    }

    fn draw_glyphs<'a, 's: 'a>(
        &'s mut self,
        font: &'a FontData,
        font_size: f32,
        _pixel_snap: GlyphPixelSnap,
        _normalized_coords: &'a [NormalizedCoord],
        _embolden: Vec2,
        _style: impl Into<StyleRef<'a>>,
        brush: impl Into<PaintRef<'a>>,
        brush_alpha: f32,
        transform: Affine,
        glyph_transform: Option<Affine>,
        glyphs: impl Iterator<Item = Glyph> + Clone,
        _anti_aliasing: AntiAliasing,
    ) {
        let Some(first) = glyphs.clone().next() else {
            return;
        };
        let baseline = (transform * peniko::kurbo::Point::new(first.x.into(), first.y.into())).y;
        let reach = f64::from(font_size) * 2.;
        let height = f64::from(self.slice.end - self.slice.start);
        if baseline < -reach || baseline > height + reach {
            return;
        }
        let key = glyphs_key(
            font,
            font_size,
            glyphs.clone().map(|glyph| (glyph.id, glyph.x, glyph.y)),
        );
        let [_, _, _, _, x, y] = transform.as_coeffs();
        let run = self.runs.find(key, (x, y + f64::from(self.slice.start)));
        let shown = match run {
            Some(run) => self.slice.prints(run.line),
            None => (0. ..height).contains(&baseline),
        };
        if !shown {
            return;
        }
        let Some(pdf_font) = self
            .fonts
            .get(font, run.map_or(&[][..], |run| &run.variations[..]))
        else {
            return;
        };
        let Paint::Solid(color) = brush.into() else {
            return;
        };
        let glyphs: Vec<Glyph> = glyphs.collect();
        let placed: Vec<KrillaGlyph> = glyphs
            .iter()
            .enumerate()
            .map(|(at, glyph)| {
                let next = glyphs.get(at + 1).unwrap_or(glyph);
                KrillaGlyph::new(
                    GlyphId::new(glyph.id),
                    (next.x - glyph.x) / font_size,
                    0.,
                    (first.y - glyph.y) / font_size,
                    0.,
                    run.and_then(|run| run.glyphs.get(at).cloned()).unwrap_or(0..0),
                    None,
                )
            })
            .collect();
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(krilla::paint::Fill {
            paint: krilla_color(color).into(),
            opacity: opacity_of(color.components[3] * brush_alpha),
            rule: FillRule::NonZero,
        }));
        let placement = transform
            * Affine::translate((f64::from(first.x), f64::from(first.y)))
            * glyph_transform.unwrap_or_default();
        self.surface.push_transform(&krilla_transform(placement));
        self.surface.draw_glyphs(
            Point::from_xy(0., 0.),
            &placed,
            pdf_font,
            run.map_or("", |run| &run.text),
            font_size,
            false,
        );
        self.surface.pop();
    }

    fn draw_box_shadow(
        &mut self,
        _transform: Affine,
        _box_shape: &NonUniformRoundedRect,
        _offset: Vec2,
        _spread: f64,
        _std_dev: f64,
        _color: Color,
        _kind: BoxShadowKind,
    ) {
    }
}

fn fill_rule(fill: Fill) -> FillRule {
    match fill {
        Fill::NonZero => FillRule::NonZero,
        Fill::EvenOdd => FillRule::EvenOdd,
    }
}

fn krilla_color(color: Color) -> rgb::Color {
    let rgba = color.to_rgba8();
    rgb::Color::new(rgba.r, rgba.g, rgba.b)
}

fn opacity_of(alpha: f32) -> NormalizedF32 {
    NormalizedF32::new(alpha.clamp(0., 1.)).unwrap_or(NormalizedF32::ONE)
}

fn krilla_transform(transform: Affine) -> Transform {
    let [a, b, c, d, e, f] = transform.as_coeffs().map(|value| value as f32);
    Transform::from_row(a, b, c, d, e, f)
}

/// `shape` put on the page by `transform`, or `None` for one with nothing in it.
fn krilla_path(shape: &impl Shape, transform: Affine) -> Option<Path> {
    let mut path = PathBuilder::new();
    let point = |point: peniko::kurbo::Point| {
        let point = transform * point;
        (point.x as f32, point.y as f32)
    };
    for element in shape.path_elements(TOLERANCE) {
        match element {
            PathEl::MoveTo(to) => {
                let (x, y) = point(to);
                path.move_to(x, y);
            }
            PathEl::LineTo(to) => {
                let (x, y) = point(to);
                path.line_to(x, y);
            }
            PathEl::QuadTo(control, to) => {
                let ((x1, y1), (x, y)) = (point(control), point(to));
                path.quad_to(x1, y1, x, y);
            }
            PathEl::CurveTo(first, second, to) => {
                let ((x1, y1), (x2, y2), (x, y)) = (point(first), point(second), point(to));
                path.cubic_to(x1, y1, x2, y2, x, y);
            }
            PathEl::ClosePath => path.close(),
        }
    }
    path.finish()
}

fn krilla_blend(mix: Mix) -> Option<blend::BlendMode> {
    Some(match mix {
        Mix::Normal => return None,
        Mix::Multiply => blend::BlendMode::Multiply,
        Mix::Screen => blend::BlendMode::Screen,
        Mix::Overlay => blend::BlendMode::Overlay,
        Mix::Darken => blend::BlendMode::Darken,
        Mix::Lighten => blend::BlendMode::Lighten,
        Mix::ColorDodge => blend::BlendMode::ColorDodge,
        Mix::ColorBurn => blend::BlendMode::ColorBurn,
        Mix::HardLight => blend::BlendMode::HardLight,
        Mix::SoftLight => blend::BlendMode::SoftLight,
        Mix::Difference => blend::BlendMode::Difference,
        Mix::Exclusion => blend::BlendMode::Exclusion,
        Mix::Hue => blend::BlendMode::Hue,
        Mix::Saturation => blend::BlendMode::Saturation,
        Mix::Color => blend::BlendMode::Color,
        Mix::Luminosity => blend::BlendMode::Luminosity,
    })
}

/// `gradient` in the space `transform` puts on the page. A sweep, which mail hardly ever has, is
/// painted in its first colour.
fn krilla_gradient(gradient: &Gradient, transform: Affine) -> Option<krilla::paint::Paint> {
    let stops: Vec<Stop> = gradient
        .stops
        .iter()
        .map(|stop| {
            let color = stop.color.to_alpha_color::<Srgb>();
            Stop {
                offset: opacity_of(stop.offset),
                color: krilla_color(color).into(),
                opacity: opacity_of(color.components[3]),
            }
        })
        .collect();
    let spread_method = match gradient.extend {
        Extend::Pad => SpreadMethod::Pad,
        Extend::Repeat => SpreadMethod::Repeat,
        Extend::Reflect => SpreadMethod::Reflect,
    };
    let transform = krilla_transform(transform);
    Some(match gradient.kind {
        GradientKind::Linear(line) => LinearGradient {
            x1: line.start.x as f32,
            y1: line.start.y as f32,
            x2: line.end.x as f32,
            y2: line.end.y as f32,
            transform,
            spread_method,
            stops,
            anti_alias: true,
        }
        .into(),
        GradientKind::Radial(circles) => RadialGradient {
            fx: circles.start_center.x as f32,
            fy: circles.start_center.y as f32,
            fr: circles.start_radius,
            cx: circles.end_center.x as f32,
            cy: circles.end_center.y as f32,
            cr: circles.end_radius,
            transform,
            spread_method,
            stops,
            anti_alias: true,
        }
        .into(),
        GradientKind::Sweep(_) => krilla_color(gradient.stops.first()?.color.to_alpha_color::<Srgb>()).into(),
    })
}
