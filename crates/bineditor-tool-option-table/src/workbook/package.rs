use super::*;
use quick_xml::{NsReader, XmlVersion, events::Event, name::ResolveResult};
use std::io::{Cursor, Read};
use zip::ZipArchive;

pub(super) struct Package<'a>(ZipArchive<Cursor<&'a [u8]>>);
impl<'a> Package<'a> {
    pub fn new(bytes: &'a [u8], w: &mut Work) -> Result<Self> {
        w.check(Stage::Directory)?;
        w.usage.source = bytes.len();
        w.charge(bytes.len() * 2)?;
        if !bytes.starts_with(b"PK") {
            return Err(Unsupported);
        }
        // Only single-disk classic ZIP. Count actual records before allocating the index.
        let start = bytes.len().saturating_sub(65535 + 22);
        let end = start
            + bytes[start..]
                .windows(4)
                .rposition(|b| b == b"PK\x05\x06")
                .ok_or(Container)?;
        let footer = bytes.get(end..end + 22).ok_or(Container)?;
        let word = |b: &[u8], i| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        if footer[4..8] != [0; 4] || end + 22 + word(footer, 20) != bytes.len() {
            return Err(Container);
        }
        let mut i = u32::from_le_bytes(footer[16..20].try_into().unwrap()) as usize;
        if i > end || end - i != u32::from_le_bytes(footer[12..16].try_into().unwrap()) as usize {
            return Err(Container);
        }
        let mut names = BTreeSet::new();
        while i < end {
            w.check(Stage::Directory)?;
            w.usage.entries += 1;
            bound(w.usage.entries, w.limits.entries, "entries")?;
            let h = bytes.get(i..i + 46).ok_or(Container)?;
            if !h.starts_with(b"PK\x01\x02") {
                return Err(Container);
            }
            if h[8] & 1 != 0 {
                return Err(Encrypted);
            }
            let len = word(h, 28);
            let n = 46 + len + word(h, 30) + word(h, 32);
            w.charge(1024 + 4 * n)?;
            if !names.insert(bytes.get(i + 46..i + 46 + len).ok_or(Container)?) {
                return Err(Container);
            }
            i += n;
        }
        if i != end || names.len() != word(footer, 10) || names.len() != word(footer, 8) {
            return Err(Container);
        }
        let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Container)?;
        if zip.len() != names.len() {
            return Err(Container);
        }
        Ok(Self(zip))
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.index_for_name(name).is_some()
    }
    pub fn bytes(&mut self, name: &str, w: &mut Work) -> Result<Vec<u8>> {
        if !self.has(name) {
            return Err(MissingPart);
        }
        let mut f = self.0.by_name(name).map_err(|_| Container)?;
        let mut data = vec![];
        let mut buf = [0; 16384];
        loop {
            w.check(Stage::Inflate)?;
            let n = f.read(&mut buf).map_err(|_| Container)?;
            if n == 0 {
                break;
            }
            w.usage.inflated += n;
            bound(w.usage.inflated, w.limits.inflated, "inflated")?;
            w.charge(n * 2)?;
            data.try_reserve(n).map_err(|_| Limit("budget"))?;
            data.extend_from_slice(&buf[..n]);
        }
        if f.size() != data.len() as u64 {
            return Err(Container);
        }
        Ok(data)
    }
    pub fn xml(&mut self, name: &str, root: &str, w: &mut Work) -> Result<Node> {
        parse(&self.bytes(name, w)?, root, w, None)
    }
}
// Canonical prefixes are independent of the spelling chosen by the producer.
fn key(ns: ResolveResult, local: &[u8]) -> Result<String> {
    let prefix = match ns {
        ResolveResult::Unknown(_) => return Err(Xml),
        ResolveResult::Unbound => "",
        ResolveResult::Bound(n) => match n.as_ref() {
            b"http://schemas.openxmlformats.org/spreadsheetml/2006/main" => "x:",
            b"http://schemas.openxmlformats.org/package/2006/relationships" => "p:",
            b"http://schemas.openxmlformats.org/package/2006/content-types" => "ct:",
            b"http://schemas.openxmlformats.org/officeDocument/2006/relationships" => "r:",
            b"http://schemas.openxmlformats.org/drawingml/2006/main" => "a:",
            b"urn:oasis:names:tc:opendocument:xmlns:office:1.0" => "o:",
            b"urn:oasis:names:tc:opendocument:xmlns:table:1.0" => "t:",
            b"urn:oasis:names:tc:opendocument:xmlns:text:1.0" => "text:",
            b"urn:oasis:names:tc:opendocument:xmlns:style:1.0" => "s:",
            b"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" => "fo:",
            b"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" => "m:",
            b"urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0" => "calc:",
            _ => "?:",
        },
    };
    Ok(format!(
        "{prefix}{}",
        std::str::from_utf8(local).map_err(|_| Xml)?
    ))
}
#[derive(Default)]
pub(super) struct Node {
    pub tag: String,
    attrs: BTreeMap<String, String>,
    pub children: Vec<Node>,
    pub text: String,
}
impl Node {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.attrs.get(k).map(String::as_str)
    }
    pub fn need(&self, k: &str) -> Result<&str> {
        self.get(k).ok_or(Xml)
    }
    pub fn count(&self, k: &str) -> Result<u32> {
        self.get(k)
            .unwrap_or("1")
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Range)
    }
    pub fn all<'a>(&'a self, k: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |n| n.tag == k)
    }
    pub fn child(&self, k: &str) -> Option<&Node> {
        self.children.iter().find(|n| n.tag == k)
    }
    pub fn one(&self, k: &str) -> Result<&Node> {
        let mut it = self.children.iter().filter(|n| n.tag == k);
        let n = it.next().ok_or(Xml)?;
        if it.next().is_some() {
            return Err(Xml);
        }
        Ok(n)
    }
}
pub(super) fn parse(
    bytes: &[u8],
    root: &str,
    w: &mut Work,
    selected: Option<usize>,
) -> Result<Node> {
    let mut r = NsReader::from_str(std::str::from_utf8(bytes).map_err(|_| Xml)?);
    r.config_mut().expand_empty_elements = true;
    let mut stack = vec![Node::default()];
    let mut skip = None;
    let mut sheet = 0;
    loop {
        w.check(Stage::Xml)?;
        let before = r.buffer_position();
        let event = r.read_event().map_err(|_| Xml)?;
        let len = (r.buffer_position() - before) as usize;
        w.usage.event = w.usage.event.max(len);
        bound(len, w.limits.event, "event")?;
        let text = match event {
            Event::Start(e) => {
                let depth = stack.len();
                w.usage.depth = w.usage.depth.max(depth);
                bound(depth, w.limits.depth.min(96), "depth")?;
                if skip.is_some() {
                    stack.push(Node::default());
                    continue;
                }
                let (ns, local) = r.resolver().resolve_element(e.name());
                w.charge(480 + len * 2)?;
                let mut node = Node {
                    tag: key(ns, local.as_ref())?,
                    ..Default::default()
                };
                for a in e.attributes() {
                    w.check(Stage::Xml)?;
                    let a = a.map_err(|_| Xml)?;
                    if a.key.as_namespace_binding().is_some() {
                        continue;
                    }
                    w.charge(224)?;
                    let (ns, k) = r.resolver().resolve_attribute(a.key);
                    let name = key(ns, k.as_ref())?;
                    if !name.starts_with('?')
                        && node
                            .attrs
                            .insert(
                                name,
                                a.normalized_value(XmlVersion::Implicit1_0)
                                    .map_err(|_| Xml)?
                                    .into_owned(),
                            )
                            .is_some()
                    {
                        return Err(Xml);
                    }
                }
                if node.tag == "t:table" && stack.last().unwrap().tag == "o:spreadsheet" {
                    if Some(sheet) != selected {
                        skip = Some(depth)
                    }
                    sheet += 1;
                }
                stack.push(node);
                continue;
            }
            Event::End(_) => {
                if stack.len() < 2 {
                    return Err(Xml);
                }
                let node = stack.pop().unwrap();
                if let Some(d) = skip {
                    if d != stack.len() {
                        continue;
                    }
                    skip = None;
                }
                stack.last_mut().unwrap().children.push(node);
                continue;
            }
            Event::Text(e) => e
                .xml_content(XmlVersion::Implicit1_0)
                .map_err(|_| Xml)?
                .into_owned(),
            Event::CData(e) => e.decode().map_err(|_| Xml)?.into_owned(),
            Event::GeneralRef(e) => match e.resolve_char_ref().map_err(|_| Xml)? {
                Some(c) => c.to_string(),
                None => quick_xml::escape::resolve_predefined_entity(
                    std::str::from_utf8(&e).map_err(|_| Xml)?,
                )
                .ok_or(Xml)?
                .to_owned(),
            },
            Event::Eof => break,
            Event::DocType(_) => return Err(Xml),
            _ => continue,
        };
        if skip.is_some() {
            continue;
        }
        let parent = stack.last_mut().unwrap();
        if stack_is_text(parent) {
            w.charge(480 + text.len() * 2)?;
            parent.children.push(Node {
                text,
                ..Default::default()
            });
        } else if !text.trim().is_empty() || matches!(parent.tag.as_str(), "x:t" | "x:v") {
            if parent.tag.is_empty() {
                return Err(Xml);
            }
            let total = parent.text.len() + text.len();
            w.usage.text = w.usage.text.max(total);
            bound(total, w.limits.text, "text")?;
            w.charge(text.len() * 2)?;
            parent.text.push_str(&text);
        }
    }
    if stack.len() != 1 || stack[0].children.len() != 1 {
        return Err(Xml);
    }
    let n = stack.pop().unwrap().children.pop().unwrap();
    if n.tag != root {
        return Err(Xml);
    }
    Ok(n)
}
fn stack_is_text(n: &Node) -> bool {
    matches!(n.tag.as_str(), "text:p" | "text:span" | "text:a")
}
