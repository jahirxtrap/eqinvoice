use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::{ColorType, DynamicImage, GenericImageView, ImageFormat};
use pdf_writer::{Filter, Finish, Pdf, Ref};

use super::canvas::{Canvas, Ink, Point, Segment, rounded};
use crate::drawing::{Typeface, contents, deflated};
use crate::errors::{Result, unusable};
use crate::xml::Element;

const LOCKUP_MARK: f64 = 28.0;
const LOCKUP_NAME: f64 = 17.0;
const LOCKUP_GAP: f64 = 8.0;
/// The name's size as a fraction of its mark's height.
pub const NAME_SIZE: f64 = LOCKUP_NAME / LOCKUP_MARK;
/// The gap between the mark and the name, as a fraction of the mark's height.
pub const NAME_GAP: f64 = LOCKUP_GAP / LOCKUP_MARK;
const HEX_DIGITS: usize = 6;

/// The issuer's logo on its printed copies.
#[derive(Clone, Debug, PartialEq)]
pub enum Logo {
    Image(ImageLogo),
    Mark(MarkLogo),
}

/// A picture, and optionally its version for one ink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageLogo {
    pub path: PathBuf,
    pub one_ink_path: Option<PathBuf>,
}

/// A mark of straight shapes and a name in its own typeface, both read from SVG files.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkLogo {
    pub mark: PathBuf,
    pub name: PathBuf,
    pub font: PathBuf,
    pub name_size: f64,
    pub gap: f64,
}

/// A logo read and measured, ready to be drawn at its height.
#[derive(Clone, Debug)]
pub(super) enum Drawn {
    Image { picture: Arc<Picture>, height: f64 },
    Lockup(Box<Lockup>),
}

impl Logo {
    pub(super) fn drawn(&self, height: f64, one_ink: bool) -> Result<Drawn> {
        match self {
            Self::Image(logo) => {
                let ink = logo.one_ink_path.as_ref().filter(|_| one_ink);
                let picture = Arc::new(Picture::read(ink.unwrap_or(&logo.path))?);
                Ok(Drawn::Image { picture, height })
            }
            Self::Mark(logo) => Ok(Drawn::Lockup(Box::new(Lockup::read(logo, height, one_ink)?))),
        }
    }
}

impl Drawn {
    pub fn width(&self) -> f64 {
        match self {
            Self::Image { picture, height } => height * picture.ratio(),
            Self::Lockup(held) => held.width,
        }
    }

    pub fn height(&self) -> f64 {
        match self {
            Self::Image { height, .. } => *height,
            Self::Lockup(held) => held.height,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, x: f64, y: f64) {
        match self {
            Self::Image { picture, height } => canvas.place(picture, x, y, self.width(), *height),
            Self::Lockup(held) => held.draw(canvas, x, y),
        }
    }
}

/// A picture as a PDF holds it: its pixels, how they are packed and their transparency.
#[derive(Debug)]
pub(super) struct Picture {
    width: u32,
    height: u32,
    grey: bool,
    data: Vec<u8>,
    filter: Filter,
    alpha: Option<Vec<u8>>,
}

impl Picture {
    fn read(path: &Path) -> Result<Self> {
        let bytes = contents(path)?;
        let broken = |reason: image::ImageError| {
            unusable(format!("{} is no picture: {reason}", path.display()))
        };
        let format = image::guess_format(&bytes).map_err(broken)?;
        let image = image::load_from_memory_with_format(&bytes, format).map_err(broken)?;
        let (width, height) = image.dimensions();
        if format == ImageFormat::Jpeg && matches!(image.color(), ColorType::L8 | ColorType::Rgb8) {
            let grey = image.color() == ColorType::L8;
            return Ok(Self {
                width,
                height,
                grey,
                data: bytes,
                filter: Filter::DctDecode,
                alpha: None,
            });
        }
        let grey = !image.color().has_color();
        let alpha = image.color().has_alpha().then(|| {
            deflated(&image.to_rgba8().pixels().map(|pixel| pixel.0[3]).collect::<Vec<_>>())
        });
        let pixels = match (&image, grey) {
            (_, true) => image.to_luma8().into_raw(),
            (DynamicImage::ImageRgb8(held), false) => held.as_raw().clone(),
            _ => image.to_rgb8().into_raw(),
        };
        let data = deflated(&pixels);
        Ok(Self { width, height, grey, data, filter: Filter::FlateDecode, alpha })
    }

    fn ratio(&self) -> f64 {
        f64::from(self.width) / f64::from(self.height)
    }

