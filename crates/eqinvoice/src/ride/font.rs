use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

const FIRST: usize = 32;
const EM: f64 = 0.001;
const UNKNOWN: u8 = b'?';
const CONTROL_BLOCK: std::ops::RangeInclusive<u8> = 0x80..=0x9F;

/// The PDF names of the two standard typefaces the RIDE is written in.
pub(super) const REGULAR: &str = "Helvetica";
pub(super) const BOLD: &str = "Helvetica-Bold";

/// The characters Windows-1252 puts where Latin-1 has controls.
const WINDOWS: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘',
    '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

#[rustfmt::skip]
const REGULAR_WIDTHS: [u16; 224] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584, 350,
    556, 350, 222, 556, 333, 1000, 556, 556, 333, 1000, 667, 333, 1000, 350, 611, 350,
    350, 222, 222, 333, 333, 350, 556, 1000, 333, 1000, 500, 333, 944, 350, 500, 667,
    278, 333, 556, 556, 556, 556, 260, 556, 333, 737, 370, 556, 584, 333, 737, 333,
    400, 584, 333, 333, 333, 556, 537, 278, 333, 333, 365, 556, 834, 834, 834, 611,
    667, 667, 667, 667, 667, 667, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278,
    722, 722, 778, 778, 778, 778, 778, 584, 778, 722, 722, 722, 722, 667, 667, 611,
    556, 556, 556, 556, 556, 556, 889, 500, 556, 556, 556, 556, 278, 278, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 584, 611, 556, 556, 556, 556, 500, 556, 500,
];

#[rustfmt::skip]
const BOLD_WIDTHS: [u16; 224] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611,
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556,
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611,
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584, 350,
    556, 350, 278, 556, 500, 1000, 556, 556, 333, 1000, 667, 333, 1000, 350, 611, 350,
    350, 278, 278, 500, 500, 350, 556, 1000, 333, 1000, 556, 333, 944, 350, 500, 667,
    278, 333, 556, 556, 556, 556, 280, 556, 333, 737, 370, 556, 584, 333, 737, 333,
    400, 584, 333, 333, 333, 611, 556, 278, 333, 333, 365, 556, 834, 834, 834, 611,
    722, 722, 722, 722, 722, 722, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278,
    722, 722, 778, 778, 778, 778, 778, 584, 778, 722, 722, 722, 722, 667, 667, 611,
    556, 556, 556, 556, 556, 556, 889, 556, 556, 556, 556, 556, 278, 278, 278, 278,
    611, 611, 611, 611, 611, 611, 611, 584, 611, 611, 611, 611, 611, 556, 611, 556,
];

fn windows(held: char) -> Option<u8> {
    match u8::try_from(u32::from(held)) {
        Ok(byte) if byte >= b' ' && !CONTROL_BLOCK.contains(&byte) && byte != 0x7F => Some(byte),
        Ok(_) => None,
        Err(_) => {
            let at = WINDOWS.iter().position(|known| *known == held)?;
            u8::try_from(at).ok().map(|at| CONTROL_BLOCK.start() + at)
        }
    }
}

/// The text as its typeface encodes it, a letter it lacks written without its marks.
pub(super) fn encoded(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for held in text.nfc() {
        match windows(held) {
            Some(byte) => out.push(byte),
            None => {
                let bare = held.nfd().filter(|part| !is_combining_mark(*part));
                out.extend(bare.map(|part| windows(part).unwrap_or(UNKNOWN)));
            }
        }
    }
    out
}

/// How wide the text is drawn, in points.
pub(super) fn width(text: &str, bold: bool, size: f64) -> f64 {
    let widths = if bold { &BOLD_WIDTHS } else { &REGULAR_WIDTHS };
    let ems: u32 =
        encoded(text).iter().map(|byte| u32::from(widths[usize::from(*byte) - FIRST])).sum();
    f64::from(ems) * EM * size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_measures_what_its_typeface_draws() {
        assert!((width("ñ € • – “x” ’", false, 10.0) - 47.96).abs() < 1e-9);
        assert!((width("Total:", true, 8.0) - 21.776).abs() < 1e-9);
    }

    #[test]
    fn a_letter_the_typeface_lacks_loses_its_marks_and_a_decomposed_one_joins() {
        assert_eq!(encoded("Dvořák"), encoded("Dvorák"));
        assert_eq!(encoded("n\u{303}"), [0xF1]);
        assert_eq!(encoded("€•"), [0x80, 0x95]);
        assert_eq!(encoded("漢"), b"?");
    }
}
