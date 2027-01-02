//! Manual edits only change current values. Source baselines are independent.
use crate::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    TableName(String),
    /// Store or remove a suggested layout; callers explicitly apply it separately.
    SetLayout {
        space: String,
        layout: Option<Layout>,
    },
    Review(Vec<review::Resolution>),
    Text {
        target: String,
        column: Column,
        value: Option<String>,
    },
    AddFeature {
        name: String,
        mapping: Mapping,
    },
    SetMapping {
        feature: String,
        mapping: Mapping,
    },
    RemoveFeature(String),
    AddChoice {
        feature: String,
        name: String,
        rule: RuleInput,
    },
    SetRule {
        choice: String,
        rule: RuleInput,
    },
    RemoveChoice(String),
    AddField {
        title: String,
        level: Level,
    },
    RenameField {
        field: String,
        title: String,
    },
    RemoveField(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInput {
    pub raw: String,
    pub radix: Radix,
    pub confirmed: bool,
}

impl RuleInput {
    /// Display the normalized bits before a wildcard is confirmed.
    pub fn preview(&self, width: Option<u16>) -> Option<Rule> {
        if self.raw.len() > Codec::default().string_bytes {
            return None;
        }
        extract::parse_rule(&self.raw, &self.radix, width?)
    }

    fn rule(&self, width: Option<u16>) -> Result<Rule> {
        check(width.is_some(), "features.width")?;
        let rule = self.preview(width).ok_or(Error::Invalid("options.rule"))?;
        check(
            self.confirmed || rule.kind == RuleKind::Exact,
            "options.confirm",
        )?;
        Ok(rule)
    }
}

/// Normalize an explicitly chosen interpretation for a manual correction.
/// The existing mapping parser continues to own address syntax.
pub fn address_preview(raw: &str, radix: Radix) -> Option<String> {
    if raw.len() > Codec::default().string_bytes || !matches!(radix, Radix::Hex | Radix::Decimal) {
        return None;
    }
    extract::parse_address(raw, &radix)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub new_space: Option<Space>,
    /// Zero derives the width for one segment.
    pub width: u16,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub space: String,
    pub address: String,
    pub source: String,
    pub target: String,
}

// A destination can exceed bit 31, but one segment carries at most 32 bits.
fn targets(raw: &str) -> Option<Vec<u16>> {
    let text = raw.trim();
    let text = if let Some(list) = text.strip_prefix('[') {
        list.strip_suffix(']')?
    } else {
        text
    };
    let bit = |s: &str| {
        let s = s.trim();
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<u16>().ok())?
    };
    if let Some((left, right)) = text.split_once(':') {
        let (a, b) = (bit(left)?, bit(right)?);
        if a.abs_diff(b) >= 32 {
            return None;
        }
        return Some(if a > b {
            (b..=a).rev().collect()
        } else {
            (a..=b).collect()
        });
    }
    let bits = text
        .split(',')
        .take(33)
        .map(bit)
        .collect::<Option<Vec<_>>>()?;
    (bits.len() <= 32).then_some(bits)
}

impl Mapping {
    fn resolve(
        self,
        spaces: &mut Vec<Space>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(u16, Vec<Segment>)> {
        if self.parts.len() > u16::MAX as usize {
            return Err(Error::Limit("width"));
        }
        if let Some(space) = self.new_space {
            check(
                self.parts.iter().any(|p| p.space == space.id),
                "segments.space",
            )?;
            spaces.push(space);
        }
        let mut segments = vec![];
        let mut width = self.width;
        let single = self.parts.len() == 1;
        for p in self.parts {
            poll(cancel)?;
            if [&p.source, &p.target, &p.address]
                .iter()
                .any(|s| s.len() > Codec::default().string_bytes)
            {
                return Err(Error::Limit("string"));
            }
            let address = extract::parse_address(&p.address, &Radix::Hex)
                .ok_or(Error::Invalid("segments.address"))?;
            let (source_bits, ordered) =
                extract::parse_bits(&p.source, 32).ok_or(Error::Invalid("segments.source_bits"))?;
            let len = source_bits.len() as u16;
            if single && width == 0 {
                width = len;
            }
            let target_bits = if p.target.trim().is_empty() && single && ordered {
                (0..len).rev().collect()
            } else {
                targets(&p.target).ok_or(Error::Invalid("segments.target_bits"))?
            };
            segments.push(Segment {
                space: p.space,
                address: Some(address),
                source_bits,
                target_bits: Some(target_bits),
            });
        }
        Ok((width, segments))
    }
}

// Include proposed additions when reserving IDs and checking evidence sharing.
fn features(t: &Table) -> impl Iterator<Item = &Feature> {
    t.features
        .iter()
        .chain(t.reviews.iter().filter_map(|r| match &r.candidate {
            Some(Candidate::Feature(f)) => Some(f),
            _ => None,
        }))
}

fn choices(t: &Table) -> impl Iterator<Item = &Choice> {
    features(t)
        .flat_map(|f| &f.options)
        .chain(t.reviews.iter().filter_map(|r| match &r.candidate {
            Some(Candidate::Option(o)) => Some(o),
            _ => None,
        }))
}

fn fresh(t: &Table, prefix: &str, cancel: &dyn Fn() -> bool) -> Result<String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut used = HashSet::new();
    for id in t
        .spaces
        .iter()
        .map(|s| &s.id)
        .chain(t.fields.iter().map(|f| &f.id))
        .chain(t.regions.iter().map(|r| &r.id))
        .chain(t.batches.iter().map(|b| &b.id))
        .chain(t.evidence.iter().map(|e| &e.id))
        .chain(t.reviews.iter().map(|r| &r.id))
        .chain(features(t).map(|f| &f.id))
        .chain(choices(t).map(|o| &o.id))
    {
        poll(cancel)?;
        used.insert(id);
    }
    loop {
        poll(cancel)?;
        let id = format!("{prefix}-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        if !used.contains(&id) {
            return Ok(id);
        }
    }
}

