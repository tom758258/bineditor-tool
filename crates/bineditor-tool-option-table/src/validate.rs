use crate::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

fn named(s: &str) -> bool {
    !s.trim().is_empty()
}
pub(crate) fn address(s: &str) -> Result<u64> {
    let n = s
        .strip_prefix("0x")
        .and_then(|s| u64::from_str_radix(s, 16).ok())
        .ok_or(Error::Invalid("address"))?;
    check(format!("0x{n:X}") == s, "address")?;
    Ok(n)
}

impl Layout {
    pub(crate) fn validate(&self, valid: u8) -> Result<()> {
        let a = address(&self.first)?;
        let b = address(&self.last)?;
        let start = address(&self.file_start)?;
        check(
            (1..=4).contains(&self.bytes)
                && self.stride >= u64::from(self.bytes)
                && (self.bytes == 1 || self.endian.is_some())
                && self
                    .lsb
                    .checked_add(valid)
                    .is_some_and(|v| v <= self.bytes * 8),
            "layouts.storage",
        )?;
        check(
            b >= a && self.step != 0 && (b - a).is_multiple_of(self.step),
            "layouts.range",
        )?;
        check(
            ((b - a) / self.step)
                .checked_mul(self.stride)
                .and_then(|x| start.checked_add(x))
                .and_then(|x| x.checked_add(u64::from(self.bytes - 1)))
                .is_some(),
            "layouts.end",
        )
    }
}

impl Template {
    pub fn validate(&self, cancel: &dyn Fn() -> bool) -> Result<()> {
        poll(cancel)?;
        check(
            self.kind == Kind::ParseTemplate && self.format_version == 1 && named(&self.name),
            "template",
        )?;
        let mut offsets = HashSet::new();
        let mut roles = HashSet::new();
        let mut custom = HashSet::new();
        for c in &self.columns {
            poll(cancel)?;
            check(offsets.insert(c.offset), "columns.offset")?;
            check(
                c.blank == Blank::Empty || c.role == Role::Address,
                "columns.blank",
            )?;
            if let Role::Custom(x) = &c.role {
                check(
                    named(&x.title) && custom.insert((&x.title, x.level == Level::Feature)),
                    "columns.custom",
                )?;
            } else {
                check(
                    roles.insert(std::mem::discriminant(&c.role)),
                    "columns.role",
                )?;
            }
        }
        for role in [
            Role::Address,
            Role::Bit,
            Role::Name,
            Role::Value,
            Role::Option,
        ] {
            check(
                roles.contains(&std::mem::discriminant(&role)),
                "columns.required",
            )?;
        }
        Ok(())
    }
}

impl SourceValue {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Number(n) => check(
                n.trim() == n && serde_json::from_str::<serde_json::Number>(n).is_ok(),
                "value.number",
            ),
            Self::Error(e) => check(named(e), "value.error"),
            _ => Ok(()),
        }
    }
}

impl Evidence {
    fn validate(&self) -> Result<()> {
        self.stored.validate()?;
        check(
            named(&self.cell) && self.merge.as_deref().is_none_or(named),
            "evidence.cell",
        )?;
        check(
            match self.cache {
                Cache::Missing => self.stored == SourceValue::Missing,
                Cache::Error => matches!(self.stored, SourceValue::Error(_)),
                Cache::Cached => {
                    !matches!(self.stored, SourceValue::Missing | SourceValue::Error(_))
                }
                Cache::Literal => true,
            },
            "evidence.cache",
        )?;
        if !self.runs.is_empty() {
            check(
                self.runs
                    .iter()
                    .flat_map(|r| r.text.bytes())
                    .eq(self.display.bytes()),
                "evidence.runs",
            )?;
        }
        Ok(())
    }
}

impl Rule {
    fn validate(&self, width: usize) -> Result<()> {
        check(
            named(&self.raw)
                && self.bits.len() == width
                && self.bits.bytes().all(|b| {
                    matches!(b, b'0' | b'1') || b == b'x' && self.kind == RuleKind::Pattern
                }),
            "options.rule",
        )
    }
    pub(crate) fn intersects(&self, other: &Rule) -> bool {
        self.bits
            .bytes()
            .zip(other.bits.bytes())
            .all(|(a, b)| a == b || a == b'x' || b == b'x')
    }
}

type Sources<'a> = BTreeSet<(&'a str, u64, u8)>;

