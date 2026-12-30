//! Whether an SVG cover is one Direct2D can draw as a browser would, and
//! soon. Read with XmlLite, the parser Direct2D itself uses, so the two agree
//! on what the file says.
//!
//! Direct2D has no style sheets, masks, patterns or filters: shapes that use
//! them come out black or uncut, so the plain page is drawn instead. It has no
//! text either, but a cover without its words still looks right: they would be
//! too small to read, and the title is in the strip.
//!
//! A drawing can also be small as a file and endless to draw: shapes that
//! reuse shapes that reuse shapes, a path that crosses itself everywhere, or a
//! line of a billion dashes. Nothing can
//! stop Direct2D once it has started, so such a file is found beforehand.

use std::collections::HashMap;

use windows::Win32::Data::Xml::XmlLite::*;
use windows::Win32::Foundation::S_OK;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{Interface, PCWSTR, Result};

/// Elements Direct2D doesn't draw as it should.
const MISSING: [&str; 4] = ["style", "mask", "pattern", "filter"];
/// The most work a drawing may be, in bytes of markup, each counted as often
/// as it is drawn. About a second's worth on a PC of 2020.
const MAX_WORK: u64 = 8_000_000;
/// What drawing any element costs, however short its markup.
const ELEMENT_WORK: u64 = 50;
/// How many of an embedded image's pixels are one byte's work.
const PIXELS_PER_WORK: u64 = 64;
/// A path's lines are compared with each other, so its work grows with the
/// square of its length: this many bytes cost their own length again.
const PATH_LENGTH: u64 = 4096;
/// The deepest elements may nest.
const MAX_DEPTH: usize = 200;
/// The longest path from an element through those inside it and those it uses.
const MAX_PATH: usize = 1000;

const DASHES: &[u8] = b"stroke-dasharray";
/// As long as [`DASHES`], and nothing to Direct2D.
const NO_DASHES: &[u8] = b"data-dasharray-x";

/// The SVG with its dashed lines made solid. At a thumbnail's size the two
/// hardly differ, and a line can have any number of dashes.
pub fn without_dashes(svg: &[u8]) -> Vec<u8> {
    let mut svg = svg.to_vec();
    let mut i = 0;
    while let Some(at) = svg[i..].iter().position(|&b| b == DASHES[0]) {
        i += at;
        if svg[i..].starts_with(DASHES) {
            svg[i..i + DASHES.len()].copy_from_slice(NO_DASHES);
        }
        i += 1;
    }
    svg
}

#[derive(Default)]
struct Element {
    work: u64,
    children: Vec<usize>,
    /// The ids its attributes name, as `#id` or `url(#id)`.
    uses: Vec<String>,
}

/// Whether to draw this SVG, which has been through [`without_dashes`].
/// `pixels` tells how many pixels an embedded image has, 0 for one that
/// can't be read.
pub fn is_drawable(svg: &[u8], pixels: impl Fn(&[u8]) -> u64) -> bool {
    let Ok(Some((elements, ids))) = read(svg, pixels) else { return false };
    let mut drawing = Drawing { elements: &elements, ids: &ids, known: vec![None; elements.len()] };
    drawing.work(0, 0).is_some()
}

struct Drawing<'a> {
    elements: &'a [Element],
    ids: &'a HashMap<String, Vec<usize>>,
    /// The work of the elements looked at; `Some(None)` while looking.
    known: Vec<Option<Option<u64>>>,
}

impl Drawing<'_> {
    /// The work of an element with all it holds and uses, or `None` when that
    /// is over [`MAX_WORK`] or the element uses itself.
    fn work(&mut self, index: usize, path: usize) -> Option<u64> {
        if path > MAX_PATH {
            return None;
        }
        if let Some(known) = self.known[index] {
            return known;
        }
        self.known[index] = Some(None);
        let (elements, ids) = (self.elements, self.ids);
        let element = &elements[index];
        let used = element.uses.iter().filter_map(|id| ids.get(id)).flatten();
        let mut work = element.work;
        for &part in element.children.iter().chain(used) {
            work = work.checked_add(self.work(part, path + 1)?).filter(|&w| w <= MAX_WORK)?;
        }
        self.known[index] = Some((work <= MAX_WORK).then_some(work));
        self.known[index]?
    }
}

type Elements = (Vec<Element>, HashMap<String, Vec<usize>>);

