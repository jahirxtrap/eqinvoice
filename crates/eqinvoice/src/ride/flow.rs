use super::canvas::{Canvas, Ink, rounded};
use super::codes::{Bars, Qr};
use super::font;
use super::logo::Drawn;

const LEADING: f64 = 1.3;
const BLANK_HEIGHT: f64 = 12.0;
/// How much of itself a space may give up for one more word to fit its line.
const SPACE_SHRINKAGE: f64 = 0.05;
const FUZZ: f64 = 1e-6;
const FRAME_PADDING: f64 = 6.0;
pub(super) const BORDER: f64 = 0.6;
const CORNER: f64 = 6.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    text: String,
    bold: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Paragraph {
    runs: Vec<Run>,
    size: f64,
    align: Align,
    ink: Ink,
}

struct Word {
    parts: Vec<Run>,
    width: f64,
}

#[derive(Default)]
struct TextLine {
    runs: Vec<Run>,
    width: f64,
    spaces: usize,
}

impl TextLine {
    /// Whether a word goes on this line, shrinking its spaces if that is enough.
    fn takes(&self, word: &Word, space: f64, width: f64) -> bool {
        if self.runs.is_empty() {
            return word.width <= width;
        }
        let shrunk = (self.spaces + 1) as f64 * space * SPACE_SHRINKAGE;
        self.width + space + word.width <= width + shrunk
    }

    fn add(&mut self, word: Word, space: f64) {
        if let Some(last) = self.runs.last_mut() {
            last.text.push(' ');
            self.width += space;
            self.spaces += 1;
        }
        self.width += word.width;
        for part in word.parts {
            match self.runs.last_mut() {
                Some(last) if last.bold == part.bold => last.text.push_str(&part.text),
                _ => self.runs.push(part),
            }
        }
    }
}

fn breaks(held: char) -> bool {
    held.is_whitespace() && held != '\u{A0}'
}

impl Paragraph {
    pub fn new(text: &str, size: f64) -> Self {
        let runs = vec![Run { text: text.to_owned(), bold: false }];
        Self { runs, size, align: Align::Left, ink: Ink::Black }
    }

    /// A label in bold and its value after it.
    pub fn field(label: &str, value: &str, size: f64) -> Self {
        let mut field = Self::new(&format!(" {value}"), size);
        field.runs.insert(0, Run { text: format!("{label}:"), bold: true });
        field
    }

    pub fn bold(mut self) -> Self {
        self.runs.iter_mut().for_each(|run| run.bold = true);
        self
    }

    pub fn faint(mut self) -> Self {
        self.ink = Ink::Faint;
        self
    }