struct Index<'a> {
    ids: HashSet<&'a str>,
    spaces: BTreeMap<&'a str, u8>,
    fields: BTreeMap<&'a str, &'a Level>,
    batches: BTreeMap<&'a str, HashSet<&'a str>>,
    cells: BTreeMap<&'a str, &'a str>,
    targets: BTreeMap<&'a str, (&'a Feature, Level)>,
    cancel: &'a dyn Fn() -> bool,
    work: usize,
}
impl<'a> Index<'a> {
    fn id(&mut self, s: &'a str) -> Result<()> {
        poll(self.cancel)?;
        check(s.len() <= 128 && named(s) && self.ids.insert(s), "id")
    }
    fn allows_field(&self, id: &str, level: &Level, selected: Option<&HashSet<&str>>) -> bool {
        self.fields.get(id) == Some(&level) && selected.is_none_or(|fields| fields.contains(id))
    }
    fn extra(&self, extra: &Extra, level: Level, batch: Option<&str>) -> Result<()> {
        // Only proposed additions belong to a source batch. Current values may be manual.
        let selected = match batch {
            Some(id) => Some(
                self.batches
                    .get(id)
                    .ok_or(Error::Invalid("reviews.batch"))?,
            ),
            None => None,
        };
        for key in extra.keys() {
            poll(self.cancel)?;
            check(self.allows_field(key, &level, selected), "extra")?;
        }
        Ok(())
    }
    fn links(&self, links: &[String], batch: Option<&str>) -> Result<()> {
        let mut seen = HashSet::new();
        for id in links {
            poll(self.cancel)?;
            check(
                seen.insert(id)
                    && self
                        .cells
                        .get(id.as_str())
                        .is_some_and(|b| batch.is_none_or(|x| x == *b)),
                "evidence.id",
            )?;
        }
        Ok(())
    }
    fn mapping(
        &self,
        segments: &'a [Segment],
        width: Option<usize>,
        unresolved: bool,
        used: &mut Sources<'a>,
    ) -> Result<()> {
        let mut dest = BTreeSet::new();
        let mut count = 0usize;
        for seg in segments {
            poll(self.cancel)?;
            let valid = self
                .spaces
                .get(seg.space.as_str())
                .ok_or(Error::Invalid("segments.space"))?;
            let addr = seg.address.as_deref().map(address).transpose()?;
            check(
                !seg.source_bits.is_empty() && (addr.is_some() || unresolved),
                "segments.address",
            )?;
            let mut local = HashSet::new();
            for &bit in &seg.source_bits {
                check(
                    bit < *valid
                        && local.insert(bit)
                        && addr.is_none_or(|a| used.insert((&seg.space, a, bit))),
                    "segments.source_bits",
                )?;
            }
            count = count
                .checked_add(seg.source_bits.len())
                .ok_or(Error::Limit("width"))?;
            if let Some(bits) = &seg.target_bits {
                check(
                    bits.len() == seg.source_bits.len() && bits.iter().all(|&b| dest.insert(b)),
                    "segments.target_bits",
                )?;
            } else {
                check(unresolved, "segments.target_bits")?
            }
        }
        check(
            count > 0
                && count <= u16::MAX as usize
                && width.is_none_or(|w| w == count)
                && dest.last().is_none_or(|&bit| usize::from(bit) < count),
            "segments.width",
        )
    }
    fn key(&self, k: &'a Key, option: bool) -> Result<()> {
        self.mapping(&k.segments, None, false, &mut Sources::new())?;
        check(k.rule.is_some() == option, "key.rule")?;
        if let Some(r) = &k.rule {
            r.validate(k.segments.iter().map(|s| s.source_bits.len()).sum())?;
        }
        Ok(())
    }
    fn choice(&mut self, c: &'a Choice, f: &'a Feature, batch: Option<&str>) -> Result<()> {
        self.id(&c.id)?;
        check(named(&c.name), "options.name")?;
        self.links(&c.evidence, batch)?;
        self.extra(&c.extra, Level::Option, batch)?;
        c.rule.validate(usize::from(
            f.width.ok_or(Error::Invalid("features.width"))?,
        ))
    }
    fn feature(
        &mut self,
        f: &'a Feature,
        used: &mut Sources<'a>,
        unresolved: bool,
        batch: Option<&str>,
    ) -> Result<()> {
        self.id(&f.id)?;
        check(
            named(&f.name) && (f.width.is_some() || unresolved),
            "features.width",
        )?;
        self.links(&f.evidence, batch)?;
        self.extra(&f.extra, Level::Feature, batch)?;
        self.mapping(&f.segments, f.width.map(usize::from), unresolved, used)?;
        let mut exact = HashSet::new();
        let mut patterns: Vec<&Rule> = vec![];
        for c in &f.options {
            self.choice(c, f, batch)?;
            if batch.is_none() {
                self.targets.insert(&c.id, (f, Level::Option));
            }
            if c.rule.bits.contains('x') {
                patterns.push(&c.rule)
            } else {
                check(exact.insert(&c.rule.bits), "options.overlap")?
            }
        }
        // Compare wildcard rules bitwise. Bound adversarial work across the document.
        for c in &f.options {
            for p in &patterns {
                if std::ptr::eq(*p, &c.rule) {
                    continue;
                }
                poll(self.cancel)?;
                self.work = self
                    .work
                    .checked_sub(p.bits.len())
                    .ok_or(Error::Limit("rule comparisons"))?;
                check(!p.intersects(&c.rule), "options.overlap")?;
            }
        }
        Ok(())
    }
    fn column(&self, target: &str, col: &Column, selected: &HashSet<&str>) -> Result<&'a Feature> {
        let (feature, level) = self.targets.get(target).ok_or(Error::Invalid("target"))?;
        check(
            match col {
                Column::Name | Column::Description => true,
                Column::Extra(id) => self.allows_field(id, level, Some(selected)),
                Column::Mapping | Column::NewOption => *level == Level::Feature,
                Column::Rule => *level == Level::Option,
                Column::NewFeature => false,
            },
            "column",
        )?;
        Ok(feature)
    }
    fn review(&mut self, r: &'a Review) -> Result<()> {
        self.id(&r.id)?;
        let b = self
            .batches
            .get(r.batch.as_str())
            .ok_or(Error::Invalid("reviews.batch"))?;
        check(named(&r.reason) && !r.evidence.is_empty(), "reviews.reason")?;
        self.links(&r.evidence, Some(&r.batch))?;
        let batch = Some(r.batch.as_str());
        check(
            r.status == Status::Pending || r.candidate.is_none(),
            "reviews.source_only",
        )?;
        if r.column == Column::NewFeature {
            check(r.target.is_none(), "reviews.target")?;
            if r.status == Status::SourceOnly {
                return Ok(());
            }
            if let Some(Candidate::Feature(f)) = &r.candidate {
                return self.feature(f, &mut Sources::new(), false, batch);
            }
            return Err(Error::Invalid("reviews.feature"));
        }
        let f = self.column(
            r.target
                .as_deref()
                .ok_or(Error::Invalid("reviews.target"))?,
            &r.column,
            b,
        )?;
        match (&r.column, &r.candidate) {
            (_, None) => Ok(()),
            (Column::NewOption, Some(Candidate::Option(c))) => self.choice(c, f, batch),
            (Column::Mapping, Some(Candidate::Mapping(s))) => {
                self.mapping(s, None, false, &mut Sources::new())
            }
            (Column::Rule, Some(Candidate::Rule(rule))) => {
                rule.validate(usize::from(f.width.ok_or(Error::Invalid("reviews.width"))?))
            }
            (Column::Extra(_) | Column::Name | Column::Description, Some(Candidate::Value(v))) => {
                v.validate()
            }
            _ => Err(Error::Invalid("reviews.candidate")),
        }
    }
}

