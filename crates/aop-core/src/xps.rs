//! Save As XPS: the printed pages as an XPS document (ECMA-388, the XML
//! Paper Specification).
//!
//! The pages are the PDF's own. `pdf::page_streams` lays the plan out and
//! draws each page as a PDF content stream, and this module reads those
//! streams back, operator by operator, and writes each one again as an XPS
//! fixed page: filled and stroked paths, clipping, and text as `Glyphs`
//! runs a reader can select and search. The PDF writer only ever uses a
//! handful of operators, and every one of them is handled here, so the two
//! documents cannot drift apart: there is one layout, drawn twice.
//!
//! XPS has no standard fonts, so the font the text is set in travels inside
//! the document, obfuscated as the specification requires (section 9.1.7.3):
//! its part is named by a GUID, and the font's first 32 bytes are XORed with
//! that GUID. Each run's advances are given explicitly, in Helvetica's
//! widths, so text lands exactly where the PDF's lines were measured to.

use std::fmt::Write as _;
use std::io::Write as _;

use crate::model::Project;
use crate::pdf::PrintOptions;

/// XPS measures in 1/96 inch; the page streams in points, 1/72 inch.
const PX_PER_PT: f32 = 96.0 / 72.0;

/// A 2D affine transform, `[a b c d e f]` as PDF and XPS both write it:
/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Matrix([f32; 6]);

impl Matrix {
    const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// This transform, then `then`.
    fn then(self, then: Matrix) -> Matrix {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = then.0;
        Matrix([
            a * a2 + b * c2,
            a * b2 + b * d2,
            c * a2 + d * c2,
            c * b2 + d * d2,
            e * a2 + f * c2 + e2,
            e * b2 + f * d2 + f2,
        ])
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    fn attribute(self) -> String {
        let [a, b, c, d, e, f] = self.0;
        format!("{},{},{},{},{},{}", num(a), num(b), num(c), num(d), num(e), num(f))
    }
}

/// A number as XAML takes it: short, and never `-0`.
fn num(value: f32) -> String {
    let rounded = (value * 10000.0).round() / 10000.0;
    if rounded == 0.0 {
        return "0".into();
    }
    let text = format!("{rounded:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn colour((r, g, b): (f32, f32, f32)) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#FF{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}

fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// One token of a PDF content stream.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f32),
    Name(String),
    Text(Vec<u8>),
    Operator(String),
}

/// Split a content stream into its tokens. Only what the PDF writer
/// produces has to be understood: numbers, names, literal strings and
/// operators.
fn tokens(stream: &[u8]) -> Vec<Token> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < stream.len() {
        let byte = stream[at];
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte == b'%' {
            while at < stream.len() && stream[at] != b'\n' {
                at += 1;
            }
        } else if byte == b'/' {
            let start = at + 1;
            at = start;
            while at < stream.len() && !stream[at].is_ascii_whitespace() && !b"/()[]<>".contains(&stream[at]) {
                at += 1;
            }
            out.push(Token::Name(String::from_utf8_lossy(&stream[start..at]).into_owned()));
        } else if byte == b'<' {
            // A hex string, which the PDF writer uses for text that is not
            // all printable ASCII.
            let start = at + 1;
            at = start;
            while at < stream.len() && stream[at] != b'>' {
                at += 1;
            }
            let digits: Vec<u8> = stream[start..at.min(stream.len())].iter().copied().filter(u8::is_ascii_hexdigit).collect();
            let value = |d: u8| (d as char).to_digit(16).unwrap_or(0) as u8;
            let text = digits.chunks(2).map(|pair| value(pair[0]) * 16 + pair.get(1).map_or(0, |&d| value(d))).collect();
            out.push(Token::Text(text));
            at += 1;
        } else if byte == b'(' {
            let (text, next) = literal(stream, at + 1);
            out.push(Token::Text(text));
            at = next;
        } else if byte == b'-' || byte == b'+' || byte == b'.' || byte.is_ascii_digit() {
            let start = at;
            at += 1;
            while at < stream.len() && (stream[at].is_ascii_digit() || stream[at] == b'.') {
                at += 1;
            }
            let text = String::from_utf8_lossy(&stream[start..at]);
            out.push(Token::Number(text.parse().unwrap_or(0.0)));
        } else {
            let start = at;
            while at < stream.len() && !stream[at].is_ascii_whitespace() && !b"/()[]<>".contains(&stream[at]) {
                at += 1;
            }
            if at == start {
                at += 1;
                continue;
            }
            out.push(Token::Operator(String::from_utf8_lossy(&stream[start..at]).into_owned()));
        }
    }
    out
}

/// A literal string from just after its `(`, with its escapes undone, and
/// where the stream goes on after its `)`.
fn literal(stream: &[u8], mut at: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut depth = 0;
    while at < stream.len() {
        let byte = stream[at];
        at += 1;
        match byte {
            b'\\' if at < stream.len() => {
                let next = stream[at];
                at += 1;
                match next {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'0'..=b'7' => {
                        let mut value = u32::from(next - b'0');
                        for _ in 0..2 {
                            if at < stream.len() && (b'0'..=b'7').contains(&stream[at]) {
                                value = value * 8 + u32::from(stream[at] - b'0');
                                at += 1;
                            }
                        }
                        out.push(value as u8);
                    }
                    b'\n' => {}
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(byte);
            }
            b')' if depth == 0 => return (out, at),
            b')' => {
                depth -= 1;
                out.push(byte);
            }
            other => out.push(other),
        }
    }
    (out, at)
}

/// WinAnsi bytes, as the PDF writer encodes its text, back to characters.
fn decode(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80 => '\u{20AC}',
            0x85 => '\u{2026}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            0x99 => '\u{2122}',
            b => char::from(b),
        })
        .collect()
}

