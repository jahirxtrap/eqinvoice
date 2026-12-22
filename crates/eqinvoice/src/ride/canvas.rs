use std::io::Write;
use std::sync::Arc;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};

use super::font::{BOLD, REGULAR, encoded};
use super::logo::{Picture, Typeface};

const REGULAR_FONT: Name = Name(b"F1");
const BOLD_FONT: Name = Name(b"F2");
const LOGO_FONT: Name = Name(b"F3");
const LOGO_PICTURE: Name = Name(b"P1");
const ROUND: f64 = 0.4472;
const CATALOG: Ref = Ref::new(1);
const PAGES: Ref = Ref::new(2);
const INFO: Ref = Ref::new(3);
const FIRST_FREE: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ink {
    Black,
    Faint,
    Rule,
    Rgb([f32; 3]),
}

impl Ink {
    fn rgb(self) -> [f32; 3] {
        match self {
            Self::Black => [0.0; 3],
            Self::Faint => [0.45; 3],
            Self::Rule => [0.78; 3],
            Self::Rgb(held) => held,
        }
    }
}

struct Page {
    size: (f64, f64),
    content: Content,
}

/// The pages being drawn, in points from their bottom left corner.
#[derive(Default)]
pub(super) struct Canvas {
    pages: Vec<Page>,
    typeface: Option<Arc<Typeface>>,
    picture: Option<Arc<Picture>>,
}

pub(super) type Point = (f64, f64);

impl Canvas {
    pub fn open_page(&mut self, size: (f64, f64)) {
        self.pages.push(Page { size, content: Content::new() });
    }

    fn content(&mut self) -> &mut Content {
        if self.pages.is_empty() {
            self.open_page((0.0, 0.0));
        }
        let last = self.pages.len() - 1;
        &mut self.pages[last].content
    }

    fn fill(&mut self, ink: Ink) {
        let [red, green, blue] = ink.rgb();
        self.content().set_fill_rgb(red, green, blue);
    }

    fn pen(&mut self, width: f64, ink: Ink) {
        let [red, green, blue] = ink.rgb();
        self.content().set_stroke_rgb(red, green, blue).set_line_width(width as f32);
    }

    /// Runs of text, bold or not, from a point of the baseline, their spaces widened by that.
    pub fn write<'a>(
        &mut self,
        runs: impl Iterator<Item = (&'a str, bool)>,
        from: Point,
        size: f64,
        spacing: f64,
        ink: Ink,
    ) {
        self.fill(ink);
        let content = self.content();
        content.begin_text().next_line(from.0 as f32, from.1 as f32);
        if spacing != 0.0 {
            content.set_word_spacing(spacing as f32);
        }
        for (text, bold) in runs {
            let font = if bold { BOLD_FONT } else { REGULAR_FONT };
            content.set_font(font, size as f32).show(Str(&encoded(text)));
        }
        if spacing != 0.0 {
            content.set_word_spacing(0.0);
        }
        content.end_text();
    }

    /// Glyphs of the logo's own typeface, spaced by its tracking.
    pub fn write_glyphs(
        &mut self,
        typeface: &Arc<Typeface>,
        runs: &[(Vec<u8>, Ink)],
        from: Point,
        size: f64,
        spacing: f64,
    ) {
        self.typeface = Some(typeface.clone());
        self.content()
            .begin_text()
            .set_font(LOGO_FONT, size as f32)
            .set_char_spacing(spacing as f32)
            .next_line(from.0 as f32, from.1 as f32);
        for (glyphs, ink) in runs {
            self.fill(*ink);
            self.content().show(Str(glyphs));
        }
        self.content().set_char_spacing(0.0).end_text();
    }

    pub fn line(&mut self, from: Point, to: Point, width: f64, ink: Ink) {
        self.pen(width, ink);
        self.content()
            .move_to(from.0 as f32, from.1 as f32)
            .line_to(to.0 as f32, to.1 as f32)
            .stroke();
    }

    pub fn bar(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.content().rect(x as f32, y as f32, width as f32, height as f32);
    }

    /// The bars drawn so far, filled with ink.
    pub fn fill_bars(&mut self) {
        self.content().fill_nonzero();
    }

    pub fn set_bar_ink(&mut self) {
        self.fill(Ink::Black);
    }

    fn curve(&mut self, first: Point, second: Point, to: Point) {
        self.content().cubic_to(
            first.0 as f32,
            first.1 as f32,
            second.0 as f32,
            second.1 as f32,
            to.0 as f32,
            to.1 as f32,
        );
    }

    fn go(&mut self, to: Point) {
        self.content().line_to(to.0 as f32, to.1 as f32);
    }

    /// A box by two corners, rounded above and below unless that side stays open.
    pub fn outline(
        &mut self,
        (left, bottom): Point,
        (right, top): Point,
        above: Option<f64>,
        below: Option<f64>,
        width: f64,
    ) {
        self.pen(width, Ink::Black);
        let (up, down) = (above.unwrap_or(0.0), below.unwrap_or(0.0));
        let (near_up, near_down) = (up * ROUND, down * ROUND);
        self.content().move_to(right as f32, (bottom + down) as f32);
        self.go((right, top - up));
        if above.is_some() {
            self.curve((right, top - near_up), (right - near_up, top), (right - up, top));
            self.go((left + up, top));
            self.curve((left + near_up, top), (left, top - near_up), (left, top - up));
        } else {
            self.content().move_to(left as f32, top as f32);
        }
        self.go((left, bottom + down));
        if below.is_some() {
            self.curve(
                (left, bottom + near_down),
                (left + near_down, bottom),
                (left + down, bottom),
            );
            self.go((right - down, bottom));
            self.curve(
                (right - near_down, bottom),
                (right, bottom + near_down),
                (right, bottom + down),
            );
        }
        self.content().stroke();
    }

