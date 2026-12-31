use super::*;

fn color(c: Color) -> Option<String> {
    match c {
        Color::None => None,
        Color::Rgb(rgb) => Some(format!("#{rgb:06X}")),
        Color::Unknown => Some("unknown".into()),
    }
}
fn stored(c: &Cell) -> SourceValue {
    match &c.value {
        Stored::Blank => SourceValue::Missing,
        Stored::Bool(b) => SourceValue::Boolean(*b),
        Stored::Text(t) | Stored::Date(t) => SourceValue::Text(t.clone()),
        Stored::Error(s) => SourceValue::Error(s.clone()),
        Stored::Number(n) => SourceValue::Number(n.clone()),
    }
}
fn range(r: Rect) -> String {
    format!("{}:{}", r.first.a1(), r.last.a1())
}

/// Physical facts stay in Table::evidence. The interpretation may be corrected
/// independently without changing either the source text or its stored type.
#[derive(Default)]
struct FieldValue {
    text: String,
    evidence: Vec<usize>,
    baseline_source: Option<usize>,
    covered: bool,
    inherited: bool,
    numeric: bool,
    issue: Option<&'static str>,
    address_base: Option<Radix>,
}
impl FieldValue {
    fn present(&self) -> bool {
        !self.evidence.is_empty()
    }
    fn links(&self) -> impl Iterator<Item = String> + '_ {
        self.evidence.iter().map(|i| format!("e{i}"))
    }
}
#[derive(Default)]
struct Row {
    address: FieldValue,
    bit: FieldValue,
    name: FieldValue,
    value: FieldValue,
    option: FieldValue,
    description: FieldValue,
    extras: Vec<(String, Level, FieldValue)>,
}
impl Row {
    fn mapping_links(&self) -> Vec<String> {
        self.address
            .links()
            .chain(self.bit.links())
            .chain(self.name.links())
            .collect()
    }
    fn option_links(&self) -> Vec<String> {
        let mut links: Vec<_> = self
            .value
            .links()
            .chain(self.option.links())
            .chain(self.description.links())
            .collect();
        for (_, level, v) in &self.extras {
            if *level == Level::Option {
                links.extend(v.links())
            }
        }
        links
    }
}
struct Reader<'a> {
    out: &'a mut Preview,
    input: &'a Input,
    selection: Selection,
    batch: String,
    fields: BTreeMap<u32, String>,
    seen: BTreeMap<Position, usize>,
    cancel: Cancel<'a>,
}
impl Reader<'_> {
    fn error(&self, row: u32, role: Role, reason: &'static str) -> Failure {
        let area = self.input.area;
        let col = area.range.first.col
            + self
                .input
                .columns
                .iter()
                .find(|c| c.role == role)
                .map_or(0, |c| c.offset);
        Failure::At {
            area,
            cell: Position { row, col },
            reason,
        }
    }
    fn record(&mut self, p: Position, critical: bool) -> Result<usize> {
        if let Some(i) = self.seen.get(&p) {
            return Ok(*i);
        }
        let c = self.selection.cell(p).ok_or(Failure::Invalid("cell"))?;
        let cache = match c.value {
            Stored::Error(_) => Cache::Error,
            Stored::Blank if c.formula => Cache::Missing,
            _ if c.formula => Cache::Cached,
            _ => Cache::Literal,
        };
        if c.formula {
            self.out.formulas.push(Formula {
                area: self.input.area,
                cell: p,
                critical,
                cache: cache.clone(),
            })
        }
        let text = display(c);
        self.out
            .charge(512 + raw(c).len() + 2 * text.len() + 64 * c.fragments.len())?;
        let runs = if !c.fragments.is_empty()
            && c.fragments
                .iter()
                .flat_map(|r| r.text.bytes())
                .eq(text.bytes())
        {
            c.fragments
                .iter()
                .map(|f| Run {
                    text: f.text.clone(),
                    strike: f.style.strike.or(c.style.strike) == Some(true),
                })
                .collect()
        } else if c.style.strike == Some(true) {
            vec![Run {
                text: text.into(),
                strike: true,
            }]
        } else {
            vec![]
        };
        let index = self.out.table.evidence.len();
        self.out.table.evidence.push(Evidence {
            id: format!("e{index}"),
            batch: self.batch.clone(),
            cell: p.a1(),
            merge: self.selection.merged(p).map(range),
            display: text.into(),
            stored: stored(c),
            cache,
            fill: color(c.style.background),
            font: color(c.style.foreground),
            runs,
        });
        self.seen.insert(p, index);
        Ok(index)
    }
    fn read(&mut self, row: u32, offset: u32, role: &Role, source: &Source) -> Result<FieldValue> {
        let p = Position {
            row,
            col: self.selection.area.first.col + offset,
        };
        let start = self.selection.merged(p).map_or(p, |r| r.first);
        let own = self.selection.cell(p).unwrap();
        let critical = !matches!(role, Role::Custom(_) | Role::Description);
        // Never borrow the other half of a pair from the start of a merge.
        // A horizontal merge can originate in an unselected custom column.
        let same_field = start.col == p.col && !self.input.excluded_rows.contains(&start.row);
        let origin = if same_field {
            source_position(p, start, own, Some(role))
        } else {
            p
        };
        // Editing a covered blank changes its current value but not the
        // original source of a field inherited from a vertical merge.
        let actual = if self.input.corrections.contains_key(&p) {
            p
        } else {
            origin
        };
        let inherit = actual != p;
        let c = self.selection.cell(actual).unwrap();
        let edit = self.input.corrections.get(&actual);
        if c.value == Stored::Blank && !c.formula && edit.is_none() {
            return Ok(FieldValue::default());
        }
        let is_cut = c.style.strike == Some(true)
            || c.fragments.iter().any(|r| r.style.strike == Some(true));
        let address_choice = self
            .input
            .address_choices
            .get(&actual)
            .filter(|_| *role == Role::Address);
        let source = address_choice.map_or(source, |(choice, _)| choice);
        let issue = if edit.is_some() {
            None
        } else if c.value == Stored::Blank {
            Some("missing-cache")
        } else if matches!(c.value, Stored::Error(_)) {
            Some("cell-error")
        } else if is_cut {
            Some("strike")
        } else if *source == Source::Display && c.display == Display::Unknown {
            Some("display")
        } else {
            None
        };
        let text = edit.map_or_else(
            || {
                if *source == Source::Display {
                    display(c)
                } else {
                    raw(c)
                }
            },
            String::as_str,
        );
        self.out.charge(256 + text.len() * 4)?;
        // A caller can confirm an underlying mapping against the actual
        // anchor. A different mapping still needs a new group or correction.
        let confirmed = start != p
            && same_field
            && edit.is_some()
            && matches!(role, Role::Bit | Role::Address | Role::Name)
            && self.input.corrections.get(&start).map_or_else(
                || display(self.selection.cell(start).unwrap()),
                String::as_str,
            ) == text;
        let mut v = FieldValue {
            text: text.into(),
            address_base: address_choice.map(|(_, base)| base.clone()),
            numeric: edit.is_none() && matches!(c.value, Stored::Number(_)) && text == raw(c),
            covered: start != p && !inherit,
            inherited: inherit,
            issue,
            evidence: vec![],
            baseline_source: None,
        };
        v.evidence.push(self.record(actual, critical)?);
        if v.covered && !matches!(role, Role::Value | Role::Option) {
            if same_field {
                v.evidence.push(self.record(start, critical)?);
            }
            if edit.is_none() {
                v.issue = Some("covered-field")
            }
        }
        if edit.is_some() && matches!(role, Role::Bit | Role::Address | Role::Name) {
            v.covered = false;
            v.inherited |= confirmed;
        }
        // Keep evidence for manual entries, but only a stored value (including
        // empty text) or a formula can establish source ownership.
        let original = self.selection.cell(origin).unwrap();
        if v.issue.is_none() && (original.formula || original.value != Stored::Blank) {
            v.baseline_source = Some(self.record(origin, critical)?);
        }
        Ok(v)
    }
    fn row(&mut self, row: u32) -> Result<Row> {
        let mut r = Row::default();
        for c in &self.input.columns {
            poll(Step::Group, self.cancel)?;
            if matches!(&c.role, Role::Custom(x) if !x.selected) {
                continue;
            }
            let v = self.read(row, c.offset, &c.role, &c.source)?;
            match &c.role {
                Role::Name => r.name = v,
                Role::Bit => r.bit = v,
                Role::Address => r.address = v,
                Role::Value => r.value = v,
                Role::Option => r.option = v,
                Role::Description => r.description = v,
                Role::Custom(x) => {
                    if v.present() {
                        r.extras
                            .push((self.fields[&c.offset].clone(), x.level.clone(), v))
                    }
                }
            }
        }
        if let Some(offset) = self.input.data_offset {
            r.value = self.read(row, offset, &Role::Value, &Source::Display)?;
        }
        Ok(r)
    }
    fn review(
        &mut self,
        target: &str,
        column: Column,
        reason: &'static str,
        evidence: Vec<String>,
        candidate: Option<Choice>,
    ) -> Result<String> {
        poll(Step::Rules, self.cancel)?;
        if self.out.table.reviews.len() >= self.out.request.max_reviews.min(8192) {
            return Err(Failure::Limit("reviews"));
        }
        self.out.charge(640 + 64 * evidence.len())?;
        let id = format!("r{}", self.out.table.reviews.len());
        self.out.table.reviews.push(Review {
            id: id.clone(),
            target: Some(target.into()),
            batch: self.batch.clone(),
            status: Status::Pending,
            reason: reason.into(),
            column,
            evidence,
            candidate: candidate.map(Candidate::Option),
        });
        Ok(id)
    }
    fn baselines(
        &mut self,
        f: &Feature,
        c: Option<&Choice>,
        values: Vec<(Column, &FieldValue)>,
    ) -> Result<Vec<Baseline>> {
        if !f.mapping_complete() {
            return Ok(vec![]);
        }
        let mut rows = vec![];
        for (column, v) in values {
            let Some(source) = v.baseline_source else {
                continue;
            };
            self.out.charge(
                384 + f.segments.len() * 512
                    + match &self.out.table.evidence[source].stored {
                        SourceValue::Text(s) | SourceValue::Number(s) | SourceValue::Error(s) => {
                            s.len()
                        }
                        _ => 0,
                    }
                    + c.map_or(0, |c| c.rule.raw.len() + c.rule.bits.len()),
            )?;
            rows.push(Baseline {
                batch: self.batch.clone(),
                target: c.map_or(&f.id, |c| &c.id).clone(),
                column,
                value: self.out.table.evidence[source].stored.clone(),
                key: Key {
                    segments: f.segments.clone(),
                    rule: c.map(|x| x.rule.clone()),
                },
            });
        }
        Ok(rows)
    }
}