#[derive(Debug, Clone)]
struct State {
    ctm: Matrix,
    fill: (f32, f32, f32),
    stroke: (f32, f32, f32),
    line_width: f32,
    /// How many clipping canvases this level opened, closed again by `Q`.
    canvases: usize,
}

/// One page of content stream, as the elements of an XPS fixed page.
/// `page` is the page transform: points from the bottom left to XPS units
/// from the top left.
fn translate(stream: &[u8], page: Matrix, font_uri: &str) -> String {
    let mut out = String::new();
    let mut state = State { ctm: Matrix::IDENTITY, fill: (0.0, 0.0, 0.0), stroke: (0.0, 0.0, 0.0), line_width: 1.0, canvases: 0 };
    let mut saved: Vec<State> = Vec::new();
    let mut operands: Vec<Token> = Vec::new();
    // The path being built, in user space: each figure's points, and whether
    // it was closed.
    let mut figures: Vec<(Vec<(f32, f32)>, bool)> = Vec::new();
    let mut clip_next = false;
    let mut font = (String::from("F1"), 12.0f32);
    let mut text_at = (0.0f32, 0.0f32);

    let number = |operands: &[Token], at: usize| match operands.get(at) {
        Some(Token::Number(n)) => *n,
        _ => 0.0,
    };

    for token in tokens(stream) {
        let Token::Operator(op) = token else {
            operands.push(token);
            continue;
        };
        let n = |i| number(&operands, i);
        match op.as_str() {
            "q" => saved.push(State { canvases: 0, ..state.clone() }),
            "Q" => {
                for _ in 0..state.canvases {
                    out.push_str("</Canvas>");
                }
                if let Some(back) = saved.pop() {
                    state = back;
                }
            }
            "cm" => state.ctm = Matrix([n(0), n(1), n(2), n(3), n(4), n(5)]).then(state.ctm),
            "rg" => state.fill = (n(0), n(1), n(2)),
            "RG" => state.stroke = (n(0), n(1), n(2)),
            "g" => state.fill = (n(0), n(0), n(0)),
            "G" => state.stroke = (n(0), n(0), n(0)),
            "w" => state.line_width = n(0),
            "m" => figures.push((vec![(n(0), n(1))], false)),
            "l" => match figures.last_mut() {
                Some((points, _)) => points.push((n(0), n(1))),
                None => figures.push((vec![(n(0), n(1))], false)),
            },
            "h" => {
                if let Some((_, closed)) = figures.last_mut() {
                    *closed = true;
                }
            }
            "re" => {
                let (x, y, w, h) = (n(0), n(1), n(2), n(3));
                figures.push((vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], true));
            }
            "W" | "W*" => clip_next = true,
            "f" | "F" | "f*" | "S" | "s" | "B" | "B*" | "b" | "b*" | "n" => {
                let fill = matches!(op.as_str(), "f" | "F" | "f*" | "B" | "B*" | "b" | "b*");
                let stroke = matches!(op.as_str(), "S" | "s" | "B" | "B*" | "b" | "b*");
                if matches!(op.as_str(), "s" | "b" | "b*")
                    && let Some((_, closed)) = figures.last_mut()
                {
                    *closed = true;
                }
                if clip_next {
                    // The clip is written in page units, so whatever is
                    // drawn inside it keeps its own transform.
                    let whole = state.ctm.then(page);
                    let data = geometry(&figures, Some(whole));
                    if !data.is_empty() {
                        let _ = write!(out, "<Canvas Clip=\"{data}\">");
                        state.canvases += 1;
                    }
                    clip_next = false;
                }
                if fill || stroke {
                    let data = geometry(&figures, None);
                    if !data.is_empty() {
                        let _ = write!(out, "<Path Data=\"{data}\" RenderTransform=\"{}\"", state.ctm.then(page).attribute());
                        if fill {
                            let _ = write!(out, " Fill=\"{}\"", colour(state.fill));
                        }
                        if stroke {
                            let _ = write!(
                                out,
                                " Stroke=\"{}\" StrokeThickness=\"{}\"",
                                colour(state.stroke),
                                num(state.line_width.max(0.1))
                            );
                        }
                        out.push_str("/>");
                    }
                }
                figures.clear();
            }
            "BT" => text_at = (0.0, 0.0),
            "ET" => {}
            "Tf" => {
                if let Some(Token::Name(name)) = operands.first() {
                    font = (name.clone(), n(1));
                }
            }
            "Td" => text_at = (text_at.0 + n(0), text_at.1 + n(1)),
            "Tj" => {
                if let Some(Token::Text(bytes)) = operands.first() {
                    let line = decode(bytes);
                    out.push_str(&glyphs(&line, font.1, font.0 == "F2", text_at, state.ctm.then(page), state.fill, font_uri));
                }
            }
            _ => {}
        }
        operands.clear();
    }
    for level in std::iter::once(&state).chain(saved.iter().rev()) {
        for _ in 0..level.canvases {
            out.push_str("</Canvas>");
        }
    }
    out
}

