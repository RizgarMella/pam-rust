//! XML reading and writing helpers.
//!
//! Reading streams elements of a given tag from (optionally gzipped) files.
//! Writing uses a fixed layout (two space indents, attributes in the order given), so that
//! files can be compared line by line.
use crate::error::{PamError, Result};
use crate::variables::DEFAULT_GZIP_COMPRESSION;
use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use indexmap::IndexMap;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;

/// A parsed XML element (namespaces stripped).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Element {
    /// Element name, without any namespace prefix.
    pub name: String,
    /// Attributes in document order.
    pub attributes: IndexMap<String, String>,
    /// Text before the first child (blank text is dropped).
    pub text: Option<String>,
    /// Child elements in document order.
    pub children: Vec<Element>,
}

impl Element {
    /// An element with no attributes or children.
    pub fn new(name: &str) -> Element {
        Element { name: name.to_string(), ..Default::default() }
    }
    /// An element with the given attributes.
    pub fn with_attrs(name: &str, attrs: &[(&str, &str)]) -> Element {
        let mut e = Element::new(name);
        for (k, v) in attrs {
            e.attributes.insert(k.to_string(), v.to_string());
        }
        e
    }
    /// An attribute by name.
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).map(|s| s.as_str())
    }
    /// Set an attribute.
    pub fn set(&mut self, key: &str, value: &str) {
        self.attributes.insert(key.to_string(), value.to_string());
    }
    /// The first child with the given name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
    /// All children with the given name.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
    /// Add a child and return it.
    pub fn push(&mut self, child: Element) -> &mut Element {
        self.children.push(child);
        self.children.last_mut().unwrap()
    }

    /// Serialise as lxml does with `pretty_print=True` (two space indent).
    pub fn to_pretty_string(&self) -> String {
        let mut out = String::new();
        self.write_pretty(&mut out, 0);
        out
    }

    fn write_open(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attributes {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            out.push_str(&escape_attr(v));
            out.push('"');
        }
    }

    fn write_pretty(&self, out: &mut String, depth: usize) {
        let indent = "  ".repeat(depth);
        out.push_str(&indent);
        self.write_open(out);
        if self.children.is_empty() {
            match &self.text {
                Some(t) => {
                    out.push('>');
                    out.push_str(&escape_text(t));
                    out.push_str("</");
                    out.push_str(&self.name);
                    out.push_str(">\n");
                }
                None => out.push_str("/>\n"),
            }
        } else if self.text.is_some() {
            // mixed content is not indented
            out.push('>');
            self.write_inner_compact(out);
            out.push_str("</");
            out.push_str(&self.name);
            out.push_str(">\n");
        } else {
            out.push_str(">\n");
            for c in &self.children {
                c.write_pretty(out, depth + 1);
            }
            out.push_str(&indent);
            out.push_str("</");
            out.push_str(&self.name);
            out.push_str(">\n");
        }
    }

    fn write_inner_compact(&self, out: &mut String) {
        if let Some(t) = &self.text {
            out.push_str(&escape_text(t));
        }
        for c in &self.children {
            c.write_compact(out);
        }
    }

    /// Write the element and its children on one line, with no added white space.
    pub fn write_compact(&self, out: &mut String) {
        self.write_open(out);
        if self.children.is_empty() && self.text.is_none() {
            out.push_str("/>");
        } else {
            out.push('>');
            self.write_inner_compact(out);
            out.push_str("</");
            out.push_str(&self.name);
            out.push('>');
        }
    }
}

/// Escape text for use between tags, as lxml does.
pub fn escape_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\r' => o.push_str("&#13;"),
            _ => o.push(c),
        }
    }
    o
}

/// Escape text for use as an attribute value, as lxml does.
pub fn escape_attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\n' => o.push_str("&#10;"),
            '\r' => o.push_str("&#13;"),
            '\t' => o.push_str("&#9;"),
            _ => o.push(c),
        }
    }
    o
}