impl Reader<'_> {
    fn assignment(&self, role: Role) -> &Assignment {
        // The complete set of roles is checked before visiting any row.
        self.input.columns.iter().find(|c| c.role == role).unwrap()
    }
    fn begin(
        &mut self,
        row: u32,
        r: &Row,
        address: Option<String>,
        paired: Option<&Pairing>,
    ) -> Result<(Feature, Vec<Baseline>)> {
        if r.name.text.trim().is_empty() || r.name.issue.is_some() {
            return Err(self.error(row, Role::Name, "confirm name"));
        }
        let id = format!("{}f{row}", self.batch);
        let (bits, ordered) = self.source_bits(row, &r.bit)?;
        let count = bits.len() as u16;
        let width = if r.bit.issue.is_none() {
            Some(count)
        } else {
            None
        };
        let target_bits = if let Some(pair) = paired {
            if pair.group.trim().is_empty() || width.is_none() || address.is_none() {
                return Err(self.error(row, Role::Bit, "pairing"));
            }
            Some(pair.targets.clone())
        } else if ordered && width.is_some() {
            Some((0..count).rev().collect())
        } else {
            None
        };
        let seg = Segment {
            space: self.input.space.id.clone(),
            address,
            source_bits: bits,
            target_bits,
        };
        let mut f = Feature {
            id,
            name: r.name.text.clone(),
            description: String::new(),
            width,
            segments: vec![seg],
            options: vec![],
            extra: Extra::new(),
            evidence: r.mapping_links(),
        };
        if !f.mapping_complete() {
            let reason =
                r.bit
                    .issue
                    .or(r.address.issue)
                    .unwrap_or(if f.segments[0].address.is_none() {
                        "address"
                    } else {
                        "bit-order"
                    });
            self.review(&f.id, Column::Mapping, reason, f.evidence.clone(), None)?;
        }
        let mut values = vec![(Column::Name, &r.name), (Column::Mapping, &r.address)];
        for (field, level, v) in &r.extras {
            if *level != Level::Feature {
                continue;
            }
            f.evidence.extend(v.links());
            let col = Column::Extra(field.clone());
            if let Some(reason) = v.issue {
                self.review(&f.id, col, reason, v.links().collect(), None)?;
            } else {
                f.extra.insert(field.clone(), v.text.clone());
                values.push((col, v));
            }
        }
        let rows = self.baselines(&f, None, values)?;
        Ok((f, rows))
    }
    fn source_bits(&self, row: u32, v: &FieldValue) -> Result<(Vec<u8>, bool)> {
        let valid = self.input.space.valid_bits;
        let mut parsed = parse::bits(&v.text, valid);
        if parsed.is_none() && v.issue == Some("strike") {
            // A struck digit can make the original range unrepresentable.
            // Retain the suggested sources with *unknown* width and order.
            let suggested: String = self.out.table.evidence[v.evidence[0]]
                .runs
                .iter()
                .filter(|x| !x.strike)
                .map(|x| x.text.as_str())
                .collect();
            parsed = parse::bits(&suggested, valid);
        }
        parsed.ok_or_else(|| self.error(row, Role::Bit, "confirm source bits"))
    }

    fn options(&mut self, f: &mut Feature, r: &Row, reason: Option<&'static str>) -> Result<()> {
        let links = r.option_links();
        if links.is_empty() {
            return Ok(());
        }
        if !r.value.present()
            && !r.option.present()
            && r.description.inherited
            && r.extras.is_empty()
        {
            return Ok(());
        }
        let combined = self.input.data_offset.is_some();
        let issue = reason.or(r.value.issue).or(r.option.issue);
        let reason = if f.width.is_none() {
            Some("width")
        } else if !r.value.present()
            || (!combined && (!r.option.present() || r.value.covered != r.option.covered))
        {
            Some("unpaired")
        } else {
            issue
        };
        if let Some(why) = reason {
            self.review(&f.id, Column::NewOption, why, links, None)?;
            return Ok(());
        }
        if combined {
            let mut any = false;
            for line in r.value.text.lines().filter(|s| !s.trim().is_empty()) {
                poll(Step::Rules, self.cancel)?;
                any = true;
                if let Some((value, label)) = parse::data(line) {
                    self.option(
                        f,
                        r,
                        value,
                        label,
                        &self.input.data_radix,
                        Some("data-pair"),
                    )?;
                } else {
                    self.review(&f.id, Column::NewOption, "data-line", links.clone(), None)?;
                }
            }
            if !any {
                self.review(&f.id, Column::NewOption, "data-line", links, None)?;
            }
        } else {
            let radix = self.assignment(Role::Value).radix.clone();
            if r.value.text.contains('/') {
                if let Some(pairs) = parse::pairs(&r.value.text, &r.option.text)? {
                    for (v, name) in pairs {
                        self.option(f, r, v, name, &radix, Some("slash"))?;
                    }
                } else {
                    self.review(&f.id, Column::NewOption, "unpaired", links, None)?;
                }
            } else {
                let why = r.value.covered.then_some("covered");
                self.option(f, r, &r.value.text, &r.option.text, &radix, why)?;
            }
        }
        Ok(())
    }

    fn option(
        &mut self,
        f: &mut Feature,
        r: &Row,
        value: &str,
        label: &str,
        radix: &Radix,
        why: Option<&'static str>,
    ) -> Result<()> {
        poll(Step::Rules, self.cancel)?;
        self.out.charge(
            640 + value.len()
                + label.len()
                + r.description.text.len()
                + r.extras.iter().map(|x| x.2.text.len()).sum::<usize>(),
        )?;
        let links = r.option_links();
        let Some(rule) = parse::rule(value, radix, f.width.unwrap(), r.value.numeric)
            .filter(|_| !label.trim().is_empty())
        else {
            self.review(&f.id, Column::NewOption, "rule", links, None)?;
            return Ok(());
        };
        let why = why.or_else(|| (rule.kind == RuleKind::Pattern).then_some("pattern"));
        let mut c = Choice {
            id: format!(
                "{}o{}r{}",
                f.id,
                f.options.len(),
                self.out.table.reviews.len()
            ),
            name: label.into(),
            description: String::new(),
            rule,
            extra: Extra::new(),
            evidence: links.clone(),
        };
        let mut values = vec![
            (Column::Rule, &r.value),
            (
                Column::Name,
                if self.input.data_offset.is_some() {
                    &r.value
                } else {
                    &r.option
                },
            ),
        ];
        let mut problems = vec![];
        if r.description.present() {
            if let Some(reason) = r.description.issue {
                problems.push((Column::Description, reason, &r.description));
            } else {
                c.description = r.description.text.clone();
                values.push((Column::Description, &r.description));
            }
        }
        for (field, level, v) in &r.extras {
            if *level != Level::Option {
                continue;
            }
            let col = Column::Extra(field.clone());
            if let Some(reason) = v.issue {
                problems.push((col, reason, v));
            } else {
                c.extra.insert(field.clone(), v.text.clone());
                values.push((col, v));
            }
        }
        let rows = self.baselines(f, Some(&c), values)?;
        if let Some(why) = why {
            // A new-option review has no active field target yet. Keep each
            // exception as a separate source issue even if the pair is adopted.
            for (_, reason, v) in problems {
                self.review(&f.id, Column::NewOption, reason, v.links().collect(), None)?;
            }
            let id = self.review(&f.id, Column::NewOption, why, links, Some(c))?;
            self.out.deferred.insert(id, rows);
        } else {
            for (column, reason, v) in problems {
                self.review(&c.id, column, reason, v.links().collect(), None)?;
            }
            self.out.table.baselines.extend(rows);
            f.options.push(c);
        }
        Ok(())
    }
}

