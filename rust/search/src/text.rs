//! What a search looks through: the manifest's title, description, authors and
//! keywords, then each Markdown document. The archive's own README.md and
//! AGENTS.md, which explain the format, would make every archive match the
//! same words, so they're left out.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};

use mdzip_core::{MdzArchive, is_support_file};
use serde_json::Value;

use crate::archive_stream::manifest_fits;

/// A larger file is found by its name only.
pub const MAX_MDZ_BYTES: u64 = 128 * 1024 * 1024;
/// A longer document is left out. The preview's limit for a Markdown file.
const MAX_DOCUMENT: u64 = 16 * 1024 * 1024;
/// Once the documents have given this much, the rest are left out.
const MAX_TOTAL: usize = 64 * 1024 * 1024;
/// An archive with a longer manifest is refused.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// Windows stops reading at four characters for each byte of the file, its
/// `MaxGrowFactor`. Text that compresses well has more; this stays below it.
const CHARS_PER_10_BYTES: usize = 38;
/// Remembering more words than this would take too much memory.
const MAX_WORDS: usize = 1_000_000;

pub struct Source {
    archive: MdzArchive,
    documents: Vec<String>,
}

impl Source {
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if !manifest_fits(&bytes, MAX_MANIFEST) {
            return Err("manifest.json is too large".to_owned());
        }
        let archive = MdzArchive::open(bytes).map_err(|e| e.message().to_owned())?;
        let documents = archive.documents().into_iter().filter(|p| !is_support_file(p)).map(str::to_owned).collect();
        Ok(Source { archive, documents })
    }

    pub fn parts(&self) -> Parts {
        let size = |path: &String| self.archive.entry_info(path).map_or(0, |e| e.size as usize);
        let text: usize = self.documents.iter().map(size).sum();
        let room = self.archive.as_bytes().len() / 10 * CHARS_PER_10_BYTES;
        Parts { next: 0, given: 0, squeeze: (text > room).then(|| Squeeze::new(room)) }
    }
}

/// Where a reading of a [`Source`] has got to.
#[derive(Default)]
pub struct Parts {
    next: usize,
    given: usize,
    squeeze: Option<Squeeze>,
}

impl Parts {
    /// The next part that has any text.
    pub fn next(&mut self, source: &Source) -> Option<String> {
        loop {
            let at = self.next;
            if at > source.documents.len() || self.given >= MAX_TOTAL {
                return None;
            }
            self.next += 1;
            let text = match at {
                0 => source.archive.manifest().map(|m| about(|name| m.get(name))),
                _ => document(&source.archive, &source.documents[at - 1]),
            };
            let text = match &mut self.squeeze {
                Some(squeeze) => text.map(|t| squeeze.fit(t)),
                None => text,
            };
            if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
                self.given += text.len();
                return Some(text);
            }
        }
    }
}

/// Fits an archive's text into the room Windows has for it: three quarters of
/// it whole, and from then on only words that haven't come up before. Every
/// word can then be found, though not a phrase near the end.
struct Squeeze {
    whole: usize,
    rest: usize,
    seen: HashSet<u64>,
    hasher: RandomState,
}

impl Squeeze {
    fn new(room: usize) -> Self {
        let whole = room / 4 * 3;
        Squeeze { whole, rest: room - whole, seen: HashSet::new(), hasher: RandomState::new() }
    }

    fn fit(&mut self, text: String) -> String {
        let end = self.whole_until(&text);
        let mut out = text[..end].to_owned();
        for word in words(&text[..end]) {
            self.is_new(word);
        }
        for word in words(&text[end..]) {
            let length = word.encode_utf16().count() + 1;
            if length <= self.rest && self.is_new(word) {
                self.rest -= length;
                out.push(' ');
                out.push_str(word);
            }
        }
        out
    }

    /// How much of `text` goes whole, ending between two words.
    fn whole_until(&mut self, text: &str) -> usize {
        let mut used = 0;
        let mut end = 0;
        for (at, c) in text.char_indices() {
            used += c.len_utf16();
            if used > self.whole {
                self.whole = 0;
                return end;
            }
            if c.is_whitespace() {
                end = at;
            }
        }
        self.whole -= used;
        text.len()
    }

