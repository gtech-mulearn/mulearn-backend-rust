//! One-page PDF documents written in memory, without a dependency: the
//! standard Helvetica fonts (not embedded, `WinAnsiEncoding`), text, lines
//! and stroked rectangles, an uncompressed content stream and a classic
//! cross-reference table. Enough for the donation receipt Django drew with
//! ReportLab's canvas (`api/donate/views.py:generate_donation_invoice`); the
//! calls mirror that canvas (`setFont`, `drawString`, `drawCentredString`,
//! `drawRightString`, `rect`, `line`, `setFillColor`, `setStrokeColor`,
//! `setLineWidth`), with the origin at the bottom left and sizes in points.
//!
//! ```
//! use platform::pdf::{A4, Font, Page};
//! let mut page = Page::new(A4.0, A4.1);
//! page.set_font(Font::HelveticaBold, 16.0);
//! page.text_centred(A4.0 / 2.0, A4.1 - 30.0, "INVOICE");
//! page.rect(30.0, 700.0, 270.0, 80.0);
//! let pdf = page.finish();
//! assert!(pdf.starts_with(b"%PDF-1.4\n") && pdf.ends_with(b"%%EOF\n"));
//! ```

mod metrics;

use std::fmt::Write as _;

pub use metrics::{encode, string_width, win_ansi};

/// ISO A4 in points, as ReportLab's `pagesizes.A4`.
pub const A4: (f64, f64) = (595.275_590_551_181_2, 841.889_763_779_527_7);

/// A standard font. The three are declared on every page as `/F1`..`/F3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    /// Helvetica.
    Helvetica,
    /// Helvetica-Bold.
    HelveticaBold,
    /// Helvetica-Oblique.
    HelveticaOblique,
}

impl Font {
    const ALL: [Self; 3] = [Self::Helvetica, Self::HelveticaBold, Self::HelveticaOblique];

    fn base_name(self) -> &'static str {
        match self {
            Self::Helvetica => "Helvetica",
            Self::HelveticaBold => "Helvetica-Bold",
            Self::HelveticaOblique => "Helvetica-Oblique",
        }
    }

    fn resource(self) -> &'static str {
        match self {
            Self::Helvetica => "F1",
            Self::HelveticaBold => "F2",
            Self::HelveticaOblique => "F3",
        }
    }
}

/// A colour as 8-bit red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Black, the starting colour of text and lines.
    pub const BLACK: Self = Self(0, 0, 0);
    /// ReportLab's `colors.blue` (`#0000FF`).
    pub const BLUE: Self = Self(0, 0, 0xFF);

    fn operands(self) -> String {
        let part = |v: u8| num(f64::from(v) / 255.0);
        format!("{} {} {}", part(self.0), part(self.1), part(self.2))
    }
}

/// One page being drawn. Every call appends to its content stream.
#[derive(Debug)]
pub struct Page {
    width: f64,
    height: f64,
    content: Vec<u8>,
    font: Font,
    size: f64,
}

impl Page {
    /// An empty page of `width` x `height` points, Helvetica 12 selected
    /// (ReportLab's initial font).
    #[must_use]
    pub fn new(width: f64, height: f64) -> Self {
        Self { width, height, content: Vec::new(), font: Font::Helvetica, size: 12.0 }
    }

    /// Selects the font of the text drawn next.
    pub fn set_font(&mut self, font: Font, size: f64) {
        self.font = font;
        self.size = size;
    }

    /// The colour text is filled with.
    pub fn set_fill(&mut self, color: Rgb) {
        self.op(&format!("{} rg", color.operands()));
    }

    /// The colour lines and rectangles are stroked with.
    pub fn set_stroke(&mut self, color: Rgb) {
        self.op(&format!("{} RG", color.operands()));
    }

    /// The width of lines and rectangle edges.
    pub fn set_line_width(&mut self, width: f64) {
        self.op(&format!("{} w", num(width)));
    }

    /// Draws `text` starting at (`x`, `y`) on its baseline.
    pub fn text(&mut self, x: f64, y: f64, text: &str) {
        let mut op = format!("BT /{} {} Tf 1 0 0 1 {} {} Tm ", self.font.resource(), num(self.size), num(x), num(y))
            .into_bytes();
        op.extend_from_slice(&literal(&encode(text)));
        op.extend_from_slice(b" Tj ET\n");
        self.content.extend_from_slice(&op);
    }

    /// Draws `text` centred on `x`.
    pub fn text_centred(&mut self, x: f64, y: f64, text: &str) {
        self.text(x - string_width(text, self.font, self.size) / 2.0, y, text);
    }

    /// Draws `text` ending at `x`.
    pub fn text_right(&mut self, x: f64, y: f64, text: &str) {
        self.text(x - string_width(text, self.font, self.size), y, text);
    }

    /// Strokes the rectangle whose bottom-left corner is (`x`, `y`).
    pub fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.op(&format!("{} {} {} {} re S", num(x), num(y), num(width), num(height)));
    }

    /// Strokes a line from (`x1`, `y1`) to (`x2`, `y2`).
    pub fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
        self.op(&format!("{} {} m {} {} l S", num(x1), num(y1), num(x2), num(y2)));
    }

    fn op(&mut self, op: &str) {
        self.content.extend_from_slice(op.as_bytes());
        self.content.push(b'\n');
    }

    /// The finished document: catalog, page tree, the page, its three
    /// fonts and its content stream, then the cross-reference table and the
    /// trailer.
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> =
            vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()];
        let fonts: String = Font::ALL.iter().zip(4..).fold(String::new(), |mut s, (f, n)| {
            let _ = write!(s, " /{} {n} 0 R", f.resource());
            s
        });
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font <<{fonts} >> >> /Contents 7 0 R >>",
                num(self.width),
                num(self.height)
            )
            .into_bytes(),
        );
        for font in Font::ALL {
            let dict =
                format!("<< /Type /Font /Subtype /Type1 /BaseFont /{} /Encoding /WinAnsiEncoding >>", font.base_name());
            objects.push(dict.into_bytes());
        }
        let mut stream = format!("<< /Length {} >>\nstream\n", self.content.len()).into_bytes();
        stream.extend_from_slice(&self.content);
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
        assemble(&objects)
    }
}

/// The file around `objects`, numbered from 1 in order.
fn assemble(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (n, body) in (1..).zip(objects) {
        offsets.push(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        let _ = writeln!(table, "{offset:010} 00000 n ");
    }
    let _ = write!(table, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
    out.extend_from_slice(table.as_bytes());
    out
}

/// A PDF literal string of `bytes`: parentheses and backslashes escaped,
/// bytes outside printable ASCII as octal escapes.
fn literal(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![b'('];
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            0x20..=0x7E => out.push(b),
            _ => out.extend_from_slice(format!("\\{b:03o}").as_bytes()),
        }
    }
    out.push(b')');
    out
}

/// A number as a content-stream operand: at most three decimals, no
/// trailing zeros, never `-0`.
fn num(v: f64) -> String {
    let text = format!("{v:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}

#[cfg(test)]
mod tests;