fn set_text(t: &mut Table, target: &str, column: Column, value: Option<String>) -> Result<()> {
    let (name, description, extra, level) =
        if let Some(f) = t.features.iter_mut().find(|f| f.id == target) {
            (
                &mut f.name,
                &mut f.description,
                &mut f.extra,
                Level::Feature,
            )
        } else {
            let (f, n) = option_position(&mut t.features, target)?;
            let o = &mut f.options[n];
            (&mut o.name, &mut o.description, &mut o.extra, Level::Option)
        };
    if let Column::Extra(id) = &column {
        check(
            t.fields.iter().any(|f| f.id == *id && f.level == level),
            "extra",
        )?;
    }
    match (column, value) {
        (Column::Name, Some(v)) => {
            check(!v.trim().is_empty(), "name")?;
            *name = v;
        }
        (Column::Description, Some(v)) => *description = v,
        (Column::Extra(key), Some(v)) => {
            extra.insert(key, v);
        }
        (Column::Extra(key), None) => {
            extra.remove(&key);
        }
        _ => return Err(Error::Invalid("column")),
    }
    Ok(())
}

fn linked(table: &Table) -> impl Iterator<Item = &String> {
    features(table)
        .flat_map(|f| &f.evidence)
        .chain(choices(table).flat_map(|o| &o.evidence))
        .chain(table.reviews.iter().flat_map(|r| &r.evidence))
}

// When a parent goes away its former choices can no longer reference it.
// Keep the original mapping for each owning region, never the edited mapping.
fn remove(table: &mut Table, id: String, feature: bool, cancel: &dyn Fn() -> bool) -> Result<()> {
    let mut orphaned = linked(table).cloned().collect::<HashSet<_>>();
    let mut removed = HashSet::new();
    let parent = if feature {
        let pos = table
            .features
            .iter()
            .position(|f| f.id == id)
            .ok_or(Error::Invalid("target"))?;
        let f = table.features.remove(pos);
        removed.extend(f.options.into_iter().map(|o| o.id));
        None
    } else {
        let (f, pos) = option_position(&mut table.features, &id)?;
        f.options.remove(pos);
        Some(f.id.clone())
    };
    removed.insert(id.clone());
    table
        .reviews
        .retain(|r| r.target.as_ref().is_none_or(|t| !removed.contains(t)));
    for live in linked(table) {
        orphaned.remove(live);
    }
    table.evidence.retain(|e| !orphaned.contains(&e.id));

    let regions: HashMap<_, _> = table.batches.iter().map(|b| (&b.id, &b.region)).collect();
    let mut keys: Vec<_> = table
        .removals
        .extract_if(.., |r| r.parent.as_ref() == Some(&id))
        .collect();
    for old in table
        .baselines
        .extract_if(.., |b| removed.contains(&b.target))
    {
        poll(cancel)?;
        let region = regions
            .get(&old.batch)
            .ok_or(Error::Invalid("baselines.batch"))?;
        keys.push(Removal {
            region: (*region).clone(),
            parent: parent.clone(),
            key: old.key,
        });
    }
    // A key can be shared by many imported columns. Index only the relevant
    // parent's keys, preserving all unrelated records and their order.
    let identity = |r: &Removal| serde_json::to_vec(r).map_err(|_| Error::Invalid("removals"));
    let mut seen = HashSet::new();
    for old in table.removals.iter().filter(|r| r.parent == parent) {
        poll(cancel)?;
        seen.insert(identity(old)?);
    }
    for mut key in keys {
        poll(cancel)?;
        if feature {
            key.parent = None;
            key.key.rule = None;
        }
        if seen.insert(identity(&key)?) {
            table.removals.push(key);
        }
    }
    Ok(())
}

