use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use lopdf::{Document, Object, ObjectId};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::drawing::{QrModules, Typeface, deflated};
use crate::errors::{Error, Result, unsignable, unusable};

const WORDS: &str = include_str!("../../labels/stamp.json");
const NOTO_SANS: &[u8] = include_bytes!("../../fonts/NotoSans-Regular.ttf");
const FONT: Name = Name(b"F1");
const PADDING: f64 = 2.0;
const LEADING: f64 = 1.2;
const CODE_SIDE: f64 = 37.0;
const LEAST_MODULE: f64 = 0.8;
const CODE_SHARE: f64 = 0.4;
const CODE_GAP: f64 = 5.0;
const MOST_MODULES: usize = 57;
const NAME_SIZE: f64 = 9.0;
const TEXT_SIZE: f64 = 6.0;
const NAME_SHADE: f32 = 0.0;
const TEXT_SHADE: f32 = 0.25;
const PREVIEW_SHADE: f32 = 0.68;
const PREVIEW_REACH: f64 = 0.92;
/// The scripts whose letters join or change order, which are not drawn one after another.
const COMPOSED: &[(u32, u32)] = &[
    (0x0590, 0x109F),
    (0x135D, 0x135F),
    (0x1700, 0x18AF),
    (0x1900, 0x1CFF),
    (0x200E, 0x200F),
    (0x202A, 0x202E),
    (0x2066, 0x2069),
    (0xA800, 0xAAFF),
    (0xABC0, 0xABFF),
    (0xFB1D, 0xFDFF),
    (0xFE70, 0xFEFF),
    (0x10800, 0x11FFF),
    (0x16100, 0x16FFF),
    (0x1E800, 0x1EEFF),
];

/// The words a stamp is written with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct StampWords {
    /// What goes above the signer's name.
    pub signed_by: String,
    /// What goes before the certificate's issuer inside the QR code, with its colon.
    pub issuer: String,
    /// What goes before the reason, with its colon.
    pub reason: String,
    /// What goes before the place, with its colon.
    pub location: String,
    /// What crosses the preview, which is not signed.
    pub preview: String,
}

static LANGUAGES: LazyLock<BTreeMap<String, StampWords>> =
    LazyLock::new(|| serde_json::from_str(WORDS).expect("the stamp's words are complete"));

/// The languages a stamp's words come in, by their ISO 639-1 codes.
pub fn stamp_languages() -> Vec<&'static str> {
    LANGUAGES.keys().map(String::as_str).collect()
}

/// A stamp's words in a language, whatever region its code adds.
pub fn stamp_words(language: &str) -> Result<StampWords> {
    let spoken = language.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    LANGUAGES.get(&spoken).cloned().ok_or_else(|| {
        let held = stamp_languages().join(", ");
        unusable(format!("no stamp words for '{language}': write them, or use one of {held}"))
    })
}

/// What a stamp says.
#[derive(Debug)]
pub struct Said<'a> {
    pub words: &'a StampWords,
    pub name: &'a str,
    pub issuer: &'a str,
    pub at: &'a str,
    pub reason: Option<&'a str>,
    pub location: Option<&'a str>,
}

/// The room a stamp has, and how many times larger than its place it is drawn.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub width: f64,
    /// As high as it needs when it is None.
    pub height: Option<f64>,
    pub scale: f64,
    /// Whether a QR code goes beside the words, if it fits large enough to be read.
    pub qr: bool,
}

#[derive(Debug)]
struct Row {
    text: String,
    size: f64,
    shade: f32,
}

#[derive(Debug)]
struct Code {
    modules: QrModules,
    side: f64,
}

/// A stamp drawn at its width, as high as its words and its code need.
#[derive(Debug)]
pub struct Stamp {
    pub width: f64,
    pub height: f64,
    code: Option<Code>,
    rows: Vec<Row>,
    typeface: Typeface,
    preview: Option<String>,
}