    pub fn embed(&self, pdf: &mut Pdf, free: &mut impl FnMut() -> Ref) -> Ref {
        let size = |side: u32| i32::try_from(side).unwrap_or(i32::MAX);
        let (id, mask) = (free(), self.alpha.as_ref().map(|alpha| (free(), alpha)));
        let mut written = pdf.image_xobject(id, &self.data);
        written.filter(self.filter);
        written.width(size(self.width)).height(size(self.height)).bits_per_component(8);
        if self.grey {
            written.color_space().device_gray();
        } else {
            written.color_space().device_rgb();
        }
        if let Some((mask, _)) = mask {
            written.s_mask(mask);
        }
        written.finish();
        if let Some((mask, alpha)) = mask {
            let mut written = pdf.image_xobject(mask, alpha);
            written.filter(Filter::FlateDecode);
            written.width(size(self.width)).height(size(self.height)).bits_per_component(8);
            written.color_space().device_gray();
        }
        id
    }
}

#[derive(Clone, Copy, Debug)]
struct Paint<'a> {
    fill: &'a str,
    stroke: &'a str,
    width: f64,
}

const NOTHING: &str = "none";
const UNPAINTED: Paint = Paint { fill: "currentColor", stroke: NOTHING, width: 1.0 };

impl<'a> Paint<'a> {
    fn of(self, node: &'a Element) -> Self {
        Self {
            fill: node.attribute("fill").unwrap_or(self.fill),
            stroke: node.attribute("stroke").unwrap_or(self.stroke),
            width: node
                .attribute("stroke-width")
                .and_then(|width| width.parse().ok())
                .unwrap_or(self.width),
        }
    }
}

/// A paint as the SVG writes it, a CSS variable read by its fallback; one ink overrides all.
fn ink(value: &str, only: Option<Ink>) -> Option<Ink> {
    if value == NOTHING {
        return None;
    }
    only.or_else(|| {
        let found = value.split('#').skip(1).find_map(|held| {
            let digits = held.get(..HEX_DIGITS)?;
            u32::from_str_radix(digits, 16).ok()
        });
        Some(found.map_or(Ink::Black, |rgb| {
            let [_, red, green, blue] = rgb.to_be_bytes();
            Ink::Rgb([red, green, blue].map(|part| f32::from(part) / 255.0))
        }))
    })
}

fn numbers(text: &str) -> Vec<f64> {
    let mut found = Vec::new();
    let mut held = String::new();
    for letter in text.chars().chain([' ']) {
        let goes_on = letter.is_ascii_digit() || (letter == '.' && !held.contains('.'));
        if goes_on {
            held.push(letter);
            continue;
        }
        found.extend(held.parse::<f64>().ok());
        held.clear();
        if letter == '-' || letter == '.' {
            held.push(letter);
        }
    }
    found
}

#[derive(Clone, Debug)]
struct Shape {
    path: Vec<Segment>,
    fill: Option<Ink>,
    stroke: Option<(Ink, f64)>,
}

/// The mark's shapes, each moved to where its groups place it.
fn shapes(node: &Element, paint: Paint, only: Option<Ink>, from: Point) -> Result<Vec<Shape>> {
    let paint = paint.of(node);
    let moved = node.attribute("transform").unwrap_or_default();
    if !moved.is_empty() && !moved.starts_with("translate") {
        return Err(unusable(format!("The mark moves a group in a way it cannot draw: {moved}")));
    }
    let shift = numbers(moved);
    let at = |index: usize| shift.get(index).copied().unwrap_or_default();
    let origin = (from.0 + at(0), from.1 + at(1));
    let mut found = Vec::new();
    for child in node.children() {
        let path = match child.tag.as_str() {
            "g" => {
                found.extend(shapes(child, paint, only, origin)?);
                continue;
            }
            "rect" => rectangle(child, origin),
            "path" => outline(child, origin)?,
            other => {
                return Err(unusable(format!("The mark holds a shape it cannot draw: {other}")));
            }
        };
        let own = paint.of(child);
        let stroke = ink(own.stroke, only).map(|held| (held, own.width));
        found.push(Shape { path, fill: ink(own.fill, only), stroke });
    }
    Ok(found)
}

fn rectangle(node: &Element, from: Point) -> Vec<Segment> {
    let [x, y, width, height, radius] = ["x", "y", "width", "height", "rx"].map(|name| {
        node.attribute(name).and_then(|value| value.parse::<f64>().ok()).unwrap_or_default()
    });
    let (left, near) = (from.0 + x, from.1 + y);
    rounded((left, near), (left + width, near + height), radius, radius)
}