impl Feature {
    /// On a validated table, a partial location never supplies a guessed value.
    pub fn mapping_complete(&self) -> bool {
        self.width.is_some()
            && !self.segments.is_empty()
            && self
                .segments
                .iter()
                .all(|s| s.address.is_some() && s.target_bits.is_some())
    }
}

impl Table {
    pub fn validate(&self, cancel: &dyn Fn() -> bool) -> Result<()> {
        poll(cancel)?;
        check(
            self.kind == Kind::OptionTable && self.format_version == 1 && named(&self.name),
            "table",
        )?;
        let mut i = Index {
            ids: HashSet::new(),
            spaces: BTreeMap::new(),
            fields: BTreeMap::new(),
            batches: BTreeMap::new(),
            cells: BTreeMap::new(),
            targets: BTreeMap::new(),
            cancel,
            work: 32 << 20,
        };
        for s in &self.spaces {
            i.id(&s.id)?;
            check(named(&s.unit) && (1..=32).contains(&s.valid_bits), "spaces")?;
            i.spaces.insert(&s.id, s.valid_bits);
        }
        let mut layouts = HashSet::new();
        for l in &self.layouts {
            poll(cancel)?;
            check(layouts.insert(&l.space), "layouts.space")?;
            l.validate(
                *i.spaces
                    .get(l.space.as_str())
                    .ok_or(Error::Invalid("layouts.space"))?,
            )?;
        }
        for f in &self.fields {
            i.id(&f.id)?;
            check(named(&f.title), "fields.title")?;
            i.fields.insert(&f.id, &f.level);
        }
        let mut regions = HashSet::new();
        for r in &self.regions {
            i.id(&r.id)?;
            check(named(&r.label), "regions.label")?;
            regions.insert(&r.id);
        }
        for b in &self.batches {
            i.id(&b.id)?;
            check(
                regions.contains(&b.region) && named(&b.sheet) && named(&b.range),
                "batches",
            )?;
            let mut fields = HashSet::new();
            for id in &b.selected_fields {
                poll(cancel)?;
                check(
                    i.fields.contains_key(id.as_str()) && fields.insert(id.as_str()),
                    "batches.selected_fields",
                )?;
            }
            i.batches.insert(&b.id, fields);
        }
        for e in &self.evidence {
            i.id(&e.id)?;
            check(i.batches.contains_key(e.batch.as_str()), "evidence.batch")?;
            e.validate()?;
            i.cells.insert(&e.id, &e.batch);
        }
        let pending: BTreeSet<_> = self
            .reviews
            .iter()
            .filter(|r| r.status == Status::Pending && r.column == Column::Mapping)
            .filter_map(|r| r.target.as_deref())
            .collect();
        let mut used = Sources::new();
        for f in &self.features {
            i.feature(f, &mut used, pending.contains(f.id.as_str()), None)?;
            i.targets.insert(&f.id, (f, Level::Feature));
        }
        for r in &self.reviews {
            i.review(r)?;
        }
        let mut owners = BTreeSet::new();
        for b in &self.baselines {
            poll(cancel)?;
            let batch = i
                .batches
                .get(b.batch.as_str())
                .ok_or(Error::Invalid("baselines.batch"))?;
            check(
                !matches!(b.column, Column::NewOption | Column::NewFeature)
                    && owners.insert((&b.target, &b.column)),
                "baselines.owner",
            )?;
            i.column(&b.target, &b.column, batch)?;
            b.value.validate()?;
            i.key(&b.key, i.targets[b.target.as_str()].1 == Level::Option)?;
        }
        for r in &self.removals {
            poll(cancel)?;
            check(
                regions.contains(&r.region)
                    && r.parent.as_ref().is_none_or(|p| {
                        matches!(i.targets.get(p.as_str()), Some((_, Level::Feature)))
                    }),
                "removals",
            )?;
            i.key(&r.key, r.parent.is_some())?;
        }
        poll(cancel)
    }