    fn is_new(&mut self, word: &str) -> bool {
        let hash = self.hasher.hash_one(word.to_lowercase());
        if self.seen.len() >= MAX_WORDS { !self.seen.contains(&hash) } else { self.seen.insert(hash) }
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty())
}

fn about<'a>(field: impl Fn(&str) -> Option<&'a Value>) -> String {
    let mut lines = Vec::new();
    for name in ["title", "description", "author", "authors", "keywords"] {
        if let Some(value) = field(name) {
            strings(value, 0, &mut lines);
        }
    }
    searchable(&lines.join("\n"))
}

/// A string, an author's name, or a list of either.
fn strings<'a>(value: &'a Value, depth: u8, lines: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => lines.push(text),
        Value::Object(author) => lines.extend(author.get("name").and_then(Value::as_str)),
        Value::Array(values) if depth == 0 => values.iter().for_each(|v| strings(v, 1, lines)),
        _ => {}
    }
}

fn document(archive: &MdzArchive, path: &str) -> Option<String> {
    if archive.entry_info(path)?.size > MAX_DOCUMENT {
        return None;
    }
    // A damaged document doesn't keep the others from being found.
    let bytes = archive.read_bytes(path).ok()?;
    let text = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Some(searchable(&text))
}

/// Markdown as Windows can split into words: it takes `_lighthouse_` as one
/// word, underscores included, and an image kept in the text (`data:`) as
/// thousands of letters that mean nothing.
fn searchable(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    let mut previous = ' ';
    while let Some(c) = rest.chars().next() {
        if c == 'd' && !previous.is_alphanumeric() {
            if let Some(end) = data_uri(rest) {
                out.push(' ');
                previous = ' ';
                rest = &rest[end..];
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        let keep = match c {
            '_' => previous.is_alphanumeric() && rest.starts_with(char::is_alphanumeric),
            '\n' | '\r' | '\t' => true,
            '\u{feff}' => false,
            _ => !c.is_control(),
        };
        out.push(if keep { c } else { ' ' });
        previous = c;
    }
    out
}

/// The length of the base64 `data:` address that `text` starts with.
fn data_uri(text: &str) -> Option<usize> {
    const MAX_TYPE: usize = 100;
    const MARK: &[u8] = b";base64,";
    let bytes = text.as_bytes();
    if !bytes.starts_with(b"data:") {
        return None;
    }
    let head = &bytes[..bytes.len().min(MAX_TYPE)];
    let start = head.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    if head[..start].iter().any(u8::is_ascii_whitespace) {
        return None;
    }
    let data = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'%' | b'-' | b'_');
    Some(start + bytes[start..].iter().take_while(|b| data(b)).count())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::test_zip;
    use mdzip_core::Mode;
    use serde_json::json;

    pub fn parts_of(entries: &[(&str, &str)], manifest: Option<Value>) -> Vec<String> {
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, c)| (*n, c.as_bytes())).collect();
        let source = Source::open(test_zip::build(&entries, manifest)).unwrap();
        let mut parts = source.parts();
        std::iter::from_fn(|| parts.next(&source)).collect()
    }

    #[test]
    fn every_document_is_read_not_only_the_first() {
        let parts = parts_of(&[("index.md", "# One"), ("deep/er/two.markdown", "Two"), ("a.txt", "no"), ("p.png", "no")], None);
        assert_eq!(parts, ["Two", "# One"]);
    }

    #[test]
    fn a_folder_of_documents_with_no_first_one_is_read() {
        assert_eq!(parts_of(&[("a.md", "A"), ("b.md", "B")], None), ["A", "B"]);
    }

    #[test]
    fn the_manifests_words_come_first() {
        let manifest = json!({ "title": "Tide tables", "description": "For the bay", "author": { "name": "Ada", "email": "x@y" },
            "keywords": ["sea", "moon", 3], "mode": "project" });
        assert_eq!(parts_of(&[("index.md", "# One")], Some(manifest)), ["Tide tables\nFor the bay\nAda\nsea\nmoon", "# One"]);
    }

    #[test]
    fn files_about_the_format_are_left_out() {
        let parts = parts_of(&[("index.md", "# One"), ("README.md", "zip"), ("AGENTS.md", "zip"), ("docs/README.md", "Mine")], None);
        assert_eq!(parts, ["Mine", "# One"]);
    }

    #[test]
    fn empty_documents_are_passed_over() {
        assert_eq!(parts_of(&[("a.md", ""), ("b.md", " \r\n"), ("index.md", "x")], None), ["x"]);
        assert!(parts_of(&[("index.md", "")], None).is_empty());
    }

    #[test]
    fn line_endings_and_other_scripts_stay() {
        assert_eq!(parts_of(&[("index.md", "\u{feff}a\r\nb\nПривет 灯台 😀")], None), [" a\r\nb\nПривет 灯台 😀"]);
    }

    #[test]
    fn a_document_that_isnt_utf8_still_gives_its_words() {
        let source = Source::open(test_zip::build(&[("index.md", b"caf\xe9 lighthouse")], None)).unwrap();
        assert_eq!(source.parts().next(&source).unwrap(), "caf\u{fffd} lighthouse");
    }

    #[test]
    fn a_damaged_document_doesnt_hide_the_others() {
        let mut zip = test_zip::build(&[("a.md", b"damaged"), ("index.md", b"whole")], None);
        let at = zip.windows(7).position(|w| w == b"damaged").unwrap();
        zip[at] = b'D';
        let source = Source::open(zip).unwrap();
        let mut parts = source.parts();
        assert_eq!(parts.next(&source).as_deref(), Some("whole"));
        assert_eq!(parts.next(&source), None);
    }

    #[test]
    fn what_isnt_a_readable_archive_is_refused() {
        assert!(Source::open(b"not a zip".to_vec()).is_err());
        assert!(Source::open(Vec::new()).is_err());
        assert!(Source::open(test_zip::build(&[("../x.md", b"x")], None)).is_err());
        let long = json!({ "title": "x".repeat(MAX_MANIFEST as usize) });
        assert!(Source::open(test_zip::build(&[("index.md", b"x")], Some(long))).is_err());
    }

    #[test]
    fn a_document_over_the_limit_is_left_out() {
        let long = vec![b'a'; MAX_DOCUMENT as usize + 1];
        let source = Source::open(test_zip::build(&[("a.md", &long), ("b.md", b"short")], None)).unwrap();
        assert_eq!(source.archive.mode(), Mode::Document);
        assert_eq!(source.parts().next(&source).as_deref(), Some("short"));
    }

    #[test]
    fn text_past_what_windows_takes_gives_each_new_word_once() {
        let mut squeeze = Squeeze::new(40);
        assert_eq!(squeeze.fit("tide gull ".repeat(2)), "tide gull tide gull ");
        assert_eq!(squeeze.fit("sail tide mast, Tide mast зима".into()), "sail tide mast зима");
        assert_eq!(squeeze.fit("tide gull".into()), "");
        // No room for it.
        assert_eq!(squeeze.fit("lighthouse".into()), "");
    }

    #[test]
    fn only_an_archive_with_too_much_text_is_squeezed() {
        // Stored, not compressed, so its text is no longer than the file.
        let stored = Source::open(test_zip::build(&[("index.md", "tide ".repeat(500).as_bytes())], None)).unwrap();
        assert!(stored.parts().squeeze.is_none());
    }

    #[test]
    fn marks_that_hide_a_word_go() {
        assert_eq!(searchable("_light_ __house__ snake_case a_"), " light    house   snake_case a ");
        assert_eq!(searchable("a\0b"), "a b");
    }

    #[test]
    fn pictures_in_the_text_go() {
        assert_eq!(searchable("![sea](data:image/png;base64,iVBOR+/=) after"), "![sea]( ) after");
        assert_eq!(searchable("metadata: x; data: y;base64,z"), "metadata: x; data: y;base64,z");
        assert_eq!(searchable("data:"), "data:");
        // The limit on how far to look for the mark can fall inside a letter.
        assert_eq!(searchable(&format!("data:{}", "é".repeat(80))), format!("data:{}", "é".repeat(80)));
    }
}