/// True if the path names a gzip file (`.gz`).
pub fn is_gzip_path(path: &str) -> bool {
    let suffix = Path::new(path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    suffix == "gz" || suffix == "gzip"
}

/// True if the path names an xml file, gzipped or not.
pub fn is_xml_path(path: &str) -> bool {
    Path::new(path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase() == "xml"
}

/// Open a file for reading, transparently unzipping gzip content.
pub fn open_maybe_gzip(path: &str) -> Result<Box<dyn BufRead>> {
    let mut f = File::open(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
    let mut magic = [0u8; 2];
    let n = f.read(&mut magic)?;
    let f = File::open(path)?;
    if n == 2 && magic == [0x1f, 0x8b] {
        Ok(Box::new(BufReader::new(MultiGzDecoder::new(f))))
    } else {
        Ok(Box::new(BufReader::new(f)))
    }
}

fn local(name: &str) -> String {
    let s = name;
    match s.rsplit_once(':') {
        Some((_, l)) => l.to_string(),
        None => s.to_string(),
    }
}

fn resolve_ref(name: &str) -> String {
    match name {
        "amp" => "&".into(),
        "lt" => "<".into(),
        "gt" => ">".into(),
        "quot" => "\"".into(),
        "apos" => "'".into(),
        _ => {
            if let Some(num) = name.strip_prefix('#') {
                let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    num.parse::<u32>().ok()
                };
                if let Some(c) = code.and_then(char::from_u32) {
                    return c.to_string();
                }
            }
            format!("&{name};")
        }
    }
}

struct Building {
    elem: Element,
    text: String,
    seen_child: bool,
}

impl Building {
    fn new(elem: Element) -> Self {
        Building { elem, text: String::new(), seen_child: false }
    }
}

/// An element, with its attributes, from its opening tag. Namespace
/// prefixes and declarations are dropped.
#[allow(deprecated)]
fn element_from_start(e: &quick_xml::events::BytesStart) -> Result<Element> {
    let mut elem = Element::new(&local(e.name().as_ref()));
    for a in e.attributes() {
        let a = a.map_err(|e| PamError::Xml(e.to_string()))?;
        let key = a.key.as_ref().to_string();
        if key == "xmlns" || key.starts_with("xmlns:") {
            continue;
        }
        let key = match key.rsplit_once(':') {
            Some((_, l)) => l.to_string(),
            None => key,
        };
        let value = a.unescape_value().map_err(|e| PamError::Xml(e.to_string()))?.to_string();
        elem.attributes.insert(key, value);
    }
    Ok(elem)
}

/// Finish an element: hand it to `f` if it has the wanted tag, then attach
/// it to its parent (if a parent is being built).
fn close_element<F: FnMut(&Element) -> Result<()>>(
    stack: &mut [Building],
    mut done: Building,
    tag: &str,
    f: &mut F,
) -> Result<()> {
    if !done.text.trim().is_empty() {
        done.elem.text = Some(std::mem::take(&mut done.text));
    }
    if done.elem.name == tag {
        f(&done.elem)?;
        // matched elements nested in other matches are still attached
    }
    if let Some(parent) = stack.last_mut() {
        parent.elem.children.push(done.elem);
        parent.seen_child = true;
    }
    Ok(())
}

/// Add text to the innermost open element. Only text before an element's
/// first child is kept.
fn append_text(stack: &mut [Building], text: &str) {
    if let Some(top) = stack.last_mut()
        && !top.seen_child
    {
        top.text.push_str(text);
    }
}

/// Stream all elements with the given (local) tag name, calling `f` for each.
///
/// Only the element being built is held in memory, so a file of any size can
/// be read. A file that ends with elements still open, or that has no xml in
/// it at all, is an error.
pub fn for_each_element<F>(path: &str, tag: &str, f: F) -> Result<()>
where
    F: FnMut(&Element) -> Result<()>,
{
    for_each_element_in(open_maybe_gzip(path)?, path, tag, f)
}

/// As [`for_each_element`], reading xml from anything. `path` is only used
/// to name the source in error messages.
pub fn for_each_element_in<R, F>(input: R, path: &str, tag: &str, mut f: F) -> Result<()>
where
    R: BufRead,
    F: FnMut(&Element) -> Result<()>,
{
    let mut reader = Reader::from_reader(input);
    let mut buf = Vec::new();
    // the wanted element being built, and its open descendants
    let mut stack: Vec<Building> = Vec::new();
    // open elements, to notice a file that stops part way through
    let mut depth = 0usize;
    let mut any = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Err(e) => return Err(PamError::Xml(format!("{path}: {e}"))),
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                depth += 1;
                any = true;
                let elem = element_from_start(&e)?;
                // only build trees from the target tag downwards
                if !stack.is_empty() || elem.name == tag {
                    stack.push(Building::new(elem));
                }
            }
            Ok(Event::Empty(e)) => {
                any = true;
                let elem = element_from_start(&e)?;
                if !stack.is_empty() || elem.name == tag {
                    close_element(&mut stack, Building::new(elem), tag, &mut f)?;
                }
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
                if let Some(done) = stack.pop() {
                    close_element(&mut stack, done, tag, &mut f)?;
                }
            }
            Ok(Event::Text(t)) => append_text(&mut stack, &t),
            Ok(Event::CData(t)) => append_text(&mut stack, &t),
            Ok(Event::GeneralRef(r)) => append_text(&mut stack, &resolve_ref(&r)),
            Ok(_) => {}
        }
        buf.clear();
    }
    if depth != 0 {
        return Err(PamError::Xml(format!(
            "{path}: unexpected end of file ({depth} element{} not closed); the file may be incomplete",
            if depth == 1 { "" } else { "s" }
        )));
    }
    if !any {
        return Err(PamError::Xml(format!("{path}: no xml content found")));
    }
    Ok(())
}