    /// Resolve a proposed addition on a copy. Field changes require an explicit
    /// edit of the current value and its independent source baseline.
    pub fn resolve(&self, id: &str, decision: Decision, cancel: &dyn Fn() -> bool) -> Result<Self> {
        self.validate(cancel)?;
        let mut next = self.clone();
        next.resolve_addition(id, decision)?;
        next.validate(cancel)?;
        Ok(next)
    }

    // Shared disposable-copy mutation. The caller validates the complete result.
    pub(crate) fn resolve_addition(&mut self, id: &str, decision: Decision) -> Result<()> {
        let pos = self
            .reviews
            .iter()
            .position(|r| r.id == id && r.status == Status::Pending)
            .ok_or(Error::Invalid("reviews.id"))?;
        if decision == Decision::SourceOnly {
            self.reviews[pos].status = Status::SourceOnly;
            self.reviews[pos].candidate = None;
        } else {
            let r = self.reviews.remove(pos);
            let links = match r.candidate {
                Some(Candidate::Option(c)) => {
                    let f = self
                        .features
                        .iter_mut()
                        .find(|f| Some(&f.id) == r.target.as_ref())
                        .ok_or(Error::Invalid("reviews.target"))?;
                    f.options.push(c);
                    &mut f.options.last_mut().unwrap().evidence
                }
                Some(Candidate::Feature(f)) => {
                    self.features.push(f);
                    &mut self.features.last_mut().unwrap().evidence
                }
                _ => return Err(Error::Invalid("reviews.candidate")),
            };
            let existing: HashSet<_> = links.iter().collect();
            let new: Vec<_> = r
                .evidence
                .into_iter()
                .filter(|id| !existing.contains(id))
                .collect();
            links.extend(new);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Adopt,
    SourceOnly,
}