    pub fn aligned(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    fn leading(&self) -> f64 {
        self.size * LEADING
    }

    fn words(&self) -> Vec<Word> {
        let mut words: Vec<Vec<Run>> = Vec::new();
        let mut open = false;
        for run in &self.runs {
            for (at, piece) in run.text.split(breaks).enumerate() {
                open &= at == 0;
                if piece.is_empty() {
                    continue;
                }
                let part = Run { text: piece.to_owned(), bold: run.bold };
                match words.last_mut() {
                    Some(last) if open => last.push(part),
                    _ => words.push(vec![part]),
                }
                open = true;
            }
            open &= !run.text.ends_with(breaks);
        }
        words.into_iter().map(|parts| self.word(parts)).collect()
    }

    fn word(&self, parts: Vec<Run>) -> Word {
        let width = parts.iter().map(|part| font::width(&part.text, part.bold, self.size)).sum();
        Word { parts, width }
    }

    /// A word wider than a line cut to fill the rest of this one and then whole lines.
    fn cut(&self, word: &Word, mut room: f64, line: f64) -> Vec<Word> {
        let mut pieces: Vec<Vec<Run>> = vec![Vec::new()];
        let mut used = 0.0;
        for part in &word.parts {
            for held in part.text.chars() {
                let wide = font::width(held.encode_utf8(&mut [0; 4]), part.bold, self.size);
                let begun = pieces.last().is_some_and(|piece| !piece.is_empty());
                if used + wide > room && (begun || room < line) {
                    pieces.push(Vec::new());
                    used = 0.0;
                    room = line;
                }
                used += wide;
                if let Some(piece) = pieces.last_mut() {
                    match piece.last_mut() {
                        Some(last) if last.bold == part.bold => last.text.push(held),
                        _ => piece.push(Run { text: held.into(), bold: part.bold }),
                    }
                }
            }
        }
        pieces.into_iter().map(|parts| self.word(parts)).collect()
    }

    fn lines(&self, width: f64) -> Vec<TextLine> {
        let space = font::width(" ", false, self.size);
        let mut lines = Vec::new();
        let mut line = TextLine::default();
        for word in self.words() {
            if line.takes(&word, space, width) {
                line.add(word, space);
                continue;
            }
            let gap = if line.runs.is_empty() { 0.0 } else { space };
            if word.width <= width {
                lines.push(std::mem::take(&mut line));
                line.add(word, space);
                continue;
            }
            for (at, piece) in
                self.cut(&word, width - line.width - gap, width).into_iter().enumerate()
            {
                if at > 0 {
                    lines.push(std::mem::take(&mut line));
                }
                if !piece.parts.is_empty() {
                    line.add(piece, space);
                }
            }
        }
        if !line.runs.is_empty() {
            lines.push(line);
        }
        lines
    }

    fn height(&self, width: f64) -> f64 {
        self.lines(width).len() as f64 * self.leading()
    }

    fn draw(&self, canvas: &mut Canvas, x: f64, top: f64, width: f64) {
        for (at, line) in self.lines(width).iter().enumerate() {
            let spare = width - line.width;
            let room = spare.max(0.0);
            let shift = match self.align {
                Align::Left => 0.0,
                Align::Center => room / 2.0,
                Align::Right => room,
            };
            let spacing = spare.min(0.0) / line.spaces.max(1) as f64;
            let from = (x + shift, top - self.size - at as f64 * self.leading());
            let runs = line.runs.iter().map(|run| (run.text.as_str(), run.bold));
            canvas.write(runs, from, self.size, spacing, self.ink);
        }
    }
}

/// What a cell holds: blocks one under the other, or nothing.
#[derive(Clone, Debug, Default)]
pub(super) struct Cell {
    blocks: Vec<Block>,
    centred: bool,
}

impl Cell {
    pub fn centred(block: impl Into<Block>) -> Self {
        Self { blocks: vec![block.into()], centred: true }
    }

    pub fn stack(blocks: Vec<Block>) -> Self {
        Self { blocks, centred: false }
    }

    fn height(&self, width: f64) -> f64 {
        if self.blocks.is_empty() {
            return BLANK_HEIGHT;
        }
        self.blocks.iter().map(|block| block.size(width).1).sum()
    }
}

impl<T: Into<Block>> From<T> for Cell {
    fn from(block: T) -> Self {
        Self { blocks: vec![block.into()], centred: false }
    }
}

#[derive(Clone, Debug)]
struct Row {
    cells: Vec<Cell>,
    height: Option<f64>,
    rule: Option<Ink>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Outline {
    above: bool,
    below: bool,
}

#[derive(Clone, Copy, Debug)]
struct Padding {
    aside: f64,
    above: f64,
}

#[derive(Clone, Debug)]
pub(super) struct Table {
    rows: Vec<Row>,
    widths: Vec<f64>,
    padding: Padding,
    outline: Option<Outline>,
    opening: Option<Ink>,
    titled: bool,
}

impl Table {
    /// Rows with nothing around them.
    pub fn bare(rows: Vec<Vec<Cell>>, widths: Vec<f64>) -> Self {
        let rows = rows.into_iter().map(|cells| Row { cells, height: None, rule: None }).collect();
        let padding = Padding { aside: 0.0, above: 0.0 };
        Self { rows, widths, padding, outline: None, opening: None, titled: false }
    }