/// The SVG's elements, the root first, and which have each id. `None` when it
/// isn't an SVG or has something Direct2D can't draw.
fn read(svg: &[u8], pixels: impl Fn(&[u8]) -> u64) -> Result<Option<Elements>> {
    let mut elements: Vec<Element> = Vec::new();
    let mut ids: HashMap<String, Vec<usize>> = HashMap::new();
    // The elements the reader is inside, outermost first.
    let mut open: Vec<usize> = Vec::new();
    unsafe {
        let mut reader = std::ptr::null_mut();
        CreateXmlReader(&IXmlReader::IID, &mut reader, None)?;
        let reader = IXmlReader::from_raw(reader);
        reader.SetInput(&SHCreateMemStream(Some(svg)).ok_or(windows::Win32::Foundation::E_FAIL)?)?;
        loop {
            let mut node = XmlNodeType_None;
            let read = reader.Read(Some(&mut node));
            if read != S_OK {
                // S_FALSE at the end of the file.
                read.ok()?;
                return Ok((!elements.is_empty()).then_some((elements, ids)));
            }
            if node == XmlNodeType_EndElement {
                open.pop();
            }
            if node != XmlNodeType_Element {
                continue;
            }
            let empty = reader.IsEmptyElement().as_bool();
            let name = text(|value, length| reader.GetLocalName(value, Some(length)))?;
            if MISSING.contains(&name.as_str()) || open.len() >= MAX_DEPTH || (elements.is_empty() && name != "svg") {
                return Ok(None);
            }
            let index = elements.len();
            let mut element = Element { work: ELEMENT_WORK + name.len() as u64, ..Default::default() };
            let mut more = reader.MoveToFirstAttribute();
            while more == S_OK {
                let attribute = text(|value, length| reader.GetLocalName(value, Some(length)))?;
                let value = text(|value, length| reader.GetValue(value, Some(length)))?;
                element.work += (attribute.len() + value.len()) as u64;
                // Dashes that `without_dashes` missed, in another encoding say.
                if attribute.as_bytes() == DASHES || value.as_bytes().windows(DASHES.len()).any(|w| w == DASHES) {
                    return Ok(None);
                }
                if attribute == "d" || attribute == "points" {
                    let length = value.len() as u64;
                    element.work += length * length / PATH_LENGTH;
                } else if attribute == "id" {
                    ids.entry(value).or_default().push(index);
                } else if name == "image" && attribute == "href" && value.trim_start().starts_with("data:") {
                    let Some(image) = embedded(&value) else { return Ok(None) };
                    element.work += pixels(&image) / PIXELS_PER_WORK;
                } else {
                    let ends = |c: char| c.is_whitespace() || matches!(c, ')' | '\'' | '"' | ';');
                    element.uses.extend(value.split('#').skip(1).filter_map(|id| id.split(ends).next()).map(Into::into));
                }
                more = reader.MoveToNextAttribute();
            }
            more.ok()?;
            elements.push(element);
            if let Some(&parent) = open.last() {
                elements[parent].children.push(index);
            }
            if !empty {
                open.push(index);
            }
        }
    }
}

/// A string the reader keeps, copied.
unsafe fn text(get: impl Fn(*mut PCWSTR, *mut u32) -> Result<()>) -> Result<String> {
    let (mut value, mut length) = (PCWSTR::null(), 0u32);
    get(&mut value, &mut length)?;
    if value.is_null() || length == 0 {
        return Ok(String::new());
    }
    Ok(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(value.0, length as usize) }))
}

