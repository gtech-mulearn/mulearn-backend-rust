//! The receipt's page: Django's coordinates (reportlab points, origin at
//! the bottom left), boxes and texts, top to bottom.
//!
//! One fix: when there is a company, Django drew the consignee's address
//! over its "Contact:" line (both at 37 points down); the address starts a
//! line lower, as it did in the buyer box.

use platform::pdf::{A4, Font, Page, Rgb};

use super::{Receipt, words};
use crate::amount::grouped;

const LEFT: f64 = 30.0;
const BOX_X: f64 = 300.0;
const DARK_RED: Rgb = Rgb(0x8B, 0, 0);
const BANK: [(&str, &str); 4] = [
    ("A/c Holder's Name :", "MULEARN FOUNDATION"),
    ("Bank Name        :", "ICICI Bank"),
    ("A/c No.          :", "263405011014"),
    ("Branch & IFS Code:", "Technopark, Trivandrum & ICIC0002534"),
];
const COLUMNS: [f64; 6] = [35.0, 245.0, 65.0, 65.0, 45.0, 80.0];
const HEADERS: [&str; 6] = ["Sl\nNo.", "Particulars", "Quantity", "Rate", "per", "Amount"];

/// Page geometry: the right margin and the right boxes' width.
struct Frame {
    right: f64,
    half: f64,
}

/// `i` as a coordinate factor (a line index: small).
#[allow(clippy::cast_precision_loss)]
fn nth(i: usize) -> f64 {
    i as f64
}

/// The address in lines of 40 characters, the first two.
fn address_lines(address: &str) -> Vec<String> {
    let chars: Vec<char> = address.chars().collect();
    chars.chunks(40).take(2).map(|c| c.iter().collect()).collect()
}

/// A pair of boxes on the right, `height` tall, from `top` down, with
/// labels 12 points below `top`.
fn pair(p: &mut Page, f: &Frame, top: f64, height: f64, labels: [&str; 2]) {
    p.rect(BOX_X, top - height, f.half, height);
    p.rect(BOX_X + f.half, top - height, f.half, height);
    p.set_font(Font::Helvetica, 8.0);
    p.text(BOX_X + 5.0, top - 12.0, labels[0]);
    p.text(BOX_X + f.half + 5.0, top - 12.0, labels[1]);
}

/// The party box on the left (consignee or buyer): its title, the company
/// or name, the contact when there is a company, and two address lines.
fn party(p: &mut Page, r: &Receipt<'_>, top: f64, height: f64, heading: &str) {
    p.rect(LEFT, top - height, 270.0, height);
    p.set_font(Font::Helvetica, 8.0);
    p.text(LEFT + 5.0, top - 12.0, heading);
    p.set_font(Font::HelveticaBold, 9.0);
    let d = r.donor;
    let address_at = if d.company.is_empty() {
        p.text(LEFT + 5.0, top - 25.0, &d.name);
        37.0
    } else {
        p.text(LEFT + 5.0, top - 25.0, &d.company);
        p.set_font(Font::Helvetica, 8.0);
        p.text(LEFT + 5.0, top - 37.0, &format!("Contact: {}", d.name));
        49.0
    };
    p.set_font(Font::Helvetica, 8.0);
    for (i, line) in address_lines(&d.address).iter().enumerate() {
        p.text(LEFT + 5.0, top - address_at - 12.0 * nth(i), line);
    }
}

/// The title and the foundation's and invoice's boxes; the next top.
fn header(p: &mut Page, f: &Frame, r: &Receipt<'_>, top: f64) -> f64 {
    p.set_font(Font::HelveticaBold, 16.0);
    p.text_centred(A4.0 / 2.0, top, "INVOICE");
    let y = top - 30.0;
    p.set_stroke(Rgb::BLACK);
    p.set_line_width(1.0);
    p.rect(LEFT, y - 80.0, 270.0, 80.0);
    p.set_font(Font::HelveticaBold, 10.0);
    p.text(LEFT + 5.0, y - 15.0, "MULEARN FOUNDATION");
    p.set_font(Font::Helvetica, 8.0);
    p.text(LEFT + 5.0, y - 28.0, "NILA BUILDING, PHASE-1, TECHNOPARK");
    p.text(LEFT + 5.0, y - 40.0, "KARYAVATTOM, THIRUVANANTHAPURAM");
    p.set_fill(Rgb::BLUE);
    p.text(LEFT + 5.0, y - 52.0, "E-Mail: mulearnadmin@gtechindia.org");
    p.set_fill(Rgb::BLACK);
    pair(p, f, y, 35.0, ["Invoice No.", "Dated"]);
    p.set_font(Font::HelveticaBold, 9.0);
    p.text(BOX_X + 5.0, y - 28.0, &r.invoice_number);
    p.text(BOX_X + f.half + 5.0, y - 28.0, &r.date);
    pair(p, f, y - 35.0, 25.0, ["Delivery Note", "Mode/Terms of Payment"]);
    p.text(BOX_X + f.half + 5.0, y - 57.0, "Online Payment");
    pair(p, f, y - 60.0, 20.0, ["Reference No. & Date.", "Other References"]);
    y - 80.0
}

/// The consignee and buyer rows; the next top.
fn parties(p: &mut Page, f: &Frame, r: &Receipt<'_>, top: f64) -> f64 {
    party(p, r, top, 70.0, "Consignee (Ship to)");
    pair(p, f, top, 25.0, ["Buyer's Order No.", "Dated"]);
    pair(p, f, top - 25.0, 25.0, ["Dispatch Doc No.", "Delivery Note Date"]);
    pair(p, f, top - 50.0, 20.0, ["Dispatched through", "Destination"]);
    let y = top - 70.0;
    party(p, r, y, 60.0, "Buyer (Bill to)");
    p.rect(BOX_X, y - 60.0, f.right - BOX_X, 60.0);
    p.set_font(Font::Helvetica, 8.0);
    p.text(BOX_X + 5.0, y - 12.0, "Terms of Delivery");
    y - 60.0
}