    /// Rows inside a box of rounded corners.
    pub fn boxed(rows: Vec<Vec<Cell>>, widths: Vec<f64>) -> Self {
        let padding = Padding { aside: 6.0, above: 3.0 };
        let outline = Some(Outline { above: true, below: true });
        Self { padding, outline, ..Self::bare(rows, widths) }
    }

    /// A blank band under a rule.
    pub fn ruled(width: f64, height: f64) -> Self {
        let mut band = Self::bare(vec![vec![Cell::default()]], vec![width]);
        band.rows[0].height = Some(height);
        band.opening = Some(Ink::Rule);
        band
    }

    pub fn padded(mut self, above: f64) -> Self {
        self.padding.above = above;
        self
    }

    /// A rule under each of the first rows.
    pub fn divided(mut self, rows: usize) -> Self {
        self.rows.iter_mut().take(rows).for_each(|row| row.rule = Some(Ink::Rule));
        self
    }

    /// A line of ink under one row.
    pub fn underlined(mut self, at: usize) -> Self {
        if let Some(row) = self.rows.get_mut(at) {
            row.rule = Some(Ink::Black);
        }
        self
    }

    /// The first cell across the whole first row.
    pub fn titled(mut self) -> Self {
        self.titled = true;
        self
    }

    /// The table with a blank row that makes it at least that tall.
    pub fn at_least(mut self, height: f64) -> Self {
        let short = height - self.height();
        if short > 0.0 {
            let cells = vec![Cell::default(); self.widths.len()];
            self.rows.push(Row { cells, height: Some(short), rule: None });
        }
        self
    }

    fn width(&self) -> f64 {
        self.widths.iter().sum()
    }

    fn cell_width(&self, row: usize, column: usize) -> f64 {
        if self.titled && row == 0 && column == 0 { self.width() } else { self.widths[column] }
    }

    fn row_height(&self, at: usize) -> f64 {
        let row = &self.rows[at];
        row.height.unwrap_or_else(|| {
            let tallest = row.cells.iter().enumerate().map(|(column, cell)| {
                cell.height(self.cell_width(at, column) - 2.0 * self.padding.aside)
            });
            tallest.fold(0.0, f64::max) + 2.0 * self.padding.above
        })
    }

    pub fn height(&self) -> f64 {
        (0..self.rows.len()).map(|at| self.row_height(at)).sum()
    }

    fn draw(&self, canvas: &mut Canvas, x: f64, top: f64) {
        let Some(outline) = self.outline else {
            return self.draw_rows(canvas, x, top);
        };
        let corner = |row: usize| {
            let narrowest = self.widths.iter().copied().fold(CORNER, f64::min);
            self.row_height(row).min(narrowest)
        };
        let above = outline.above.then(|| corner(0));
        let below = outline.below.then(|| corner(self.rows.len() - 1));
        let (from, to) = ((x, top - self.height()), (x + self.width(), top));
        let shape = rounded(from, to, above.unwrap_or(0.0), below.unwrap_or(0.0));
        canvas.inside(&shape, |canvas| {
            self.draw_rows(canvas, x, top);
            canvas.outline(from, to, above, below, BORDER);
        });
    }

    fn draw_rows(&self, canvas: &mut Canvas, x: f64, top: f64) {
        let (width, mut y) = (self.width(), top);
        for (at, row) in self.rows.iter().enumerate() {
            let mut left = x;
            for (column, cell) in row.cells.iter().enumerate() {
                self.draw_cell(canvas, cell, left, y, self.cell_width(at, column));
                left += self.widths[column];
            }
            y -= self.row_height(at);
            if let Some(ink) = row.rule {
                canvas.line((x, y), (x + width, y), BORDER, ink);
            }
        }
        if let Some(ink) = self.opening {
            canvas.line((x, top), (x + width, top), BORDER, ink);
        }
    }

    fn draw_cell(&self, canvas: &mut Canvas, cell: &Cell, x: f64, top: f64, width: f64) {
        let room = width - 2.0 * self.padding.aside;
        let mut y = top - self.padding.above;
        for block in &cell.blocks {
            let (wide, tall) = block.size(room);
            let shift = if cell.centred { (room - wide) / 2.0 } else { 0.0 };
            block.draw(canvas, x + self.padding.aside + shift, y, room);
            y -= tall;
        }
    }