/// Collect all elements with the given tag.
pub fn get_elems(path: &str, tag: &str) -> Result<Vec<Element>> {
    let mut out = Vec::new();
    for_each_element(path, tag, |e| {
        out.push(e.clone());
        Ok(())
    })?;
    Ok(out)
}

/// MATSim CRS attribute element, as expected by `ProjectionUtils.getCRS`.
pub fn create_crs_attribute(crs: &str) -> Element {
    let mut attributes = Element::new("attributes");
    let mut a =
        Element::with_attrs("attribute", &[("class", "java.lang.String"), ("name", "coordinateReferenceSystem")]);
    a.text = Some(crs.to_string());
    attributes.push(a);
    attributes
}

/// Low level XML writer (optionally gzipped, by file extension).
pub struct XmlWriter {
    out: Option<Output>,
    /// Where the finished file goes.
    path: std::path::PathBuf,
    /// Where it is written until it is finished.
    partial: std::path::PathBuf,
}

enum Output {
    Plain(BufWriter<File>),
    Gzip(GzEncoder<BufWriter<File>>),
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Output::Plain(w) => w.write(buf),
            Output::Gzip(w) => w.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Output::Plain(w) => w.flush(),
            Output::Gzip(w) => w.flush(),
        }
    }
}

/// The file is written under a temporary name beside its destination and
/// moved into place by [`XmlWriter::finish`]. An output that is not finished
/// (an error part way, say) is removed rather than left looking complete,
/// and an input can safely be overwritten by its own output.
impl Drop for XmlWriter {
    fn drop(&mut self) {
        if self.out.take().is_some() {
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

impl XmlWriter {
    /// Start writing a file (gzipped if the name ends `.gz`), creating its folder if needed.
    pub fn create(path: &str) -> Result<XmlWriter> {
        let target = Path::new(path);
        if let Some(dir) = target.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| PamError::Io(format!("{path}: not a file path")))?;
        let partial = target.with_file_name(format!(".{name}.partial-{}", std::process::id()));
        let f = File::create(&partial).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let out = if is_gzip_path(path) {
            Output::Gzip(GzEncoder::new(BufWriter::new(f), Compression::new(DEFAULT_GZIP_COMPRESSION)))
        } else {
            Output::Plain(BufWriter::new(f))
        };
        Ok(XmlWriter { out: Some(out), path: target.to_path_buf(), partial })
    }
    /// Write text as it is.
    pub fn raw(&mut self, s: &str) -> Result<()> {
        match self.out.as_mut() {
            Some(out) => Ok(out.write_all(s.as_bytes())?),
            None => Err(PamError::Io("xml output is already finished".into())),
        }
    }
    /// Write the xml declaration.
    pub fn declaration(&mut self) -> Result<()> {
        self.raw("<?xml version='1.0' encoding='utf-8'?>\n")
    }
    /// Write a comment.
    pub fn comment(&mut self, text: &str) -> Result<()> {
        self.raw(&format!("<!--{text}-->\n"))
    }
    fn open(&mut self, name: &str, attrs: &[(&str, &str)], close: &str) -> Result<()> {
        let mut s = format!("<{name}");
        for (k, v) in attrs {
            s.push_str(&format!(" {k}=\"{}\"", escape_attr(v)));
        }
        s.push_str(close);
        self.raw(&s)
    }
    /// Open an element.
    pub fn start(&mut self, name: &str, attrs: &[(&str, &str)]) -> Result<()> {
        self.open(name, attrs, ">")
    }
    /// Write an element with no content.
    pub fn empty(&mut self, name: &str, attrs: &[(&str, &str)]) -> Result<()> {
        self.open(name, attrs, "/>")
    }
    /// Write an element containing only text.
    pub fn text_element(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) -> Result<()> {
        self.open(name, attrs, ">")?;
        self.raw(&format!("{}</{name}>", escape_text(text)))
    }
    /// Close an element.
    pub fn end(&mut self, name: &str) -> Result<()> {
        self.raw(&format!("</{name}>"))
    }
    /// Write an element tree pretty printed, followed by a newline.
    pub fn element_pretty(&mut self, e: &Element) -> Result<()> {
        self.raw(&e.to_pretty_string())
    }
    /// Complete the file and move it into place.
    pub fn finish(mut self) -> Result<()> {
        let Some(out) = self.out.take() else { return Ok(()) };
        let written = match out {
            Output::Plain(mut w) => w.flush(),
            // finishing writes the gzip trailer; a failure here is a failed output
            Output::Gzip(w) => w.finish().and_then(|mut inner| inner.flush()),
        };
        let moved = written.and_then(|_| std::fs::rename(&self.partial, &self.path));
        if let Err(e) = moved {
            let _ = std::fs::remove_file(&self.partial);
            return Err(PamError::Io(format!("{}: {e}", self.path.display())));
        }
        Ok(())
    }
}

/// Cuts a MATSim plans stream into the text of its `<person>` elements, so
/// that they can be parsed on several threads.
///
/// Finding where a person ends needs no parsing: outside comments and CDATA
/// sections, the text `</person>` can only be that end tag. Everything that
/// is not inside a person (the declaration, the `<population>` tags) is kept
/// aside and checked at the end, so that a file cut short or malformed
/// around its people is still reported.
pub struct PersonBlocks {
    input: Box<dyn BufRead>,
    path: String,
    /// Bytes read and not yet dealt with.
    pending: Vec<u8>,
    /// Everything outside the person elements.
    skeleton: Vec<u8>,
    /// Number of person elements handed out.
    pub persons: usize,
    done: bool,
}

/// The most text outside person elements that is kept for the final check.
const SKELETON_LIMIT: usize = 4 * 1024 * 1024;

impl PersonBlocks {
    /// Start reading a plans file (gzipped or not).
    pub fn open(path: &str) -> Result<PersonBlocks> {
        Ok(PersonBlocks {
            input: open_maybe_gzip(path)?,
            path: path.to_string(),
            pending: Vec::new(),
            skeleton: Vec::new(),
            persons: 0,
            done: false,
        })
    }

    /// Read more of the file. False at its end.
    fn fill(&mut self) -> Result<bool> {
        let chunk = self.input.fill_buf().map_err(|e| PamError::Io(format!("{}: {e}", self.path)))?;
        if chunk.is_empty() {
            return Ok(false);
        }
        let n = chunk.len();
        self.pending.extend_from_slice(chunk);
        self.input.consume(n);
        Ok(true)
    }

    /// The next whole person elements, about `target` bytes of them, as one
    /// piece of text. `None` when there are no more.
    pub fn next_batch(&mut self, target: usize) -> Result<Option<Vec<u8>>> {
        let mut batch: Vec<u8> = Vec::new();
        while !self.done && batch.len() < target {
            match scan(&self.pending) {
                Scan::Person { start, end } => {
                    keep_outside(&mut self.skeleton, &self.pending[..start]);
                    batch.extend_from_slice(&self.pending[start..end]);
                    batch.push(b'\n');
                    self.pending.drain(..end);
                    self.persons += 1;
                }
                Scan::NeedMore { settled, .. } => {
                    // text before `settled` is known to be outside any person
                    keep_outside(&mut self.skeleton, &self.pending[..settled]);
                    self.pending.drain(..settled);
                    if self.skeleton.len() > SKELETON_LIMIT {
                        return Err(PamError::Xml(format!(
                            "{}: too much content outside person elements for a plans file",
                            self.path
                        )));
                    }
                    if !self.fill()? {
                        self.done = true;
                    }
                }
            }
        }
        Ok(if batch.is_empty() { None } else { Some(batch) })
    }

    /// Check what was left around the people, once every batch has been
    /// taken: the file must not stop inside a person, and its other
    /// elements must be closed.
    pub fn finish(mut self) -> Result<()> {
        let path = self.path.clone();
        let cut_short = matches!(scan(&self.pending), Scan::NeedMore { inside: true, .. });
        self.skeleton.append(&mut self.pending);
        if cut_short {
            return Err(PamError::Xml(format!(
                "{path}: unexpected end of file (1 element not closed); the file may be incomplete"
            )));
        }
        let had_people = self.persons > 0;
        match for_each_element_in(&self.skeleton[..], &path, "person", |_| Ok(())) {
            // the people themselves were the content
            Err(PamError::Xml(m)) if had_people && m.ends_with("no xml content found") => Ok(()),
            other => other,
        }
    }
}

/// Keep text found outside the person elements for the final check. The
/// white space between people is not kept: there is some for every person,
/// and it says nothing about whether the file is well formed.
fn keep_outside(skeleton: &mut Vec<u8>, bytes: &[u8]) {
    if !bytes.iter().all(|b| b.is_ascii_whitespace()) {
        skeleton.extend_from_slice(bytes);
    }
}

enum Scan {
    /// A whole person element at these bytes.
    Person { start: usize, end: usize },
    /// No whole person yet. Bytes before `settled` are outside any person;
    /// `inside` says whether a person has started after them.
    NeedMore { settled: usize, inside: bool },
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// True if the `<person` at `i` is the whole tag name (not `<personal`).
fn is_person_tag(bytes: &[u8], i: usize) -> bool {
    matches!(bytes.get(i + 7), Some(b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/'))
}

/// The `>` that ends the tag starting at `from`, allowing for `>` inside
/// quoted attribute values.
fn tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut quote = 0u8;
    for (j, &b) in bytes.iter().enumerate().skip(from) {
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return Some(j);
        }
    }
    None
}

/// Find the first whole person element in `bytes`.
fn scan(bytes: &[u8]) -> Scan {
    let mut i = 0;
    let mut start: Option<usize> = None;
    // A person inside a person is not valid MATSim, but the element must
    // still be cut where it really ends, so that it is read (or refused)
    // exactly as it is when read whole.
    let mut nested = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        // comments and CDATA can hold anything, including text that looks like tags
        let skip = if rest.starts_with(b"<!--") {
            Some(&b"-->"[..])
        } else if rest.starts_with(b"<![CDATA[") {
            Some(&b"]]>"[..])
        } else {
            None
        };
        if let Some(close) = skip {
            match find(rest, close) {
                Some(n) => {
                    i += n + close.len();
                    continue;
                }
                None => break,
            }
        }
        if let Some(s) = start
            && rest.starts_with(b"</person>")
        {
            if nested == 0 {
                return Scan::Person { start: s, end: i + 9 };
            }
            nested -= 1;
            i += 9;
            continue;
        }
        if rest.len() < 10 {
            // too little to tell what this tag is
            break;
        }
        if rest.starts_with(b"<person") && is_person_tag(bytes, i) {
            let Some(j) = tag_end(bytes, i + 7) else { break };
            // an empty element (`<person ... />`) is whole already
            let empty = bytes[j - 1] == b'/';
            match start {
                None if empty => return Scan::Person { start: i, end: j + 1 },
                None => start = Some(i),
                Some(_) if !empty => nested += 1,
                Some(_) => {}
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    Scan::NeedMore { settled: start.unwrap_or(i), inside: start.is_some() }
}

#[cfg(test)]
mod person_block_tests {
    use super::*;

    fn blocks_of(text: &str) -> (Vec<String>, Result<()>, usize) {
        let path = std::env::temp_dir().join(format!("pam-blocks-{}-{}.xml", std::process::id(), text.len()));
        std::fs::write(&path, text).unwrap();
        let mut blocks = PersonBlocks::open(&path.to_string_lossy()).unwrap();
        let mut found = Vec::new();
        // a tiny target, so that every person is its own batch
        while let Some(batch) = blocks.next_batch(1).unwrap() {
            found.push(String::from_utf8(batch).unwrap().trim().to_string());
        }
        let kept = blocks.skeleton.len();
        let finished = blocks.finish();
        let _ = std::fs::remove_file(path);
        (found, finished, kept)
    }

    #[test]
    fn people_are_cut_out_whole() {
        let text = "<?xml version=\"1.0\"?>\n<population>\n<person id=\"a\"><plan/></person>\n\
                    <!-- not a person: </person> <person id=\"x\"> -->\n\
                    <person id=\"b\"><![CDATA[</person>]]><plan selected=\"yes\"/></person>\n\
                    <person id=\"c\" note=\"a > b\"/>\n<personal id=\"d\"/>\n</population>\n";
        let (found, finished, _) = blocks_of(text);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].starts_with("<person id=\"a\"") && found[0].ends_with("</person>"));
        assert!(found[1].contains("CDATA") && found[1].ends_with("</person>"));
        assert_eq!(found[2], "<person id=\"c\" note=\"a > b\"/>");
        finished.unwrap();
    }

    #[test]
    fn a_file_cut_short_is_refused() {
        let (found, finished, _) =
            blocks_of("<population>\n<person id=\"a\"><plan/></person>\n<person id=\"b\"><plan>");
        assert_eq!(found.len(), 1);
        assert!(finished.is_err());
        let (_, finished, _) = blocks_of("<population>\n<person id=\"a\"><plan/></person>\n");
        assert!(finished.is_err(), "the population element is not closed");
    }

    /// What is kept from outside the people must not grow with their number
    /// (a nine million person file once failed because it did).
    #[test]
    fn nothing_is_kept_for_each_person() {
        let mut text = String::from("<population>\n");
        for i in 0..20_000 {
            text.push_str(&format!("\t<person id=\"{i}\"><plan/></person>\n\n"));
        }
        text.push_str("</population>\n");
        let (found, finished, kept) = blocks_of(&text);
        assert_eq!(found.len(), 20_000);
        assert!(kept < 100, "{kept} bytes kept from outside the people");
        finished.unwrap();
    }

    /// A file that stops at the last byte of a person's end tag has a whole
    /// last person, the same as one read element by element.
    #[test]
    fn a_person_ending_the_file_is_whole() {
        let (found, finished, _) = blocks_of("<person id=\"a\"><plan/></person>\n<person id=\"b\"><plan/></person>");
        assert_eq!(found.len(), 2);
        finished.unwrap();
    }

    /// A person inside a person is cut as one element, as a whole read sees it.
    #[test]
    fn a_person_inside_a_person_is_one_block() {
        let text = "<population><person id=\"a\"><person id=\"b\"><plan/></person><plan/></person><person id=\"c\"/></population>";
        let (found, finished, _) = blocks_of(text);
        assert_eq!(found.len(), 2);
        assert!(found[0].ends_with("<plan/></person>") && found[0].contains("id=\"b\""));
        finished.unwrap();
    }
}
