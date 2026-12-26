use super::*;

/// The position of `needle` in `hay` at or after `from`.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Reads the file as a PDF reader does: `startxref` to the table, every
/// entry to its object, the trailer's size; answers the objects' bodies.
fn parse(pdf: &[u8]) -> Vec<Vec<u8>> {
    assert!(pdf.starts_with(b"%PDF-1.4\n%"), "header");
    assert!(pdf.ends_with(b"%%EOF\n"), "end marker");
    let tail = text_of(&pdf[pdf.len() - 40..]);
    let start: usize = tail.split("startxref\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
    assert!(pdf[start..].starts_with(b"xref\n0 "), "startxref points at the table");
    let table = text_of(&pdf[start..]);
    let mut lines = table.lines().skip(1);
    let count: usize = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let entries: Vec<&str> = lines.by_ref().take(count).collect();
    assert_eq!(entries[0], "0000000000 65535 f ");
    assert!(table.contains(&format!("trailer\n<< /Size {count} /Root 1 0 R >>")));
    let mut bodies = Vec::new();
    for (n, entry) in entries.iter().enumerate().skip(1) {
        assert_eq!(entry.len(), 19, "each entry is 20 bytes with its newline");
        assert!(entry.ends_with(" 00000 n "));
        let offset: usize = entry[..10].parse().unwrap();
        let head = format!("{n} 0 obj\n");
        assert!(pdf[offset..].starts_with(head.as_bytes()), "object {n} sits at its offset");
        let body_start = offset + head.len();
        let end = find(pdf, b"\nendobj\n", body_start).unwrap();
        bodies.push(pdf[body_start..end].to_vec());
    }
    bodies
}

/// The content stream of a parsed page, checked against its `/Length`.
fn content(bodies: &[Vec<u8>]) -> String {
    let stream = &bodies[6];
    let dict = text_of(stream);
    let length: usize = dict.split("/Length ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let start = find(stream, b"stream\n", 0).unwrap() + 7;
    assert!(stream[start + length..].starts_with(b"\nendstream"), "the length is exact");
    text_of(&stream[start..start + length])
}

#[test]
fn the_document_is_a_valid_one_page_pdf() {
    let mut page = Page::new(A4.0, A4.1);
    page.set_font(Font::HelveticaBold, 16.0);
    page.text(30.0, 800.0, "MULEARN FOUNDATION");
    page.rect(30.0, 700.0, 270.0, 80.0);
    let bodies = parse(&page.finish());
    assert_eq!(bodies.len(), 7);
    assert_eq!(text_of(&bodies[0]), "<< /Type /Catalog /Pages 2 0 R >>");
    assert_eq!(text_of(&bodies[1]), "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    let page_dict = text_of(&bodies[2]);
    assert!(page_dict.contains("/MediaBox [0 0 595.276 841.89]"), "{page_dict}");
    assert!(page_dict.contains("/Font << /F1 4 0 R /F2 5 0 R /F3 6 0 R >>") && page_dict.contains("/Contents 7 0 R"));
    for (body, name) in bodies[3..6].iter().zip(["Helvetica", "Helvetica-Bold", "Helvetica-Oblique"]) {
        assert_eq!(
            text_of(body),
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>")
        );
    }
    assert_eq!(content(&bodies), "BT /F2 16 Tf 1 0 0 1 30 800 Tm (MULEARN FOUNDATION) Tj ET\n30 700 270 80 re S\n");
}

#[test]
fn an_empty_page_still_parses() {
    let bodies = parse(&Page::new(100.0, 50.0).finish());
    assert_eq!(content(&bodies), "");
    assert!(text_of(&bodies[2]).contains("/MediaBox [0 0 100 50]"));
}

#[test]
fn drawing_calls_write_their_operators() {
    let mut page = Page::new(A4.0, A4.1);
    page.set_stroke(Rgb::BLACK);
    page.set_line_width(1.5);
    page.set_fill(Rgb(0x8B, 0, 0));
    page.line(1.0, 2.0, 3.25, 4.0);
    page.set_font(Font::HelveticaOblique, 8.0);
    page.text(5.0, 6.0, "E. & O.E");
    page.set_fill(Rgb::BLUE);
    let text = content(&parse(&page.finish()));
    assert_eq!(
        text,
        "0 0 0 RG\n1.5 w\n0.545 0 0 rg\n1 2 m 3.25 4 l S\nBT /F3 8 Tf 1 0 0 1 5 6 Tm (E. & O.E) Tj ET\n0 0 1 rg\n"
    );
}

#[test]
fn aligned_text_starts_where_its_width_puts_it() {
    let mut page = Page::new(A4.0, A4.1);
    page.set_font(Font::Helvetica, 10.0);
    page.text_right(100.0, 10.0, "1,000.00");
    page.text_centred(100.0, 20.0, "1,000.00");
    let text = content(&parse(&page.finish()));
    // "1,000.00" is 38.92 pt wide in Helvetica 10.
    assert!(text.contains("1 0 0 1 61.08 10 Tm (1,000.00)"), "{text}");
    assert!(text.contains("1 0 0 1 80.54 20 Tm (1,000.00)"), "{text}");
}

#[test]
fn strings_are_escaped_and_encoded() {
    assert_eq!(literal(b"a(b)c\\d"), b"(a\\(b\\)c\\\\d)".to_vec());
    assert_eq!(literal(&encode("Thank µ €₹")), b"(Thank \\265 \\200?)".to_vec());
    assert_eq!(literal(b"\n\x7F"), b"(\\012\\177)".to_vec());
    let mut page = Page::new(10.0, 10.0);
    page.text(0.0, 0.0, "(x)");
    assert!(content(&parse(&page.finish())).contains("Tm (\\(x\\)) Tj"));
}

#[test]
fn numbers_are_short_and_never_negative_zero() {
    assert_eq!(num(30.0), "30");
    assert_eq!(num(565.275_590_551), "565.276");
    assert_eq!(num(0.5), "0.5");
    assert_eq!(num(-0.0001), "0");
    assert_eq!(num(-12.25), "-12.25");
    assert_eq!(num(0.0), "0");
    assert_eq!(num(100.0), "100");
}
