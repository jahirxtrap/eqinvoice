use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Filter, Finish, Name, Pdf, Rect, Ref, Str};
use qrcode::types::QrError;
use qrcode::{Color, EcLevel, QrCode};
use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId};

use crate::errors::{Result, unusable};

const PDF_EM: f64 = 1000.0;
const IDENTITY: SystemInfo =
    SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"Identity"), supplement: 0 };

pub(crate) fn contents(path: &Path) -> Result<Vec<u8>> {
    fs::read(path)
        .map_err(|missing| unusable(format!("{} could not be read: {missing}", path.display())))
}

pub(crate) fn deflated(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .and_then(|()| encoder.finish())
        .expect("writing to memory does not fail")
}

/// A QR code, its dark modules true, row by row from the top.
#[derive(Clone, Debug)]
pub(crate) struct QrModules(Vec<Vec<bool>>);

impl QrModules {
    pub fn new(value: &str) -> std::result::Result<Self, QrError> {
        let code = QrCode::with_error_correction_level(value, EcLevel::L)?;
        let dark: Vec<_> = code.to_colors().into_iter().map(|held| held == Color::Dark).collect();
        Ok(Self(dark.chunks(code.width()).map(<[bool]>::to_vec).collect()))
    }

    /// How many modules each side has.
    pub fn count(&self) -> usize {
        self.0.len()
    }

    /// Its dark runs in a square with a border, by lower left corner, width and height.
    pub fn runs(&self, side: f64, border: usize) -> Vec<[f64; 4]> {
        let module = side / (self.count() + 2 * border) as f64;
        let mut runs = Vec::new();
        for (row, held) in self.0.iter().enumerate() {
            let bottom = side - (row + border + 1) as f64 * module;
            let mut column = 0;
            for run in held.chunk_by(|a, b| a == b) {
                if run[0] {
                    let left = (column + border) as f64 * module;
                    runs.push([left, bottom, run.len() as f64 * module, module]);
                }
                column += run.len();
            }
        }
        runs
    }
}

/// A typeface with only the glyphs of the text it draws.
#[derive(Debug)]
pub(crate) struct Typeface {
    name: String,
    subset: Vec<u8>,
    outlines_in_cff: bool,
    glyphs: Vec<Glyph>,
    bounds: [f32; 4],
    ascent: f32,
    descent: f32,
}

#[derive(Debug)]
struct Glyph {
    id: u16,
    letter: char,
    width: f64,
    low: f64,
    high: f64,
}

impl Typeface {
    pub fn read(path: &Path, text: &str) -> Result<Self> {
        let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
        Self::of(&contents(path)?, &stem.unwrap_or_default().replace(' ', ""), text)
            .map_err(|broken| unusable(format!("{} is no typeface: {broken}", path.display())))
    }

    pub fn of(bytes: &[u8], name: &str, text: &str) -> Result<Self> {
        let face = Face::parse(bytes, 0).map_err(|bad| unusable(bad.to_string()))?;
        let em = 1.0 / f64::from(face.units_per_em());
        let mut remapper = GlyphRemapper::new();
        let mut glyphs: Vec<Glyph> = Vec::new();
        for letter in text.chars() {
            if glyphs.iter().any(|glyph| glyph.letter == letter) {
                continue;
            }
            let held = face.glyph_index(letter).unwrap_or(GlyphId(0));
            let bounds = face.glyph_bounding_box(held);
            glyphs.push(Glyph {
                id: remapper.remap(held.0),
                letter,
                width: f64::from(face.glyph_hor_advance(held).unwrap_or_default()) * em,
                low: bounds.map_or(0.0, |held| f64::from(held.y_min) * em),
                high: bounds.map_or(0.0, |held| f64::from(held.y_max) * em),
            });
        }
        let subset =
            subsetter::subset(bytes, 0, &remapper).map_err(|bad| unusable(bad.to_string()))?;
        let scaled = |value: i16| (f64::from(value) * em * PDF_EM) as f32;
        let held = face.global_bounding_box();
        Ok(Self {
            name: name.to_owned(),
            subset,
            outlines_in_cff: face.tables().cff.is_some(),
            glyphs,
            bounds: [held.x_min, held.y_min, held.x_max, held.y_max].map(scaled),
            ascent: scaled(face.ascender()),
            descent: scaled(face.descender()),
        })
    }