fn outline(node: &Element, from: Point) -> Result<Vec<Segment>> {
    let written = node.attribute("d").unwrap_or_default();
    let straight = |held: char| "MLZ-.,".contains(held) || held.is_ascii_digit();
    if !written.chars().all(|held| straight(held) || held.is_whitespace()) {
        return Err(unusable("The mark draws a curve it cannot follow"));
    }
    let values = numbers(written);
    let (points, _) = values.as_chunks::<2>();
    let mut path: Vec<_> =
        points.iter().map(|[x, y]| Segment::Line((from.0 + x, from.1 + y))).collect();
    if let Some(Segment::Line(first)) = path.first().copied() {
        path[0] = Segment::Move(first);
    }
    path.push(Segment::Close);
    Ok(path)
}

/// The mark and the name beside it.
#[derive(Clone, Debug)]
pub(super) struct Lockup {
    shapes: Vec<Shape>,
    origin: Point,
    scale: f64,
    typeface: Arc<Typeface>,
    runs: Vec<(Vec<u8>, Ink)>,
    size: f64,
    spacing: f64,
    offset: f64,
    width: f64,
    height: f64,
}

fn svg(path: &Path) -> Result<Element> {
    Element::parse_bytes(&contents(path)?)
        .map_err(|broken| unusable(format!("{} is no SVG: {broken}", path.display())))
}

impl Lockup {
    fn read(logo: &MarkLogo, height: f64, one_ink: bool) -> Result<Self> {
        let only = one_ink.then_some(Ink::Black);
        let mark = svg(&logo.mark)?;
        let view = numbers(mark.attribute("viewBox").unwrap_or_default());
        let [left, top, wide, _] = view[..] else {
            return Err(unusable(format!("{} has no viewBox", logo.mark.display())));
        };
        let shapes = shapes(&mark, UNPAINTED, only, (0.0, 0.0))?;

        let name = svg(&logo.name)?;
        let text = name
            .deep("text")
            .ok_or_else(|| unusable(format!("{} holds no <text>", logo.name.display())))?;
        let own = text.attribute("fill").unwrap_or(UNPAINTED.fill);
        let runs: Vec<(String, &str)> = text
            .runs()
            .into_iter()
            .map(|(words, span)| {
                (words, span.and_then(|span| span.attribute("fill")).unwrap_or(own))
            })
            .filter(|(words, _)| !words.is_empty())
            .collect();
        let whole: String = runs.iter().map(|(words, _)| words.as_str()).collect();
        let typeface = Arc::new(Typeface::read(&logo.font, &whole)?);
        let measure = |name: &str| text.attribute(name).and_then(|held| held.parse::<f64>().ok());
        let tracking =
            measure("letter-spacing").unwrap_or(0.0) / measure("font-size").unwrap_or(1.0);
        let size = height * logo.name_size;
        let spacing = tracking * size;
        let offset = height * (1.0 + logo.gap);
        let letters = whole.chars().count() as f64;
        Ok(Self {
            shapes,
            origin: (left, top),
            scale: height / wide,
            runs: runs
                .iter()
                .map(|(words, paint)| {
                    (typeface.encoded(words), ink(paint, only).unwrap_or(Ink::Black))
                })
                .collect(),
            width: offset + typeface.width(&whole) * size + letters * spacing,
            typeface,
            size,
            spacing,
            offset,
            height,
        })
    }

    fn draw(&self, canvas: &mut Canvas, x: f64, y: f64) {
        let (left, top) = (self.origin.0 * self.scale, self.origin.1 * self.scale);
        let matrix = [self.scale, 0.0, 0.0, -self.scale, x - left, y + self.height + top];
        canvas.within(matrix, |canvas| {
            for shape in &self.shapes {
                canvas.shape(&shape.path, shape.fill, shape.stroke);
            }
        });
        let from = (x + self.offset, y + self.typeface.baseline(self.height, self.size));
        canvas.write_glyphs(&self.typeface, &self.runs, from, self.size, self.spacing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_an_svg_writes_them() {
        assert_eq!(numbers("M10-5.5.5,3 L1 2Z"), [10.0, -5.5, 0.5, 3.0, 1.0, 2.0]);
        assert_eq!(numbers("translate(3, -4)"), [3.0, -4.0]);
    }

    #[test]
    fn a_paint_reads_its_colour_its_fallback_or_the_only_ink() {
        assert_eq!(ink("none", None), None);
        assert_eq!(ink("#ff0000", None), Some(Ink::Rgb([1.0, 0.0, 0.0])));
        assert_eq!(ink("var(--mark, #00ff00)", None), Some(Ink::Rgb([0.0, 1.0, 0.0])));
        assert_eq!(ink("currentColor", None), Some(Ink::Black));
        assert_eq!(ink("#ff0000", Some(Ink::Black)), Some(Ink::Black));
    }
}
