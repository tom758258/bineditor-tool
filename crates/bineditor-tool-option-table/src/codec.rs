use crate::*;
use serde::{
    Deserialize,
    de::{self, DeserializeSeed, Deserializer, Visitor},
};
use std::{
    collections::HashSet,
    fmt,
    io::{self, Write},
};

#[derive(Clone, Copy, Debug)]
pub struct Codec {
    pub bytes: usize,
    pub depth: usize,
    pub nodes: usize,
    pub string_bytes: usize,
}
impl Default for Codec {
    fn default() -> Self {
        Self {
            bytes: 8 << 20,
            depth: 32,
            nodes: 250_000,
            string_bytes: 128 << 10,
        }
    }
}

#[derive(Deserialize)]
struct Header {
    kind: Kind,
}

#[derive(Deserialize)]
struct Version {
    format_version: u64,
}

impl Codec {
    pub fn read(
        &self,
        input: &[u8],
        expected: Kind,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Document> {
        let shape = self.scan(input, cancel)?;
        let header: Header = serde_json::from_slice(input).map_err(structure)?;
        if header.kind != expected {
            return Err(Error::WrongKind);
        }
        let Version { format_version } =
            serde_json::from_slice(input).map_err(|_| Error::InvalidVersion)?;
        match format_version {
            0 => return Err(Error::InvalidVersion),
            1 => {}
            n => return Err(Error::Unsupported(expected, n)),
        }
        if !shape {
            return Err(Error::Structure(1, 1));
        }
        poll(cancel)?;
        let doc = match expected {
            Kind::OptionTable => Document::Table(serde_json::from_slice(input).map_err(structure)?),
            Kind::ParseTemplate => {
                Document::Template(serde_json::from_slice(input).map_err(structure)?)
            }
        };
        doc.validate(cancel)?;
        poll(cancel)?;
        Ok(doc)
    }

    pub fn write(&self, doc: &Document, cancel: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        poll(cancel)?;
        let mut out = Buffer {
            bytes: vec![],
            limit: self.bytes,
            cancel,
            error: None,
        };
        let result = match doc {
            Document::Table(t) => serde_json::to_writer(&mut out, t),
            Document::Template(t) => serde_json::to_writer(&mut out, t),
        };
        if let Err(e) = result {
            return Err(out.error.unwrap_or_else(|| structure(e)));
        }
        if !self.scan(&out.bytes, cancel)? {
            return Err(Error::Structure(1, 1));
        }
        doc.validate(cancel)?;
        poll(cancel)?;
        Ok(out.bytes)
    }

    // Walk the token stream before deserializing into structs and dynamic maps.
    // Only keys of open objects survive the walk. Never retain a JSON value tree.
    fn scan(&self, input: &[u8], cancel: &dyn Fn() -> bool) -> Result<bool> {
        poll(cancel)?;
        if input.len() > self.bytes {
            return Err(Error::Limit("bytes"));
        }
        let mut scan = Scan {
            limits: *self,
            cancel,
            left: self.nodes,
            error: None,
            shape: true,
        };
        let mut de = serde_json::Deserializer::from_slice(input);
        Node {
            scan: &mut scan,
            depth: 1,
            array: false,
            nullable: false,
            tag: false,
        }
        .deserialize(&mut de)
        .and_then(|_| de.end())
        .map_err(|e| {
            scan.error
                .unwrap_or_else(|| Error::Syntax(e.line(), e.column()))
        })?;
        poll(cancel)?;
        Ok(scan.shape)
    }
}
fn structure(e: serde_json::Error) -> Error {
    Error::Structure(e.line(), e.column())
}

struct Buffer<'a> {
    bytes: Vec<u8>,
    limit: usize,
    cancel: &'a dyn Fn() -> bool,
    error: Option<Error>,
}
impl Write for Buffer<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if (self.cancel)() {
            self.error = Some(Error::Cancelled)
        } else if buf.len() > self.limit - self.bytes.len()
            || self.bytes.try_reserve(buf.len()).is_err()
        {
            self.error = Some(Error::Limit("bytes"))
        }
        if self.error.is_some() {
            return Err(io::Error::other("output stopped"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Scan<'a> {
    limits: Codec,
    cancel: &'a dyn Fn() -> bool,
    left: usize,
    error: Option<Error>,
    shape: bool,
}
impl Scan<'_> {
    fn fail<E: de::Error>(&mut self, e: Error) -> E {
        self.error = Some(e);
        E::custom("invalid input")
    }
    fn string<E: de::Error>(&mut self, s: &str) -> std::result::Result<(), E> {
        if s.len() > self.limits.string_bytes {
            return Err(self.fail(Error::Limit("string")));
        }
        Ok(())
    }
}
struct Node<'a, 'b> {
    scan: &'a mut Scan<'b>,
    depth: usize,
    array: bool,
    nullable: bool,
    tag: bool,
}
impl<'de> DeserializeSeed<'de> for Node<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        if (self.scan.cancel)() {
            return Err(self.scan.fail(Error::Cancelled));
        }
        if self.depth > self.scan.limits.depth {
            return Err(self.scan.fail(Error::Limit("depth")));
        }
        if self.scan.left == 0 {
            return Err(self.scan.fail(Error::Limit("nodes")));
        }
        self.scan.left -= 1;
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Node<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_unit<E>(self) -> std::result::Result<(), E> {
        self.scan.shape &= self.nullable;
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<(), E> {
        self.scan.string(s)
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        // Serde otherwise accepts positional arrays for named structs.
        self.scan.shape &= self.array;
        while a
            .next_element_seed(Node {
                scan: self.scan,
                depth: self.depth + 1,
                array: false,
                nullable: false,
                tag: false,
            })?
            .is_some()
        {}
        Ok(())
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = a.next_key::<String>()? {
            self.scan.string(&key)?;
            let array = matches!(
                key.as_str(),
                "spaces"
                    | "fields"
                    | "features"
                    | "regions"
                    | "batches"
                    | "evidence"
                    | "reviews"
                    | "baselines"
                    | "removals"
                    | "layouts"
                    | "segments"
                    | "options"
                    | "source_bits"
                    | "target_bits"
                    | "selected_fields"
                    | "runs"
                    | "mapping"
                    | "columns"
            );
            // A unit variant must be a string, never {"address":null}
            // or {"rule":null} inside an externally tagged enum.
            let tag = matches!(key.as_str(), "column" | "role");
            let nullable = !self.tag
                && matches!(
                    key.as_str(),
                    "width"
                        | "address"
                        | "target_bits"
                        | "merge"
                        | "fill"
                        | "font"
                        | "target"
                        | "candidate"
                        | "rule"
                        | "parent"
                        | "endian"
                );
            if !keys.insert(key) {
                return Err(self.scan.fail(Error::DuplicateKey));
            }
            a.next_value_seed(Node {
                scan: self.scan,
                depth: self.depth + 1,
                array,
                nullable,
                tag,
            })?;
        }
        Ok(())
    }
}