    /// The first letter of the text its typeface has no glyph for.
    pub fn lacks(&self) -> Option<char> {
        self.glyphs.iter().find(|glyph| glyph.id == 0).map(|glyph| glyph.letter)
    }

    fn glyph(&self, letter: char) -> Option<&Glyph> {
        self.glyphs.iter().find(|glyph| glyph.letter == letter)
    }

    pub fn encoded(&self, text: &str) -> Vec<u8> {
        let ids = text.chars().filter_map(|letter| self.glyph(letter));
        ids.flat_map(|glyph| glyph.id.to_be_bytes()).collect()
    }

    /// How wide the text is drawn at a size of one point.
    pub fn width(&self, text: &str) -> f64 {
        text.chars().filter_map(|letter| self.glyph(letter)).map(|glyph| glyph.width).sum()
    }

    /// Where a text of that size sits from the bottom of a box to be centred by its glyphs.
    pub fn baseline(&self, box_height: f64, size: f64) -> f64 {
        let drawn: Vec<_> =
            self.glyphs.iter().filter(|glyph| glyph.low != 0.0 || glyph.high != 0.0).collect();
        let low = drawn.iter().map(|glyph| glyph.low).fold(f64::INFINITY, f64::min);
        let high = drawn.iter().map(|glyph| glyph.high).fold(f64::NEG_INFINITY, f64::max);
        if drawn.is_empty() {
            return box_height / 2.0;
        }
        box_height / 2.0 - (low + high) / 2.0 * size
    }

    /// Where a line of that size sits from the bottom of its leading.
    pub fn leading_rest(&self, size: f64, leading: f64) -> f64 {
        let (ascent, descent) = (f64::from(self.ascent) / PDF_EM, f64::from(self.descent) / PDF_EM);
        (leading - (ascent - descent)) / 2.0 * size - descent * size
    }

    /// A bit for each glyph of the subset, the highest first.
    fn held(&self) -> Vec<u8> {
        let glyphs = Face::parse(&self.subset, 0).map_or(0, |face| face.number_of_glyphs());
        let (whole, rest) = (usize::from(glyphs / 8), glyphs % 8);
        let mut bits = vec![0xFF; whole];
        if rest > 0 {
            bits.push(0xFF << (8 - rest));
        }
        bits
    }

    pub fn embed(&self, pdf: &mut Pdf, free: &mut impl FnMut() -> Ref) -> Ref {
        let [font, descendant, descriptor, file, unicode, present] =
            std::array::from_fn(|_| free());
        let name = format!("EQNAME+{}", self.name);
        let base = Name(name.as_bytes());
        pdf.type0_font(font)
            .base_font(base)
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(descendant)
            .to_unicode(unicode);
        let mut cid = pdf.cid_font(descendant);
        cid.subtype(if self.outlines_in_cff { CidFontType::Type0 } else { CidFontType::Type2 });
        cid.base_font(base).system_info(IDENTITY).font_descriptor(descriptor).default_width(0.0);
        if !self.outlines_in_cff {
            cid.cid_to_gid_map_predefined(Name(b"Identity"));
        }
        let mut widths = cid.widths();
        for glyph in &self.glyphs {
            widths.consecutive(glyph.id, [(glyph.width * PDF_EM) as f32]);
        }
        widths.finish();
        cid.finish();
        let mut described = pdf.font_descriptor(descriptor);
        described
            .name(base)
            .flags(FontFlags::SYMBOLIC)
            .bbox(Rect::new(self.bounds[0], self.bounds[1], self.bounds[2], self.bounds[3]))
            .italic_angle(0.0)
            .ascent(self.ascent)
            .descent(self.descent)
            .cap_height(self.ascent)
            .stem_v(80.0)
            .cid_set(present);
        if self.outlines_in_cff {
            described.font_file3(file);
        } else {
            described.font_file2(file);
        }
        described.finish();
        let packed = deflated(&self.subset);
        let mut stream = pdf.stream(file, &packed);
        stream.filter(Filter::FlateDecode);
        if self.outlines_in_cff {
            stream.pair(Name(b"Subtype"), Name(b"OpenType"));
        }
        stream.finish();
        let mut letters = UnicodeCmap::new(Name(b"Custom"), IDENTITY);
        for glyph in &self.glyphs {
            letters.pair(glyph.id, glyph.letter);
        }
        pdf.cmap(unicode, &letters.finish());
        pdf.stream(present, &self.held());
        font
    }
}