/// A row of the items table's cells, `height` tall.
fn cells(p: &mut Page, top: f64, height: f64) {
    let mut x = LEFT;
    for width in COLUMNS {
        p.rect(x, top - height, width, height);
        x += width;
    }
}

/// The items table and the total; the next top.
fn items(p: &mut Page, f: &Frame, r: &Receipt<'_>, top: f64) -> f64 {
    let mut left = LEFT;
    for (header, width) in HEADERS.iter().zip(COLUMNS) {
        p.rect(left, top - 25.0, width, 25.0);
        p.set_font(Font::HelveticaBold, 9.0);
        for (j, line) in header.split('\n').enumerate() {
            p.text_centred(left + width / 2.0, top - 10.0 - 10.0 * nth(j), line);
        }
        left += width;
    }
    let y = top - 25.0;
    cells(p, y, 120.0);
    p.set_font(Font::Helvetica, 10.0);
    p.text_centred(LEFT + COLUMNS[0] / 2.0, y - 20.0, "1");
    p.set_font(Font::HelveticaBold, 10.0);
    p.text(LEFT + COLUMNS[0] + 10.0, y - 20.0, "Sponsorship-Mulearn");
    p.set_font(Font::Helvetica, 9.0);
    p.text(LEFT + COLUMNS[0] + 10.0, y - 35.0, &format!("({})", r.label));
    p.set_font(Font::Helvetica, 10.0);
    p.text_right(f.right - 10.0, y - 20.0, &grouped(r.paise));
    let y = y - 120.0;
    cells(p, y, 25.0);
    p.set_font(Font::HelveticaBold, 10.0);
    p.text_right(f.right - COLUMNS[5] - 10.0, y - 17.0, "Total");
    p.set_fill(Rgb::BLUE);
    p.text_right(f.right - 10.0, y - 17.0, &format!("Rs. {}", grouped(r.paise)));
    p.set_fill(Rgb::BLACK);
    p.set_font(Font::HelveticaOblique, 8.0);
    p.text_right(f.right - 5.0, y - 35.0, "E. & O.E");
    y - 25.0
}

/// The amount in words, remarks, bank details, signature and footer.
fn closing(p: &mut Page, f: &Frame, r: &Receipt<'_>, top: f64) {
    p.rect(LEFT, top - 30.0, f.right - LEFT, 30.0);
    p.set_font(Font::HelveticaBold, 9.0);
    p.set_fill(Rgb::BLUE);
    p.text(LEFT + 5.0, top - 12.0, "Amount Chargeable (in words)");
    p.set_fill(Rgb::BLACK);
    p.set_font(Font::HelveticaBold, 10.0);
    p.text(LEFT + 5.0, top - 25.0, &format!("{} {}", r.currency, words(r.paise)));
    let y = top - 30.0;
    p.rect(LEFT, y - 100.0, 200.0, 100.0);
    p.rect(LEFT + 200.0, y - 100.0, f.right - LEFT - 200.0, 100.0);
    p.set_font(Font::HelveticaOblique, 8.0);
    p.text(LEFT + 5.0, y - 12.0, "Remarks:");
    p.set_font(Font::Helvetica, 9.0);
    p.text(LEFT + 5.0, y - 25.0, r.remarks);
    let bank_x = LEFT + 210.0;
    p.set_font(Font::HelveticaBold, 9.0);
    p.text_centred(bank_x + 80.0, y - 15.0, "Company's Bank Details");
    for (i, (label, value)) in BANK.iter().enumerate() {
        let line_y = y - 30.0 - 12.0 * nth(i);
        p.set_font(Font::Helvetica, 8.0);
        p.text(bank_x + 5.0, line_y, label);
        p.set_font(Font::HelveticaBold, 8.0);
        if value.contains("ICIC") || value.contains("MULEARN") {
            p.set_fill(DARK_RED);
        }
        p.text(bank_x + 90.0, line_y, value);
        p.set_fill(Rgb::BLACK);
    }
    p.set_font(Font::HelveticaBold, 9.0);
    p.set_fill(DARK_RED);
    p.text_right(f.right - 10.0, y - 75.0, "for MULEARN FOUNDATION");
    p.set_fill(Rgb::BLACK);
    let y = y - 100.0;
    p.rect(LEFT, y - 30.0, f.right - LEFT, 30.0);
    p.set_font(Font::HelveticaOblique, 9.0);
    p.text_right(f.right - 10.0, y - 20.0, "Authorised Signatory");
    let y = y - 30.0;
    p.set_fill(DARK_RED);
    p.set_font(Font::Helvetica, 9.0);
    p.text_centred(A4.0 / 2.0, y - 20.0, "This is a Computer Generated Invoice");
    p.set_fill(Rgb::BLACK);
}

/// The receipt as a PDF document.
#[must_use]
pub fn pdf(r: &Receipt<'_>) -> Vec<u8> {
    let (width, height) = A4;
    let f = Frame { right: width - 30.0, half: (width - 30.0 - BOX_X) / 2.0 };
    let mut p = Page::new(width, height);
    let y = header(&mut p, &f, r, height - 30.0);
    let y = parties(&mut p, &f, r, y);
    let y = items(&mut p, &f, r, y);
    closing(&mut p, &f, r, y);
    p.finish()
}