/// Path geometry in XAML's abbreviated syntax, through `through` when given.
fn geometry(figures: &[(Vec<(f32, f32)>, bool)], through: Option<Matrix>) -> String {
    let mut data = String::new();
    for (points, closed) in figures {
        for (index, &(x, y)) in points.iter().enumerate() {
            let (x, y) = through.map_or((x, y), |m| m.apply(x, y));
            let _ = write!(data, "{}{},{} ", if index == 0 { "M " } else { "L " }, num(x), num(y));
        }
        if *closed && !points.is_empty() {
            data.push_str("Z ");
        }
    }
    data.trim_end().to_string()
}

/// One line of text as a `Glyphs` run: the characters, for selecting and
/// searching, and Helvetica's advance for each, in hundredths of the em,
/// so the line takes the room the PDF measured it to take.
fn glyphs(line: &str, size: f32, bold: bool, at: (f32, f32), to_page: Matrix, fill: (f32, f32, f32), font_uri: &str) -> String {
    if line.is_empty() || size <= 0.0 {
        return String::new();
    }
    // Glyphs run downwards from their origin; the page stream's text space
    // runs upwards, so the line is flipped about its baseline.
    let transform = Matrix([1.0, 0.0, 0.0, -1.0, at.0, at.1]).then(to_page);
    let advances: Vec<String> =
        line.chars().map(|c| format!(",{}", num(crate::pdf::helvetica_width(c) as f32 / 10.0))).collect();
    // A string that starts with `{` would read as markup without the escape.
    let unicode = if line.starts_with('{') { format!("{{}}{line}") } else { line.to_string() };
    format!(
        "<Glyphs FontUri=\"{font_uri}\" FontRenderingEmSize=\"{}\" OriginX=\"0\" OriginY=\"0\" Fill=\"{}\" UnicodeString=\"{}\" Indices=\"{}\" RenderTransform=\"{}\"{}/>",
        num(size),
        colour(fill),
        xml(&unicode),
        advances.join(";"),
        transform.attribute(),
        if bold { " StyleSimulations=\"BoldSimulation\"" } else { "" }
    )
}