/// The bytes of a `data:…;base64,…` address.
fn embedded(address: &str) -> Option<Vec<u8>> {
    let (kind, data) = address.split_once(',')?;
    if !kind.trim_end().ends_with(";base64") {
        return None;
    }
    let mut bytes = Vec::with_capacity(data.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0);
    for c in data.bytes().filter(|b| !b.is_ascii_whitespace()) {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = bits << 6 | u32::from(six);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(inner: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 78 100">{inner}</svg>"#
        )
    }

    fn drawable(svg: &str) -> bool {
        is_drawable(&without_dashes(svg.as_bytes()), |_| 0)
    }

    /// `levels` of groups, each holding ten of the one before.
    fn nested(levels: usize, part: impl Fn(usize) -> String, group: &str) -> String {
        let mut defs = format!(r#"<{group} id="g0"><rect width="9" height="9"/></{group}>"#);
        for level in 1..=levels {
            defs += &format!(r#"<{group} id="g{level}">{}</{group}>"#, part(level - 1).repeat(10));
        }
        svg(&format!("<defs>{defs}</defs>{}", part(levels)))
    }

    #[test]
    fn shapes_may_be_reused_but_not_without_end() {
        let glyphs = r##"<use xlink:href="#a" x="9"/>"##.repeat(5000);
        assert!(drawable(&svg(&format!(r#"<defs><path id="a" d="M0 0L9 9z"/></defs>{glyphs}"#))));
        for part in [
            |i| format!(r##"<use xlink:href="#g{i}"/>"##),
            |i| format!(r##"<use href="#g{i}"/>"##),
            |i| format!(r##"<use href="&#35;g{i}"/>"##),
            |i| format!(r##"<g style="clip-path: url( '#g{i}' )"/>"##),
        ] {
            assert!(drawable(&nested(3, part, "g")));
            assert!(!drawable(&nested(6, part, "g")));
            assert!(!drawable(&nested(60, part, "g")));
        }
        let clip = |i| format!(r##"<rect width="9" height="9" clip-path="url(#g{i})"/>"##);
        assert!(drawable(&nested(1, clip, "clipPath")) && !drawable(&nested(6, clip, "clipPath")));
        assert!(!drawable(&svg(r##"<g id="a"><use href="#a"/></g>"##)));
        // A comment's elements aren't there; an id given twice counts twice.
        assert!(!drawable(&nested(6, |i| format!(r##"<use href="#g{i}"/><!-- <g id="g{i}"/> -->"##), "g")));
        let twice = nested(6, |i| format!(r##"<use href="#g{i}"/>"##), "g").replace("</defs>", r#"<g id="g3"/></defs>"#);
        assert!(!drawable(&twice));
    }

    #[test]
    fn elements_may_not_nest_too_deep() {
        let deep = |n: usize| svg(&format!("{}{}", "<g>".repeat(n), "</g>".repeat(n)));
        assert!(drawable(&deep(100)) && !drawable(&deep(300)) && !drawable(&deep(200_000)));
        // A long chain of uses, which the depth alone doesn't show.
        let chain: String = (1..100_000).map(|i| format!(r##"<g id="c{}"><use href="#c{i}"/></g>"##, i - 1)).collect();
        assert!(!drawable(&svg(&chain)));
    }

    #[test]
    fn long_paths_cost_more_than_their_length() {
        let path = |n: usize| format!(r#"<path d="M0 0{}"/>"#, "L9 9".repeat(n));
        assert!(drawable(&svg(&path(40_000))) && !drawable(&svg(&path(100_000))));
        assert!(drawable(&svg(&path(1000).repeat(400))));
        assert!(!drawable(&svg(&path(100_000).replace("path d", "polygon points"))));
    }

    #[test]
    fn dashes_become_solid() {
        let dashed = svg(r#"<path stroke-dasharray="1 1" d="M0 0L9 9"/><path style="stroke-dasharray:1" d="M0 0L9 9"/>"#);
        let solid = without_dashes(dashed.as_bytes());
        assert_eq!(solid.len(), dashed.len());
        assert!(!String::from_utf8(solid).unwrap().contains("stroke-dash"));
        assert!(drawable(&dashed) && !is_drawable(dashed.as_bytes(), |_| 0));
        assert_eq!(without_dashes(b"s stroke-dash"), b"s stroke-dash");
    }

    #[test]
    fn embedded_images_count_by_their_pixels() {
        let image = |href: &str| svg(&format!(r#"<image width="9" height="9" xlink:href="{href}"/>"#));
        let with = |href: &str, pixels| {
            is_drawable(image(href).as_bytes(), |bytes| {
                assert_eq!(bytes, b"hello");
                pixels
            })
        };
        assert!(with("data:image/png;base64,aGVsbG8=", 100_000_000));
        assert!(with("data:image/png;base64,aGVs&#xA;bG8", 0));
        assert!(!with("data:image/png;base64,aGVsbG8=", 1_000_000_000));
        assert!(!drawable(&image("data:image/svg+xml,%3Csvg/%3E")));
        assert!(drawable(&image("pictures/a.png")));
    }

    #[test]
    fn what_direct2d_cannot_draw() {
        assert!(drawable(&svg("<rect width='9' height='9'/>")));
        for name in MISSING {
            assert!(!drawable(&svg(&format!("<defs><{name}/></defs>"))));
        }
        assert!(!drawable("<html/>") && !drawable("") && !drawable("not xml") && !drawable(&svg("<g>")));
        assert!(!drawable(r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:style/></s:svg>"#));
    }
}