/// A text as it is drawn: composed, on one line and with no control characters.
fn drawable(text: &str) -> String {
    let spaced: String =
        text.nfc().map(|letter| if letter.is_control() { ' ' } else { letter }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn wrapped(typeface: &Typeface, text: &str, size: f64, width: f64) -> Vec<String> {
    let fits = |line: &str| typeface.width(line) * size <= width;
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let joined = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if fits(&joined) {
            line = joined;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for letter in word.chars() {
            line.push(letter);
            if !fits(&line) && line.chars().count() > 1 {
                line.pop();
                lines.push(std::mem::replace(&mut line, letter.to_string()));
            }
        }
    }
    lines.push(line);
    lines
}

fn chosen(font: Option<&Path>, text: &str) -> Result<Typeface> {
    let composed = |letter: &char| {
        let code = u32::from(*letter);
        COMPOSED.iter().any(|(first, last)| (*first..=*last).contains(&code))
    };
    let invisible = "sign it without a visible stamp";
    if let Some(letter) = text.chars().find(composed) {
        return Err(unsignable(format!(
            "the stamp cannot draw '{letter}', whose script joins or reorders its letters: \
             {invisible}"
        )));
    }
    let typeface = match font {
        Some(path) => Typeface::read(path, text)?,
        None => Typeface::of(NOTO_SANS, "NotoSans", text)?,
    };
    match typeface.lacks() {
        Some(letter) => Err(unsignable(format!(
            "the stamp's font has no '{letter}': give a font file that has it, or {invisible}"
        ))),
        None => Ok(typeface),
    }
}

fn labelled(label: &str, held: Option<&str>) -> Option<String> {
    let held = held.map(drawable).filter(|held| !held.is_empty())?;
    Some(format!("{} {held}", drawable(label)))
}

impl Said<'_> {
    /// What the QR code reads as; a reason and a place too long to be read there are left out.
    fn coded(&self, preview: Option<&str>, fits: impl Fn(&QrModules) -> bool) -> Option<QrModules> {
        let words = self.words;
        let mut lines: Vec<String> = preview.map(str::to_owned).into_iter().collect();
        lines.extend(labelled(&words.signed_by, Some(self.name)));
        lines.push(self.at.to_owned());
        lines.extend(labelled(&words.issuer, Some(self.issuer)));
        let short = lines.join("\n");
        lines.extend(labelled(&words.reason, self.reason));
        lines.extend(labelled(&words.location, self.location));
        let held = |text: &str| {
            let code = QrModules::new(text).ok()?;
            (code.count() <= MOST_MODULES && fits(&code)).then_some(code)
        };
        held(&lines.join("\n")).or_else(|| held(&short))
    }
}

impl Room {
    /// The code this room takes, of one size in the preview and once signed, if it can be read.
    fn code(&self, said: &Said, preview: bool) -> Option<Code> {
        if !self.qr {
            return None;
        }
        let high = self.height.map_or(f64::INFINITY, |height| height - 2.0 * PADDING);
        let most = (self.width * CODE_SHARE).min(high);
        let least = |code: &QrModules| code.count() as f64 * LEAST_MODULE * self.scale;
        let fits = |code: &QrModules| least(code) <= most;
        let warned = said.coded(Some(&drawable(&said.words.preview)), fits)?;
        let side = least(&warned).max(CODE_SIDE * self.scale).min(most);
        let modules = if preview { warned } else { said.coded(None, fits)? };
        Some(Code { modules, side })
    }
}

impl Stamp {
    pub fn new(said: &Said, room: Room, font: Option<&Path>, preview: bool) -> Result<Self> {
        let code = room.code(said, preview);
        let uncoded = code.is_none().then(|| said.at.to_owned());
        let paragraphs = [
            (Some(drawable(&said.words.signed_by)), TEXT_SIZE, TEXT_SHADE),
            (Some(drawable(said.name)), NAME_SIZE, NAME_SHADE),
            (uncoded, TEXT_SIZE, TEXT_SHADE),
            (labelled(&said.words.reason, said.reason), TEXT_SIZE, TEXT_SHADE),
            (labelled(&said.words.location, said.location), TEXT_SIZE, TEXT_SHADE),
        ];
        let preview = preview.then(|| drawable(&said.words.preview));
        let held = paragraphs.iter().filter_map(|(text, ..)| text.as_deref());
        let letters: String = held.chain(preview.as_deref()).collect();
        let typeface = chosen(font, &letters)?;
        let mut stamp =
            Self { width: room.width, height: 0.0, code, rows: Vec::new(), typeface, preview };
        let width = stamp.width - stamp.left() - PADDING;
        for (text, size, shade) in paragraphs {
            let Some(text) = text.filter(|text| !text.is_empty()) else { continue };
            let lines = wrapped(&stamp.typeface, &text, size, width);
            stamp.rows.extend(lines.into_iter().map(|text| Row { text, size, shade }));
        }
        let side = stamp.code.as_ref().map_or(0.0, |code| code.side);
        stamp.height = stamp.filled().max(side) + 2.0 * PADDING;
        Ok(stamp)
    }

    /// Where its words start.
    fn left(&self) -> f64 {
        PADDING + self.code.as_ref().map_or(0.0, |code| code.side + CODE_GAP)
    }

    /// How high its words are together.
    fn filled(&self) -> f64 {
        self.rows.iter().map(|row| row.size * LEADING).sum()
    }

    /// Itself as narrow as its words leave it.
    pub fn snug(self) -> Self {
        let wide = |row: &Row| self.typeface.width(&row.text) * row.size;
        let widest = self.rows.iter().map(wide).fold(0.0, f64::max);
        let width = (self.left() + widest + PADDING).min(self.width);
        Self { width, ..self }
    }

    /// Itself in a taller room, its words in the middle.
    pub fn grown(self, height: f64) -> Self {
        Self { height, ..self }
    }

    fn drawn(&self) -> Vec<u8> {
        let mut content = Content::new();
        content.save_state();
        let left = self.left();
        if let Some(code) = &self.code {
            let foot = (self.height - code.side) / 2.0;
            content.set_fill_gray(NAME_SHADE);
            for [x, y, wide, high] in code.modules.runs(code.side, 0) {
                content.rect((PADDING + x) as f32, (foot + y) as f32, wide as f32, high as f32);
            }
            content.fill_nonzero();
        }
        if let Some(text) = &self.preview {
            let start = left - PADDING;
            let across = self.width - start;
            let (sin, cos) = self.height.atan2(across).sin_cos();
            let long = self.typeface.width(text);
            let size = (across / (long * cos + sin)).min(self.height / (long * sin + cos));
            let size = size * PREVIEW_REACH;
            let start = (
                start + across / 2.0 - long * size / 2.0 * cos + size * 0.35 * sin,
                self.height / 2.0 - long * size / 2.0 * sin - size * 0.35 * cos,
            );
            let turned = [cos, sin, -sin, cos, start.0, start.1].map(|part| part as f32);
            self.write(&mut content, text, size, PREVIEW_SHADE, turned);
        }
        let mut top = (self.height + self.filled()) / 2.0;
        for row in &self.rows {
            top -= row.size * LEADING;
            let baseline = top + self.typeface.leading_rest(row.size, LEADING);
            let placed = [1.0, 0.0, 0.0, 1.0, left as f32, baseline as f32];
            self.write(&mut content, &row.text, row.size, row.shade, placed);
        }
        content.restore_state();
        content.finish().to_vec()
    }

    fn write(&self, content: &mut Content, text: &str, size: f64, shade: f32, at: [f32; 6]) {
        content.begin_text().set_fill_gray(shade).set_font(FONT, size as f32);
        content.set_text_matrix(at).show(Str(&self.typeface.encoded(text)));
        content.end_text();
    }

    /// The stamp as a form a page places, with its font: its objects and the form's number.
    pub fn form(
        &self,
        upright: [f32; 6],
        after: u32,
    ) -> Result<(BTreeMap<ObjectId, Object>, ObjectId)> {
        const FIRST: Ref = Ref::new(1);
        let mut last = 2;
        let mut free = || {
            last += 1;
            Ref::new(last)
        };
        let mut pdf = Pdf::new();
        pdf.catalog(FIRST);
        let font = self.typeface.embed(&mut pdf, &mut free);
        let content = deflated(&self.drawn());
        let mut form = pdf.form_xobject(Ref::new(2), &content);
        form.filter(Filter::FlateDecode);
        form.bbox(Rect::new(0.0, 0.0, self.width as f32, self.height as f32)).matrix(upright);
        form.resources().fonts().pair(FONT, font);
        form.finish();
        let unread = |broken: lopdf::Error| -> Error { unsignable(broken.to_string()) };
        let drawn = Document::load_mem(&pdf.finish()).map_err(unread)?;
        let moved = |id: ObjectId| (id.0 - 1 + after, 0);
        let catalog = (1, 0);
        let objects = drawn
            .objects
            .into_iter()
            .filter(|(id, _)| *id != catalog)
            .map(|(id, object)| (moved(id), renumbered(object, &moved)))
            .collect();
        Ok((objects, moved((2, 0))))
    }
}

fn renumbered(object: Object, moved: &impl Fn(ObjectId) -> ObjectId) -> Object {
    let within = |mut held: lopdf::Dictionary| {
        for (_, value) in held.iter_mut() {
            *value = renumbered(std::mem::replace(value, Object::Null), moved);
        }
        held
    };
    match object {
        Object::Reference(id) => Object::Reference(moved(id)),
        Object::Array(held) => {
            Object::Array(held.into_iter().map(|value| renumbered(value, moved)).collect())
        }
        Object::Dictionary(held) => Object::Dictionary(within(held)),
        Object::Stream(mut held) => {
            held.dict = within(held.dict);
            Object::Stream(held)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said<'a>(words: &'a StampWords, name: &'a str) -> Said<'a> {
        let at = "2026-12-23 19:45:10 -05:00";
        Said { words, name, issuer: "Example CA", at, reason: None, location: None }
    }

    fn wide(width: f64) -> Room {
        Room { width, height: None, scale: 1.0, qr: true }
    }

    fn words_alone(width: f64) -> Room {
        Room { qr: false, ..wide(width) }
    }

    #[test]
    fn every_language_draws_with_the_embedded_font() {
        for language in stamp_languages() {
            let words = stamp_words(language).unwrap();
            let held =
                Said {
                    reason: Some("a"), location: Some("b"), ..said(&words, "Мария Ngô Ελένη")
                };
            assert!(Stamp::new(&held, wide(198.0), None, true).unwrap().code.is_some());
        }
        assert_eq!(stamp_words("es-EC").unwrap(), stamp_words("ES").unwrap());
        assert!(matches!(stamp_words("xx"), Err(Error::AssetInvalid(_))));
    }

    #[test]
    fn a_long_name_takes_more_lines_and_never_leaves_the_stamp() {
        let words = stamp_words("en").unwrap();
        let name = format!("{} {}", "x".repeat(60), "María de los Ángeles ".repeat(4));
        for room in [wide(150.0), words_alone(150.0)] {
            let short = Stamp::new(&said(&words, "Ana"), room, None, false).unwrap();
            let long = Stamp::new(&said(&words, &name), room, None, false).unwrap();
            assert_eq!(long.code.is_some(), room.qr);
            assert!(long.height > short.height);
            for row in &long.rows {
                let end = long.left() + long.typeface.width(&row.text) * row.size;
                assert!(end <= 150.0 - PADDING + 1e-9);
            }
            let named = long.rows.iter().filter(|row| row.size == NAME_SIZE);
            let joined: String = named.map(|row| &*row.text).collect();
            assert_eq!(joined.replace(' ', ""), name.replace(' ', ""));
        }
    }

    #[test]
    fn a_code_too_small_to_be_read_leaves_its_room_to_the_words() {
        let words = stamp_words("en").unwrap();
        let coded = |room| Stamp::new(&said(&words, "Ana"), room, None, false).unwrap().code;
        assert!(coded(wide(198.0)).is_some() && coded(wide(70.0)).is_none());
        assert!(coded(Room { height: Some(60.0), ..wide(198.0) }).is_some());
        assert!(coded(Room { height: Some(28.0), ..wide(198.0) }).is_none());
        let reason = "because ".repeat(200);
        let long = Said { reason: Some(&reason), ..said(&words, "Ana") };
        let modules = |said: &Said| said.coded(None, |_| true).unwrap().count();
        assert_eq!(modules(&long), modules(&said(&words, "Ana")));
    }

    #[test]
    fn a_stamp_measures_the_same_in_its_preview_and_once_signed() {
        for language in stamp_languages() {
            let words = stamp_words(language).unwrap();
            for letters in (1..70).step_by(11) {
                let name = "N".repeat(letters);
                for room in [wide(156.0), words_alone(156.0)] {
                    let [shown, signed] = [true, false].map(|preview| {
                        let stamp = Stamp::new(&said(&words, &name), room, None, preview);
                        let stamp = stamp.unwrap().snug();
                        let code = stamp.code.map(|code| (code.side, code.modules.count()));
                        assert!(
                            code.is_none_or(|(side, count)| side >= count as f64 * LEAST_MODULE)
                        );
                        (stamp.width, stamp.height, code.map(|(side, _)| side))
                    });
                    assert_eq!(shown, signed);
                }
            }
        }
    }

    #[test]
    fn the_instant_is_written_only_where_no_code_says_it() {
        let words = stamp_words("en").unwrap();
        let held = said(&words, "Ana");
        for room in [wide(156.0), words_alone(156.0)] {
            let stamp = Stamp::new(&held, room, None, false).unwrap().snug();
            assert!(stamp.width < 156.0);
            let written = stamp.rows.iter().any(|row| row.text == held.at);
            assert_eq!(written, stamp.code.is_none());
        }
    }

    #[test]
    fn a_letter_it_cannot_draw_is_said_and_not_left_as_a_box() {
        let words = stamp_words("en").unwrap();
        for (name, letter) in [("王小明", "王"), ("محمد", "م"), ("דוד", "ד")] {
            let refused = Stamp::new(&said(&words, name), wide(198.0), None, false).unwrap_err();
            assert!(refused.to_string().contains(letter), "{refused}");
        }
    }
}