impl Reader<'_> {
    fn groups(&mut self) -> Result<()> {
        let area = self.input.area;
        let mut features: Vec<Feature> = vec![];
        let mut paired = BTreeMap::new();
        let mut current: Option<usize> = None;
        let mut carry = None;
        let mut segment_source = None;
        let mut reported_conflict = None;
        let mut pairing = false;
        let mut applied = 0;
        let mut start = 0;
        let mut confirmed = 0;
        for row in area.range.first.row..=area.range.last.row {
            poll(Step::Group, self.cancel)?;
            if self.input.excluded_rows.contains(&row) {
                current = None;
                carry = None;
                continue;
            }
            let r = self.row(row)?;
            let blank = !r.address.present()
                && !r.bit.present()
                && !r.name.present()
                && r.option_links().is_empty()
                && r.extras.is_empty();
            let header = header_role(&r.address.text) == Some(Role::Address)
                && header_role(&r.bit.text) == Some(Role::Bit)
                && header_role(&r.name.text) == Some(Role::Name);
            if blank || header {
                current = None;
                carry = None;
                continue;
            }
            let pair = self.input.pairings.get(&row);
            let addr = self.assignment(Role::Address);
            // Keep the origin even when the cached value or radix is unknown.
            // Two unresolved cells are not proof of the same address.
            if let Some(&origin) = r.address.evidence.first() {
                let parsed = if r.address.issue.is_none() {
                    parse::address(
                        &r.address.text,
                        r.address.address_base.as_ref().unwrap_or(&addr.radix),
                    )
                } else {
                    None
                };
                carry = Some((origin, parsed));
            } else if addr.blank != Blank::CarryWithinBlock {
                carry = None;
            }
            let source = carry.as_ref().map(|(origin, _)| *origin);
            let address = carry.as_ref().and_then(|(_, value)| value.clone());
            let mut why = None;
            let new_bit = r.bit.present() && !r.bit.inherited && !r.bit.covered;
            let new_name = r.name.present() && !r.name.inherited && !r.name.covered;
            if current.is_none() || new_bit || new_name || pair.is_some() {
                let (mut f, baselines) = self.begin(row, &r, address, pair)?;
                start = row;
                segment_source = source;
                reported_conflict = None;
                pairing = pair.is_some();
                let idx = if let Some(pair) = pair {
                    applied += 1;
                    if let Some(&(idx, _)) = paired.get(&pair.group) {
                        let prev: &mut Feature = &mut features[idx];
                        if f.name != prev.name
                            || r.extras
                                .iter()
                                .any(|(_, level, _)| *level == Level::Feature)
                        {
                            return Err(self.error(row, Role::Name, "segment mismatch"));
                        }
                        prev.segments.append(&mut f.segments);
                        prev.evidence.append(&mut f.evidence);
                        prev.width = Some(
                            prev.width
                                .unwrap()
                                .checked_add(f.width.unwrap())
                                .ok_or(Failure::Limit("width"))?,
                        );
                        idx
                    } else {
                        paired.insert(&pair.group, (features.len(), baselines));
                        features.push(f);
                        features.len() - 1
                    }
                } else {
                    self.out.table.baselines.extend(baselines);
                    features.push(f);
                    features.len() - 1
                };
                current = Some(idx);
            } else if let Some(idx) = current {
                let f = &mut features[idx];
                let covered = r.bit.covered || r.name.covered || r.address.covered;
                let conflict = source.is_some()
                    && (address != f.segments.last().unwrap().address
                        || (address.is_none() && source != segment_source));
                if covered || conflict {
                    // One mapping issue per conflicting source, but every
                    // affected option needs its own review.
                    if covered || reported_conflict != source {
                        let mut links = r.mapping_links();
                        if !r.address.present()
                            && let Some(origin) = source
                        {
                            links.push(self.out.table.evidence[origin].id.clone());
                        }
                        self.review(&f.id, Column::Mapping, "covered-mapping", links, None)?;
                        reported_conflict = source;
                    }
                    f.segments.last_mut().unwrap().target_bits = None;
                    why = Some("mapping-conflict");
                } else if !r.bit.inherited
                    || !r.name.inherited
                    || (!r.address.present() && address.is_none())
                {
                    if self.input.continuations.get(&row) == Some(&start) {
                        confirmed += 1;
                    } else {
                        why = Some("ownership");
                    }
                }
                for (field, level, v) in &r.extras {
                    if *level == Level::Feature && !v.inherited {
                        self.review(
                            &f.id,
                            Column::Extra(field.clone()),
                            v.issue.unwrap_or("feature-field"),
                            v.links().collect(),
                            None,
                        )?;
                    }
                }
            }
            let f = &mut features[current.unwrap()];
            if pairing {
                why = Some("segment-option")
            }
            self.options(f, &r, why)?;
        }
        if confirmed != self.input.continuations.len() {
            return Err(Failure::Invalid("continuation"));
        }
        if applied != self.input.pairings.len() {
            return Err(Failure::Invalid("unused pairing"));
        }
        if features.is_empty() {
            return Err(Failure::Invalid("empty area"));
        }
        // Only the confirmed composite has a usable key. Shared merge
        // starts need one reference even when used by several segments.
        for (idx, rows) in paired.into_values() {
            let f = &mut features[idx];
            let mut seen = BTreeSet::new();
            f.evidence.retain(|id| seen.insert(id.clone()));
            if f.mapping_complete() {
                for mut baseline in rows {
                    poll(Step::Group, self.cancel)?;
                    self.out.charge(512 * (f.segments.len() - 1))?;
                    baseline.key.segments.clone_from(&f.segments);
                    self.out.table.baselines.push(baseline);
                }
            }
        }
        let incomplete: BTreeSet<_> = features
            .iter()
            .filter(|f| !f.mapping_complete())
            .flat_map(|f| std::iter::once(&f.id).chain(f.options.iter().map(|c| &c.id)))
            .collect();
        self.out
            .table
            .baselines
            .retain(|v| !incomplete.contains(&v.target));
        for r in &self.out.table.reviews {
            if r.target.as_ref().is_some_and(|id| incomplete.contains(id)) {
                self.out.deferred.remove(&r.id);
            }
        }
        self.out.table.features.extend(features);
        Ok(())
    }
}

