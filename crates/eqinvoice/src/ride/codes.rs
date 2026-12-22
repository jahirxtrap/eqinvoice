use qrcode::{Color, EcLevel, QrCode};

use super::canvas::Canvas;
use crate::errors::{Result, invalid};

const BAR: f64 = 0.62;
const QUIET: f64 = 18.0;
const START_C: u32 = 105;
const TO_B: u32 = 100;
const DIGITS_IN_B: u32 = 16;
const CHECKSUM: u32 = 103;
const STOP: &str = "2331112";
const QR_BORDER: usize = 4;

#[rustfmt::skip]
const PATTERNS: [&str; 106] = [
    "212222", "222122", "222221", "121223", "121322", "131222", "122213", "122312", "132212",
    "221213", "221312", "231212", "112232", "122132", "122231", "113222", "123122", "123221",
    "223211", "221132", "221231", "213212", "223112", "312131", "311222", "321122", "321221",
    "312212", "322112", "322211", "212123", "212321", "232121", "111323", "131123", "131321",
    "112313", "132113", "132311", "211313", "231113", "231311", "112133", "112331", "132131",
    "113123", "113321", "133121", "313121", "211331", "231131", "213113", "213311", "213131",
    "311123", "311321", "331121", "312113", "312311", "332111", "314111", "221411", "431111",
    "111224", "111422", "121124", "121421", "141122", "141221", "112214", "112412", "122114",
    "122411", "142112", "142211", "241211", "221114", "413111", "241112", "134111", "111242",
    "121142", "121241", "114212", "124112", "124211", "411212", "421112", "421211", "212141",
    "214121", "412121", "111143", "111341", "131141", "114113", "114311", "411113", "411311",
    "113141", "114131", "311141", "411131", "211412", "211214", "211232",
];

/// A run of digits in Code 128, two digits a symbol and the odd one last.
#[derive(Clone, Debug)]
pub(super) struct Bars {
    widths: Vec<f64>,
    height: f64,
}

impl Bars {
    pub fn new(digits: &str, height: f64) -> Result<Self> {
        let values: Option<Vec<u32>> = digits.chars().map(|digit| digit.to_digit(10)).collect();
        let values = values
            .ok_or_else(|| invalid(format!("'{digits}' is no access key to print as bars")))?;
        let mut symbols = vec![START_C];
        for pair in values.chunks(2) {
            match pair {
                [tens, units] => symbols.push(tens * 10 + units),
                [last] => symbols.extend([TO_B, last + DIGITS_IN_B]),
                _ => {}
            }
        }
        let weighed = symbols.iter().zip(0..).map(|(symbol, at): (_, u32)| symbol * at.max(1));
        symbols.push(weighed.sum::<u32>() % CHECKSUM);
        let patterns = symbols.iter().map(|symbol| PATTERNS[*symbol as usize]).chain([STOP]);
        let widths = patterns
            .flat_map(str::chars)
            .filter_map(|bar| bar.to_digit(10))
            .map(|bar| f64::from(bar) * BAR)
            .collect();
        Ok(Self { widths, height })
    }

    pub fn width(&self) -> f64 {
        self.widths.iter().sum::<f64>() + 2.0 * QUIET
    }

    pub fn height(&self) -> f64 {
        self.height
    }

    pub fn draw(&self, canvas: &mut Canvas, x: f64, y: f64) {
        canvas.set_bar_ink();
        let mut left = x + QUIET;
        for (at, width) in self.widths.iter().enumerate() {
            if at % 2 == 0 {
                canvas.bar(left, y, *width, self.height);
            }
            left += width;
        }
        canvas.fill_bars();
    }
}

#[derive(Clone, Debug)]
pub(super) struct Qr {
    modules: Vec<Vec<bool>>,
    side: f64,
}

impl Qr {
    pub fn new(value: &str, side: f64) -> Result<Self> {
        let code = QrCode::with_error_correction_level(value, EcLevel::L)
            .map_err(|broken| invalid(format!("'{value}' does not fit a QR code: {broken}")))?;
        let dark: Vec<_> = code.to_colors().into_iter().map(|held| held == Color::Dark).collect();
        Ok(Self { modules: dark.chunks(code.width()).map(<[bool]>::to_vec).collect(), side })
    }

    pub fn side(&self) -> f64 {
        self.side
    }

    pub fn draw(&self, canvas: &mut Canvas, x: f64, y: f64) {
        let module = self.side / (self.modules.len() + 2 * QR_BORDER) as f64;
        canvas.set_bar_ink();
        for (row, held) in self.modules.iter().enumerate() {
            let bottom = y + self.side - (row + QR_BORDER + 1) as f64 * module;
            let mut column = 0;
            for run in held.chunk_by(|a, b| a == b) {
                if run[0] {
                    let left = x + (column + QR_BORDER) as f64 * module;
                    canvas.bar(left, bottom, run.len() as f64 * module, module);
                }
                column += run.len();
            }
        }
        canvas.fill_bars();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "2110201601110540308100110010010000000071234567815";

    #[test]
    fn an_access_key_takes_the_bars_the_sri_prints() {
        let bars = Bars::new(KEY, 34.0).unwrap();
        assert!((bars.width() - 235.02).abs() < 1e-6);
        assert_eq!(bars.widths.len(), 28 * 6 + 7);
        assert!(Bars::new("12a", 34.0).is_err());
    }

    #[test]
    fn a_qr_code_holds_an_access_key_in_its_second_version() {
        assert_eq!(Qr::new(KEY, 80.0).unwrap().modules.len(), 25);
    }
}