    /// Whatever `draw` draws, cut by a closed path.
    pub fn inside(&mut self, path: &[Segment], draw: impl FnOnce(&mut Self)) {
        self.content().save_state();
        self.trace(path);
        self.content().clip_nonzero().end_path();
        draw(self);
        self.content().restore_state();
    }

    /// A closed path in its own coordinates, painted as an SVG paints it.
    pub fn shape(&mut self, path: &[Segment], fill: Option<Ink>, stroke: Option<(Ink, f64)>) {
        if let Some(ink) = fill {
            self.fill(ink);
        }
        if let Some((ink, width)) = stroke {
            self.pen(width, ink);
        }
        self.trace(path);
        match (fill, stroke) {
            (Some(_), Some(_)) => self.content().fill_nonzero_and_stroke(),
            (Some(_), None) => self.content().fill_nonzero(),
            (None, Some(_)) => self.content().stroke(),
            (None, None) => self.content().end_path(),
        };
    }

    fn trace(&mut self, path: &[Segment]) {
        for segment in path {
            match *segment {
                Segment::Move(to) => {
                    self.content().move_to(to.0 as f32, to.1 as f32);
                }
                Segment::Line(to) => self.go(to),
                Segment::Curve(first, second, to) => self.curve(first, second, to),
                Segment::Close => {
                    self.content().close_path();
                }
            }
        }
    }

    /// Whatever `draw` draws, in coordinates moved and scaled by a matrix.
    pub fn within(&mut self, matrix: [f64; 6], draw: impl FnOnce(&mut Self)) {
        self.content().save_state().transform(matrix.map(|value| value as f32));
        draw(self);
        self.content().restore_state();
    }

    pub fn place(&mut self, picture: &Arc<Picture>, x: f64, y: f64, width: f64, height: f64) {
        self.picture = Some(picture.clone());
        self.within([width, 0.0, 0.0, height, x, y], |canvas| {
            canvas.content().x_object(LOGO_PICTURE);
        });
    }

    /// The PDF, its streams compressed unless they are to be read.
    pub fn finish(self, title: &str, compressed: bool) -> Vec<u8> {
        let mut pdf = Pdf::new();
        let mut next = Ref::new(FIRST_FREE);
        let mut free = move || next.bump();
        pdf.catalog(CATALOG).pages(PAGES);
        pdf.document_info(INFO)
            .title(TextStr(title))
            .producer(TextStr(concat!("eqinvoice ", env!("CARGO_PKG_VERSION"))));

        let (regular, bold) = (free(), free());
        for (id, name) in [(regular, REGULAR), (bold, BOLD)] {
            pdf.type1_font(id)
                .base_font(Name(name.as_bytes()))
                .encoding_predefined(Name(b"WinAnsiEncoding"));
        }
        let typeface = self.typeface.map(|held| held.embed(&mut pdf, &mut free));
        let picture = self.picture.map(|held| held.embed(&mut pdf, &mut free));

        let pages: Vec<_> = self.pages.iter().map(|_| (free(), free())).collect();
        pdf.pages(PAGES)
            .kids(pages.iter().map(|(page, _)| *page))
            .count(i32::try_from(pages.len()).unwrap_or(i32::MAX));
        for (page, (id, content)) in self.pages.into_iter().zip(pages) {
            let mut written = pdf.page(id);
            written
                .parent(PAGES)
                .media_box(Rect::new(0.0, 0.0, page.size.0 as f32, page.size.1 as f32))
                .contents(content);
            let mut resources = written.resources();
            let mut fonts = resources.fonts();
            fonts.pair(REGULAR_FONT, regular).pair(BOLD_FONT, bold);
            if let Some(typeface) = typeface {
                fonts.pair(LOGO_FONT, typeface);
            }
            fonts.finish();
            if let Some(picture) = picture {
                resources.x_objects().pair(LOGO_PICTURE, picture);
            }
            resources.finish();
            written.finish();
            let drawn = page.content.finish();
            if compressed {
                pdf.stream(content, &deflated(&drawn)).filter(Filter::FlateDecode);
            } else {
                pdf.stream(content, &drawn);
            }
        }
        pdf.finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Segment {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

/// The shape of a box by two corners, rounded by a radius above and another below.
pub(super) fn rounded(
    (left, bottom): Point,
    (right, top): Point,
    above: f64,
    below: f64,
) -> Vec<Segment> {
    let (up, down) = (above * ROUND, below * ROUND);
    vec![
        Segment::Move((left + below, bottom)),
        Segment::Line((right - below, bottom)),
        Segment::Curve((right - down, bottom), (right, bottom + down), (right, bottom + below)),
        Segment::Line((right, top - above)),
        Segment::Curve((right, top - up), (right - up, top), (right - above, top)),
        Segment::Line((left + above, top)),
        Segment::Curve((left + up, top), (left, top - up), (left, top - above)),
        Segment::Line((left, bottom + below)),
        Segment::Curve((left, bottom + down), (left + down, bottom), (left + below, bottom)),
        Segment::Close,
    ]
}

pub(super) fn deflated(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .and_then(|()| encoder.finish())
        .expect("writing to memory does not fail")
}