pub(super) fn append(
    out: &mut Preview,
    book: &Workbook,
    input: &Input,
    index: usize,
    cancel: Cancel,
) -> Result<()> {
    let Area {
        sheet, range: r, ..
    } = input.area;
    let scan = inspect(book, input.area, cancel)?;
    let region = format!("region{index}");
    let batch = format!("batch{index}");
    let mut fields = BTreeMap::new();
    let mut offsets = BTreeSet::new();
    let mut roles = vec![];
    for c in &input.columns {
        poll(Step::Columns, cancel)?;
        let Some(column) = scan.columns.get(c.offset as usize) else {
            return Err(Failure::Invalid("column offset"));
        };
        if !offsets.insert(c.offset)
            || (input.area.header.is_some() && !column.header.eq_ignore_ascii_case(c.header.trim()))
        {
            return Err(Failure::Invalid("column header"));
        }
        if c.role == Role::Bit && !matches!(c.radix, Radix::Auto | Radix::Decimal) {
            return Err(Failure::Invalid("bit index radix"));
        }
        if c.blank != Blank::Empty && c.role != Role::Address {
            return Err(Failure::Invalid("blank"));
        }
        if let Role::Custom(x) = &c.role {
            if x.selected {
                let id = format!("field{}", out.table.fields.len());
                out.table.fields.push(Field {
                    id: id.clone(),
                    title: x.title.clone(),
                    level: x.level.clone(),
                });
                fields.insert(c.offset, id);
            }
        } else {
            if roles.contains(&c.role) {
                return Err(Failure::Invalid("duplicate role"));
            }
            roles.push(c.role.clone());
        }
    }
    if ![Role::Address, Role::Name, Role::Bit]
        .iter()
        .all(|r| roles.contains(r))
        || !match input.data_offset {
            None => roles.contains(&Role::Value) && roles.contains(&Role::Option),
            Some(o) => {
                !roles.contains(&Role::Value)
                    && !roles.contains(&Role::Option)
                    && !offsets.contains(&o)
                    && o < scan.columns.len() as u32
            }
        }
    {
        return Err(Failure::Invalid("required roles"));
    }
    let valid_rows = r.first.row..=r.last.row;
    if input
        .excluded_rows
        .iter()
        .chain(input.pairings.keys())
        .any(|row| !valid_rows.contains(row))
    {
        return Err(Failure::Invalid("row"));
    }
    out.table.regions.push(Region {
        id: region.clone(),
        label: format!("{} {}", book.sheets()[sheet].name, range(r)),
    });
    out.table.batches.push(Batch {
        id: batch.clone(),
        region,
        sheet: book.sheets()[sheet].name.clone(),
        range: range(r),
        selected_fields: fields.values().cloned().collect(),
    });
    let mut reader = Reader {
        out,
        input,
        selection: scan.data,
        batch,
        fields,
        seen: BTreeMap::new(),
        cancel,
    };
    reader.groups()?;
    let address_col = r.first.col + reader.assignment(Role::Address).offset;
    if !input
        .address_choices
        .keys()
        .all(|p| p.col == address_col && reader.seen.contains_key(p))
    {
        return Err(Failure::Invalid("unused address choice"));
    }
    if !input
        .corrections
        .keys()
        .all(|p| reader.seen.contains_key(p))
    {
        return Err(Failure::Invalid("unused correction"));
    }
    Ok(())
}