/// A GUID for the font's part name, taken from the font and the plan so the
/// same export gives the same bytes. Version 4 and variant bits set, so it
/// reads as an ordinary random GUID.
fn font_guid(font: &[u8], project: &Project) -> String {
    use sha2::Digest as _;
    let mut hash = sha2::Sha256::new();
    hash.update(font);
    hash.update(project.name.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// The font obfuscated as XPS requires: its first 32 bytes XORed with the
/// GUID its part is named by, the GUID's bytes taken from the string in
/// reverse order (ECMA-388, 9.1.7.3).
fn obfuscate(font: &[u8], guid: &str) -> Vec<u8> {
    let digits: String = guid.chars().filter(char::is_ascii_hexdigit).collect();
    let key: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    let mut out = font.to_vec();
    for (i, byte) in out.iter_mut().take(32).enumerate() {
        *byte ^= key[15 - (i % 16)];
    }
    out
}

/// The XPS document for this plan at these print settings, its text set in
/// `font` (a TrueType or OpenType font file, embedded obfuscated).
pub fn render(project: &Project, options: &PrintOptions, font: &[u8]) -> Vec<u8> {
    let (page_w, page_h, sheets) = crate::pdf::page_streams(project, options);
    let (width, height) = (page_w * PX_PER_PT, page_h * PX_PER_PT);
    let page = Matrix([PX_PER_PT, 0.0, 0.0, -PX_PER_PT, 0.0, height]);
    let guid = font_guid(font, project);
    let font_part = format!("/Resources/Fonts/{guid}.odttf");

    let mut zip = Zip::default();
    zip.add(
        "[Content_Types].xml",
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
            "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
            "<Default Extension=\"fdseq\" ContentType=\"application/vnd.ms-package.xps-fixeddocumentsequence+xml\"/>",
            "<Default Extension=\"fdoc\" ContentType=\"application/vnd.ms-package.xps-fixeddocument+xml\"/>",
            "<Default Extension=\"fpage\" ContentType=\"application/vnd.ms-package.xps-fixedpage+xml\"/>",
            "<Default Extension=\"odttf\" ContentType=\"application/vnd.ms-package.obfuscated-opentype\"/>",
            "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
            "</Types>"
        )
        .as_bytes(),
    );
    zip.add(
        "_rels/.rels",
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
            "<Relationship Id=\"R0\" Type=\"http://schemas.microsoft.com/xps/2005/06/fixedrepresentation\" Target=\"/FixedDocumentSequence.fdseq\"/>",
            "</Relationships>"
        )
        .as_bytes(),
    );
    zip.add(
        "FixedDocumentSequence.fdseq",
        concat!(
            "<FixedDocumentSequence xmlns=\"http://schemas.microsoft.com/xps/2005/06\">",
            "<DocumentReference Source=\"/Documents/1/FixedDocument.fdoc\"/>",
            "</FixedDocumentSequence>"
        )
        .as_bytes(),
    );
    let mut document = String::from("<FixedDocument xmlns=\"http://schemas.microsoft.com/xps/2005/06\">");
    for number in 1..=sheets.len() {
        let _ = write!(
            document,
            "<PageContent Source=\"/Documents/1/Pages/{number}.fpage\" Width=\"{}\" Height=\"{}\"/>",
            num(width),
            num(height)
        );
    }
    document.push_str("</FixedDocument>");
    zip.add("Documents/1/FixedDocument.fdoc", document.as_bytes());

    for (index, stream) in sheets.iter().enumerate() {
        let number = index + 1;
        let body = translate(stream, page, &font_part);
        let fixed = format!(
            "<FixedPage xmlns=\"http://schemas.microsoft.com/xps/2005/06\" xml:lang=\"en-US\" Width=\"{}\" Height=\"{}\">{body}</FixedPage>",
            num(width),
            num(height)
        );
        zip.add(&format!("Documents/1/Pages/{number}.fpage"), fixed.as_bytes());
        let rels = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"R0\" Type=\"http://schemas.microsoft.com/xps/2005/06/required-resource\" Target=\"{font_part}\"/></Relationships>"
        );
        zip.add(&format!("Documents/1/Pages/_rels/{number}.fpage.rels"), rels.as_bytes());
    }
    zip.add(font_part.trim_start_matches('/'), &obfuscate(font, &guid));
    zip.finish()
}