fn option_position<'a>(features: &'a mut [Feature], id: &str) -> Result<(&'a mut Feature, usize)> {
    features
        .iter_mut()
        .find_map(|f| {
            let pos = f.options.iter().position(|o| o.id == id)?;
            Some((f, pos))
        })
        .ok_or(Error::Invalid("target"))
}

impl Edit {
    /// Consume a disposable working copy. Return only a complete, encodable
    /// result and its canonical bytes, usable for a reversible history entry.
    pub fn apply(
        self,
        mut table: Box<Table>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(Box<Table>, Vec<u8>)> {
        poll(cancel)?;
        match self {
            Self::TableName(name) => table.name = name,
            Self::SetLayout { space, layout } => {
                check(table.spaces.iter().any(|s| s.id == space), "layouts.space")?;
                check(
                    layout.as_ref().is_none_or(|l| l.space == space),
                    "layouts.space",
                )?;
                let position = table.layouts.iter().position(|l| l.space == space);
                match (position, layout) {
                    (Some(i), Some(layout)) => table.layouts[i] = layout,
                    (Some(i), None) => {
                        table.layouts.remove(i);
                    }
                    (None, Some(layout)) => table.layouts.push(layout),
                    (None, None) => {}
                }
            }
            Self::Review(actions) => review::apply(&mut table, &actions, cancel)?,
            Self::Text {
                target,
                column,
                value,
            } => set_text(&mut table, &target, column, value)?,
            Self::AddFeature { name, mapping } => {
                check(!name.trim().is_empty(), "features.name")?;
                let (width, segments) = mapping.resolve(&mut table.spaces, cancel)?;
                table.features.push(Feature {
                    id: fresh(&table, "feature", cancel)?,
                    name,
                    description: String::new(),
                    width: Some(width),
                    segments,
                    options: vec![],
                    extra: Extra::new(),
                    evidence: vec![],
                });
            }
            Self::SetMapping { feature, mapping } => {
                let f = table
                    .features
                    .iter_mut()
                    .find(|f| f.id == feature)
                    .ok_or(Error::Invalid("target"))?;
                // An automatic default must not resolve a recorded ambiguity.
                check(f.width.is_some() || mapping.width != 0, "features.width")?;
                if f.segments.iter().any(|s| s.target_bits.is_none()) {
                    check(
                        mapping.parts.iter().all(|p| !p.target.trim().is_empty()),
                        "segments.target_bits",
                    )?;
                }
                let (width, segments) = mapping.resolve(&mut table.spaces, cancel)?;
                f.width = Some(width);
                f.segments = segments;
            }
            Self::RemoveFeature(id) => remove(&mut table, id, true, cancel)?,
            Self::AddChoice {
                feature,
                name,
                rule,
            } => {
                let id = fresh(&table, "option", cancel)?;
                let f = table
                    .features
                    .iter_mut()
                    .find(|f| f.id == feature)
                    .ok_or(Error::Invalid("target"))?;
                f.options.push(Choice {
                    id,
                    name,
                    description: String::new(),
                    rule: rule.rule(f.width)?,
                    extra: Extra::new(),
                    evidence: vec![],
                });
            }
            Self::SetRule { choice, rule } => {
                let (f, pos) = option_position(&mut table.features, &choice)?;
                f.options[pos].rule = rule.rule(f.width)?;
            }
            Self::RemoveChoice(id) => remove(&mut table, id, false, cancel)?,
            Self::AddField { title, level } => {
                table.fields.push(Field {
                    id: fresh(&table, "field", cancel)?,
                    title,
                    level,
                });
            }
            Self::RenameField { field, title } => {
                table
                    .fields
                    .iter_mut()
                    .find(|f| f.id == field)
                    .ok_or(Error::Invalid("target"))?
                    .title = title;
            }
            Self::RemoveField(id) => {
                // Imported fields may be part of proposals and source history.
                check(
                    !table
                        .batches
                        .iter()
                        .any(|b| b.selected_fields.contains(&id)),
                    "fields.source",
                )?;
                let pos = table
                    .fields
                    .iter()
                    .position(|f| f.id == id)
                    .ok_or(Error::Invalid("target"))?;
                table.fields.remove(pos);
                for f in &mut table.features {
                    poll(cancel)?;
                    f.extra.remove(&id);
                    for o in &mut f.options {
                        o.extra.remove(&id);
                    }
                }
            }
        }
        let doc = Document::Table(table);
        let encoded = Codec::default().write(&doc, cancel)?;
        let Document::Table(table) = doc else {
            unreachable!()
        };
        Ok((table, encoded))
    }
}