    /// The rows that fit in that height and the rest; None if not even the first does.
    fn split(&self, height: f64) -> Option<(Self, Self)> {
        let mut used = 0.0;
        let fitting = (0..self.rows.len())
            .take_while(|at| {
                used += self.row_height(*at);
                used <= height
            })
            .count();
        if fitting == 0 || fitting == self.rows.len() {
            return None;
        }
        let mut rest = self.clone();
        let rows = rest.rows.split_off(fitting);
        let mut fits = rest.clone();
        rest.rows = rows;
        rest.titled = false;
        rest.opening = fits.rows.last().and_then(|row| row.rule);
        if let Some(outline) = self.outline {
            fits.outline = Some(Outline { below: false, ..outline });
            rest.outline = Some(Outline { above: false, ..outline });
        }
        Some((fits, rest))
    }
}

#[derive(Clone, Debug)]
pub(super) enum Block {
    Paragraph(Paragraph),
    Table(Table),
    Space(f64),
    Logo(Drawn),
    Bars(Bars),
    Qr(Qr),
}

impl From<Paragraph> for Block {
    fn from(held: Paragraph) -> Self {
        Self::Paragraph(held)
    }
}

impl From<Table> for Block {
    fn from(held: Table) -> Self {
        Self::Table(held)
    }
}

impl From<Bars> for Block {
    fn from(held: Bars) -> Self {
        Self::Bars(held)
    }
}

impl Block {
    fn size(&self, width: f64) -> (f64, f64) {
        match self {
            Self::Paragraph(held) => (width, held.height(width)),
            Self::Table(held) => (held.width(), held.height()),
            Self::Space(height) => (0.0, *height),
            Self::Logo(held) => (held.width(), held.height()),
            Self::Bars(held) => (held.width(), held.height()),
            Self::Qr(held) => (held.side(), held.side()),
        }
    }

    pub fn height(&self, width: f64) -> f64 {
        self.size(width).1
    }

    fn draw(&self, canvas: &mut Canvas, x: f64, top: f64, width: f64) {
        match self {
            Self::Paragraph(held) => held.draw(canvas, x, top, width),
            Self::Table(held) => held.draw(canvas, x, top),
            Self::Space(_) => {}
            Self::Logo(held) => held.draw(canvas, x, top - held.height()),
            Self::Bars(held) => held.draw(canvas, x, top - held.height()),
            Self::Qr(held) => held.draw(canvas, x, top - held.side()),
        }
    }

    fn split(&self, height: f64) -> Option<(Self, Self)> {
        match self {
            Self::Table(held) => held.split(height).map(|(fits, rest)| (fits.into(), rest.into())),
            _ => None,
        }
    }
}

/// What the page's margins and padding take from one side.
pub(super) fn inset(margin: f64) -> f64 {
    margin + FRAME_PADDING
}

/// The blocks one under the other, on as many pages of that size as they need.
pub(super) fn paginate(canvas: &mut Canvas, blocks: Vec<Block>, size: (f64, f64), margin: f64) {
    let (left, bottom, top) = (inset(margin), inset(margin), size.1 - inset(margin));
    let width = size.0 - 2.0 * left;
    let mut waiting: Vec<Block> = blocks.into_iter().rev().collect();
    canvas.open_page(size);
    let mut y = top;
    while let Some(block) = waiting.pop() {
        let (wide, tall) = block.size(width);
        let fits = y - tall >= bottom - FUZZ;
        if !fits {
            if let Some((fitting, rest)) = block.split(y - bottom) {
                waiting.extend([rest, fitting]);
                continue;
            }
            if y < top {
                waiting.push(block);
                canvas.open_page(size);
                y = top;
                continue;
            }
        }
        let shift = match block {
            Block::Paragraph(_) | Block::Space(_) => 0.0,
            _ => (width - wide) / 2.0,
        };
        block.draw(canvas, left + shift, y, width);
        y -= tall;
    }
}