/// Write the XPS document to `path`.
pub fn save(project: &Project, options: &PrintOptions, font: &[u8], path: &std::path::Path) -> std::io::Result<()> {
    alterion_fs::write(path, render(project, options, font))
}

/// Just enough of a zip writer for an XPS package: deflated entries, a
/// central directory, no zip64 (a printed plan is nowhere near 4 GB).
#[derive(Default)]
struct Zip {
    bytes: Vec<u8>,
    directory: Vec<u8>,
    count: u16,
}

impl Zip {
    fn add(&mut self, name: &str, data: &[u8]) {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = encoder.write_all(data);
        let packed = encoder.finish().unwrap_or_default();
        let offset = self.bytes.len() as u32;
        let name = name.as_bytes();
        // Midnight, 1 January 1980: the first moment a zip can say, so the
        // same plan always makes the same bytes.
        let (time, date) = (0u16, 0x21u16);

        let local = &mut self.bytes;
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&8u16.to_le_bytes());
        local.extend_from_slice(&time.to_le_bytes());
        local.extend_from_slice(&date.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name);
        local.extend_from_slice(&packed);

        let entry = &mut self.directory;
        entry.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        entry.extend_from_slice(&20u16.to_le_bytes());
        entry.extend_from_slice(&20u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&8u16.to_le_bytes());
        entry.extend_from_slice(&time.to_le_bytes());
        entry.extend_from_slice(&date.to_le_bytes());
        entry.extend_from_slice(&crc.to_le_bytes());
        entry.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(name.len() as u16).to_le_bytes());
        entry.extend_from_slice(&[0u8; 8]);
        entry.extend_from_slice(&0u32.to_le_bytes());
        entry.extend_from_slice(&offset.to_le_bytes());
        entry.extend_from_slice(name);
        self.count += 1;
    }

    fn finish(mut self) -> Vec<u8> {
        let start = self.bytes.len() as u32;
        let size = self.directory.len() as u32;
        self.bytes.extend_from_slice(&self.directory);
        self.bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.bytes.extend_from_slice(&[0u8; 4]);
        self.bytes.extend_from_slice(&self.count.to_le_bytes());
        self.bytes.extend_from_slice(&self.count.to_le_bytes());
        self.bytes.extend_from_slice(&size.to_le_bytes());
        self.bytes.extend_from_slice(&start.to_le_bytes());
        self.bytes.extend_from_slice(&0u16.to_le_bytes());
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entries of a zip this module wrote, inflated, by name.
    fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        use std::io::Read as _;
        let mut out = Vec::new();
        let mut at = 0;
        while at + 30 <= bytes.len() && bytes[at..at + 4] == 0x0403_4b50u32.to_le_bytes() {
            let packed = u32::from_le_bytes(bytes[at + 18..at + 22].try_into().unwrap()) as usize;
            let name_len = u16::from_le_bytes(bytes[at + 26..at + 28].try_into().unwrap()) as usize;
            let name = String::from_utf8(bytes[at + 30..at + 30 + name_len].to_vec()).unwrap();
            let data = &bytes[at + 30 + name_len..at + 30 + name_len + packed];
            let mut inflated = Vec::new();
            flate2::read::DeflateDecoder::new(data).read_to_end(&mut inflated).unwrap();
            out.push((name, inflated));
            at += 30 + name_len + packed;
        }
        out
    }

    fn plan() -> Project {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let mut project = Project::blank(start);
        project.name = "Bridge".into();
        for name in ["Survey", "Foundations", "Deck & rails"] {
            let id = project.allocate_task_id();
            project.tasks.push(crate::model::Task::new(id, name, 3 * crate::MINUTES_PER_DAY));
        }
        crate::schedule::schedule(&mut project).unwrap();
        project
    }

    #[test]
    fn the_package_has_the_parts_xps_requires_and_the_pdfs_pages() {
        let project = plan();
        let options = PrintOptions::default();
        let font = b"\x00\x01\x00\x00not really a font, but bytes enough to obfuscate".to_vec();
        let bytes = render(&project, &options, &font);
        let parts = entries(&bytes);
        let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
        for needed in ["[Content_Types].xml", "_rels/.rels", "FixedDocumentSequence.fdseq", "Documents/1/FixedDocument.fdoc"] {
            assert!(names.contains(&needed), "{needed} missing from {names:?}");
        }
        let pages = names.iter().filter(|n| n.ends_with(".fpage")).count();
        assert_eq!(pages, crate::pdf::page_count(&project, &options), "one fixed page per PDF page");

        let first = &parts.iter().find(|(n, _)| n == "Documents/1/Pages/1.fpage").unwrap().1;
        let first = String::from_utf8(first.clone()).unwrap();
        assert!(first.contains("UnicodeString=\"Deck &amp; rails\""), "text is selectable glyph runs");
        assert!(first.contains("<Path "), "bars and rules are paths");
        assert!(first.contains("<Canvas Clip="), "the body is clipped as the PDF clips it");
        assert_eq!(first.matches("<Canvas").count(), first.matches("</Canvas>").count());

        let (font_name, stored) = parts.iter().find(|(n, _)| n.ends_with(".odttf")).unwrap();
        let guid = font_name.trim_start_matches("Resources/Fonts/").trim_end_matches(".odttf");
        assert_eq!(guid.len(), 36);
        assert_ne!(stored[..32], font[..32], "the first 32 bytes are obfuscated");
        assert_eq!(stored[32..], font[32..], "and only those");
        assert_eq!(obfuscate(stored, guid), font, "XOR with the same key gives the font back");
        assert!(first.contains(&format!("FontUri=\"/{font_name}\"")));
    }

    /// Writes a sample with a real font, for opening in an XPS viewer:
    /// `AOP_XPS_SAMPLE=/path/out.xps cargo test -p aop-core -- --ignored xps_sample`.
    #[test]
    #[ignore]
    fn xps_sample() {
        let Ok(path) = std::env::var("AOP_XPS_SAMPLE") else { return };
        let font = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../aop-app/assets/fonts/InterVariable.ttf")).unwrap();
        std::fs::write(path, render(&plan(), &PrintOptions::default(), &font)).unwrap();
    }

    #[test]
    fn the_key_is_the_guid_read_backwards() {
        // The specification's own example GUID: byte 0 of the font is XORed
        // with the last pair of hex digits, byte 15 with the first.
        let guid = "B03B02B6-1B3D-4E1F-B3A1-5FC4EB2E62DC";
        let font = vec![0u8; 40];
        let out = obfuscate(&font, guid);
        assert_eq!(out[0], 0xDC);
        assert_eq!(out[1], 0x62);
        assert_eq!(out[15], 0xB0);
        assert_eq!(out[16], 0xDC);
        assert_eq!(out[32], 0);
    }

    #[test]
    fn a_content_stream_reads_back_as_tokens() {
        let read = tokens(b"q 1 0 0 1 72 -5.5 cm /F2 9 Tf (a \\(b\\) \\226) Tj <4F4b> Tj Q");
        assert_eq!(read[13], Token::Text(b"OK".to_vec()));
        assert_eq!(read[0], Token::Operator("q".into()));
        assert_eq!(read[7], Token::Operator("cm".into()));
        assert_eq!(read[6], Token::Number(-5.5));
        assert_eq!(read[8], Token::Name("F2".into()));
        assert_eq!(decode(match &read[11] {
            Token::Text(t) => t,
            other => panic!("{other:?}"),
        }), "a (b) \u{2013}");
    }
}
