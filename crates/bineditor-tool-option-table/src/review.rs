//! Offline review of an already validated Table. The caller owns a disposable
//! copy and publishes it only after full validation and history admission.
use crate::*;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Adopt,
    KeepSource,
    ConfirmCurrent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLink {
    pub target: String,
    pub column: Column,
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub id: String,
    pub outcome: Outcome,
    /// Explicitly confirmed source cells, not inferred from a path or names.
    pub sources: Vec<SourceLink>,
}

pub fn feature_for<'a>(table: &'a Table, review: &Review) -> Option<&'a Feature> {
    let target = review.target.as_ref()?;
    table
        .features
        .iter()
        .find(|f| &f.id == target || f.options.iter().any(|c| &c.id == target))
}

pub fn limited(table: &Table, review: &Review) -> bool {
    review.status == Status::Pending && matches!(review.column, Column::Mapping | Column::Rule)
        || review.status == Status::Pending
            && feature_for(table, review).is_some_and(|f| f.width.is_none())
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Summary {
    pub pending: usize,
    pub affected: usize,
    pub limited: usize,
}
pub fn summary(table: &Table) -> Summary {
    let mut features = HashSet::new();
    let mut unavailable = HashSet::new();
    let mut pending = 0;
    let owner: std::collections::HashMap<_, _> = table
        .features
        .iter()
        .flat_map(|f| {
            std::iter::once((f.id.as_str(), f))
                .chain(f.options.iter().map(move |c| (c.id.as_str(), f)))
        })
        .collect();
    for r in &table.reviews {
        if r.status != Status::Pending {
            continue;
        }
        pending += 1;
        if let Some(f) = r.target.as_deref().and_then(|id| owner.get(id)) {
            features.insert(&f.id);
            if matches!(r.column, Column::Mapping | Column::Rule) || f.width.is_none() {
                unavailable.insert(&f.id);
            }
        }
    }
    Summary {
        pending,
        affected: features.len(),
        limited: unavailable.len(),
    }
}

/// Bulk review may add unambiguous proposals and ordinary supplementary
/// text; names, rules or mappings require an independent confirmation.
pub fn batchable(table: &Table, review: &Review) -> bool {
    review.status == Status::Pending
        && match (&review.column, &review.candidate) {
            (Column::NewFeature, Some(Candidate::Feature(_)))
            | (Column::NewOption, Some(Candidate::Option(_))) => true,
            (
                Column::Description | Column::Extra(_),
                Some(Candidate::Value(SourceValue::Text(v))),
            ) => {
                if v.is_empty() {
                    return false;
                }
                let Some(f) = feature_for(table, review) else {
                    return false;
                };
                let choice = f
                    .options
                    .iter()
                    .find(|c| review.target.as_ref() == Some(&c.id));
                let current = match &review.column {
                    Column::Description => Some(choice.map_or(&f.description, |c| &c.description)),
                    Column::Extra(id) => choice.map_or(&f.extra, |c| &c.extra).get(id),
                    _ => None,
                };
                current == Some(v)
                    || current.is_none()
                    || table.baselines.iter().any(|b| {
                        review.target.as_ref() == Some(&b.target)
                            && b.column == review.column
                            && text_value(&b.value).is_ok_and(|x| current.is_some_and(|c| *c == x))
                    })
            }
            _ => false,
        }
}

pub fn can_keep_source(review: &Review) -> bool {
    if review.status != Status::Pending {
        return false;
    }
    match review.column {
        // A mapping or active rule remains unavailable until the user
        // explicitly confirms a complete correction. Hiding its evidence
        // cannot turn an unresolved interpretation into an active one.
        Column::Mapping | Column::Rule => false,
        _ => true,
    }
}
pub fn can_adopt(review: &Review) -> bool {
    review.status == Status::Pending
        && !matches!(
            &review.candidate,
            Some(Candidate::Value(
                SourceValue::Missing | SourceValue::Error(_)
            )) | None
        )
}

pub fn can_confirm(table: &Table, review: &Review) -> bool {
    if review.status != Status::Pending
        || review.target.is_none()
        || matches!(review.column, Column::NewFeature | Column::NewOption)
    {
        return false;
    }
    let Some(f) = feature_for(table, review) else {
        return false;
    };
    match &review.column {
        Column::Mapping => f.mapping_complete(),
        Column::Extra(id) => {
            if review.target.as_ref() == Some(&f.id) {
                f.extra.contains_key(id)
            } else {
                f.options
                    .iter()
                    .find(|c| review.target.as_ref() == Some(&c.id))
                    .is_some_and(|c| c.extra.contains_key(id))
            }
        }
        _ => true,
    }
}

fn text_value(value: &SourceValue) -> Result<String> {
    Ok(match value {
        SourceValue::Text(s) | SourceValue::Number(s) => s.clone(),
        SourceValue::Boolean(v) => v.to_string(),
        _ => return Err(Error::Invalid("reviews.candidate")),
    })
}

fn append_evidence(target: &mut Vec<String>, extra: &[String]) {
    for id in extra {
        if !target.contains(id) {
            target.push(id.clone());
        }
    }
}

fn adopt_field(table: &mut Table, r: &Review) -> Result<()> {
    let id = r
        .target
        .as_deref()
        .ok_or(Error::Invalid("reviews.target"))?;
    let feature = table
        .features
        .iter_mut()
        .find(|f| f.id == id || f.options.iter().any(|c| c.id == id))
        .ok_or(Error::Invalid("reviews.target"))?;
    match (&r.column, &r.candidate) {
        (Column::Mapping, Some(Candidate::Mapping(segments))) => {
            check(
                feature.id == id
                    && segments
                        .iter()
                        .all(|s| s.address.is_some() && s.target_bits.is_some()),
                "segments.address",
            )?;
            let width: usize = segments.iter().map(|s| s.source_bits.len()).sum();
            feature.width = Some(u16::try_from(width).map_err(|_| Error::Limit("width"))?);
            feature.segments.clone_from(segments);
            append_evidence(&mut feature.evidence, &r.evidence);
        }
        (Column::Rule, Some(Candidate::Rule(rule))) => {
            let choice = feature
                .options
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or(Error::Invalid("reviews.target"))?;
            choice.rule.clone_from(rule);
            append_evidence(&mut choice.evidence, &r.evidence);
        }
        (column, Some(Candidate::Value(value))) => {
            let (name, description, extra, evidence) = if feature.id == id {
                (
                    &mut feature.name,
                    &mut feature.description,
                    &mut feature.extra,
                    &mut feature.evidence,
                )
            } else {
                let choice = feature
                    .options
                    .iter_mut()
                    .find(|c| c.id == id)
                    .ok_or(Error::Invalid("reviews.target"))?;
                (
                    &mut choice.name,
                    &mut choice.description,
                    &mut choice.extra,
                    &mut choice.evidence,
                )
            };
            let value = text_value(value)?;
            match column {
                Column::Name => *name = value,
                Column::Description => *description = value,
                Column::Extra(id) => {
                    extra.insert(id.clone(), value);
                }
                _ => return Err(Error::Invalid("reviews.column")),
            }
            append_evidence(evidence, &r.evidence);
        }
        _ => return Err(Error::Invalid("reviews.candidate")),
    }
    Ok(())
}

// The v1 saved Table does not carry column assignments/deferred baselines.
// Only a previously confirmed, identical structural key can establish the
// parent of an addition; never use the current (possibly manually changed)
// mapping in place of a missing source key.
fn original_key(table: &Table, feature: &Feature, batch: &str) -> Option<Key> {
    let mut keys = table
        .baselines
        .iter()
        .filter(|b| b.batch == batch && b.target == feature.id && b.key.rule.is_none());
    let key = &keys.next()?.key;
    (key.segments == feature.segments && keys.all(|b| b.key == *key)).then(|| key.clone())
}

fn original_target_key(table: &Table, feature: &Feature, target: &str, batch: &str) -> Option<Key> {
    if target == feature.id {
        return original_key(table, feature, batch);
    }
    let choice = feature.options.iter().find(|c| c.id == target)?;
    let mut keys = table
        .baselines
        .iter()
        .filter(|b| b.batch == batch && b.target == target);
    let key = &keys.next()?.key;
    (key.segments == feature.segments
        && key.rule.as_ref() == Some(&choice.rule)
        && keys.all(|b| b.key == *key))
    .then(|| key.clone())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceField {
    pub target: String,
    pub column: Column,
    pub value: String,
    pub evidence: Vec<String>,
    /// A unique same-batch role and exact-value match with a proven key.
    pub inferred: Option<String>,
}

// Source ownership is independent of the usable, corrected current value.
// A real formula (even without a cache) or error cell may supply original
// provenance; an absent literal never may. Only usable values can be inferred
// from a displayed/stored match; exceptional sources need explicit selection.
fn has_original(e: &Evidence) -> bool {
    e.stored != SourceValue::Missing || e.cache == Cache::Missing
}
fn usable_value(e: &Evidence) -> bool {
    !matches!(e.stored, SourceValue::Missing | SourceValue::Error(_))
}
fn exact_value(e: &Evidence, text: &str) -> bool {
    usable_value(e) && (e.display == text || text_value(&e.stored).is_ok_and(|s| s == text))
}
fn choice_fields(c: &Choice) -> Vec<(String, Column, String)> {
    let mut fields = vec![
        (c.id.clone(), Column::Name, c.name.clone()),
        (c.id.clone(), Column::Rule, c.rule.raw.clone()),
    ];
    fields.push((c.id.clone(), Column::Description, c.description.clone()));
    fields.extend(
        c.extra
            .iter()
            .map(|(id, value)| (c.id.clone(), Column::Extra(id.clone()), value.clone())),
    );
    fields
}
fn feature_fields(f: &Feature) -> Vec<(String, Column, String)> {
    let mut fields = vec![(f.id.clone(), Column::Name, f.name.clone())];
    if f.segments.len() == 1
        && let Some(address) = &f.segments[0].address
    {
        fields.push((f.id.clone(), Column::Mapping, address.clone()));
    }
    fields.push((f.id.clone(), Column::Description, f.description.clone()));
    fields.extend(
        f.extra
            .iter()
            .map(|(id, value)| (f.id.clone(), Column::Extra(id.clone()), value.clone())),
    );
    fields.extend(f.options.iter().flat_map(choice_fields));
    fields
}

fn column_name(cell: &str) -> &str {
    let end = cell
        .bytes()
        .position(|b| !b.is_ascii_alphabetic())
        .unwrap_or(cell.len());
    &cell[..end]
}

/// Show explicit evidence choices only when a trustworthy structure key is
/// present. Unselected custom fields and unowned manually added values are
/// never assigned source ownership. A source association can be left blank.
pub fn source_fields(table: &Table, r: &Review) -> Vec<SourceField> {
    if r.status != Status::Pending {
        return vec![];
    }
    let Some(batch) = table.batches.iter().find(|b| b.id == r.batch) else {
        return vec![];
    };
    let (fields, parent, links) = match &r.candidate {
        Some(Candidate::Option(c)) => {
            let Some(f) = feature_for(table, r) else {
                return vec![];
            };
            if original_key(table, f, &r.batch).is_none() {
                return vec![];
            }
            (choice_fields(c), Some(f), c.evidence.as_slice())
        }
        // The proposed structure itself carries the original key.
        Some(Candidate::Feature(f)) if f.mapping_complete() => {
            (feature_fields(f), None, f.evidence.as_slice())
        }
        _ => {
            let Some(f) = feature_for(table, r) else {
                return vec![];
            };
            let Some(target) = r.target.as_ref() else {
                return vec![];
            };
            if original_target_key(table, f, target, &r.batch).is_none()
                || table
                    .baselines
                    .iter()
                    .any(|b| b.target == *target && b.column == r.column)
                || matches!(
                    r.column,
                    Column::NewFeature | Column::NewOption | Column::Mapping | Column::Rule
                )
            {
                return vec![];
            }
            let choice = f.options.iter().find(|c| c.id == *target);
            let value = if let Some(Candidate::Value(value)) = &r.candidate {
                text_value(value).ok()
            } else {
                match &r.column {
                    Column::Name => Some(choice.map_or(&f.name, |c| &c.name).clone()),
                    Column::Description => {
                        Some(choice.map_or(&f.description, |c| &c.description).clone())
                    }
                    Column::Extra(id) => choice.map_or(&f.extra, |c| &c.extra).get(id).cloned(),
                    _ => None,
                }
            };
            let Some(value) = value else { return vec![] };
            (
                vec![(target.clone(), r.column.clone(), value)],
                Some(f),
                r.evidence.as_slice(),
            )
        }
    };
    let evidence_by_id: HashMap<_, _> = table.evidence.iter().map(|e| (e.id.as_str(), e)).collect();
    let links_by_target: HashMap<_, _> = table
        .features
        .iter()
        .flat_map(|f| {
            std::iter::once((f.id.as_str(), f.evidence.as_slice())).chain(
                f.options
                    .iter()
                    .map(|c| (c.id.as_str(), c.evidence.as_slice())),
            )
        })
        .collect();
    let unresolved: HashSet<_> = table
        .reviews
        .iter()
        .filter(|other| {
            other.id != r.id
                && other.batch == r.batch
                && other.status == Status::Pending
                && other.candidate.is_none()
        })
        .flat_map(|other| other.evidence.iter().map(String::as_str))
        .collect();
    let proposal = matches!(
        r.candidate,
        Some(Candidate::Option(_) | Candidate::Feature(_))
    );
    let mut out = vec![];
    for (target, column, value) in &fields {
        if matches!(column, Column::Extra(id) if !batch.selected_fields.contains(id)) {
            continue;
        }
        let nested_links = match &r.candidate {
            Some(Candidate::Feature(f)) if target != &f.id => f
                .options
                .iter()
                .find(|c| &c.id == target)
                .map(|c| c.evidence.as_slice()),
            _ => None,
        };
        let ids: BTreeSet<_> = nested_links.map_or_else(
            || r.evidence.iter().chain(links).map(String::as_str).collect(),
            |ids| ids.iter().map(String::as_str).collect(),
        );
        let valid: Vec<_> = ids
            .into_iter()
            .filter_map(|id| evidence_by_id.get(id).copied())
            .filter(|e| e.batch == r.batch && has_original(e))
            .collect();
        // Role corroboration from a previous sibling baseline and its own linked
        // evidence, same batch and same original mapping. Avoid matching just
        // because a displayed cell happens to resemble a name.
        let mut role_columns = BTreeSet::new();
        {
            // Previous same-batch, same-level columns provide a structural
            // role witness. Multiple cells agreeing on a column are fine;
            // different columns are ambiguity, never an inferred source.
            let option_level = match &r.candidate {
                Some(Candidate::Option(_)) => true,
                Some(Candidate::Feature(f)) => target != &f.id,
                _ => parent.is_some_and(|f| target != &f.id),
            };
            for b in table.baselines.iter().filter(|b| {
                b.batch == r.batch && b.column == *column && b.key.rule.is_some() == option_level
            }) {
                let Some(links) = links_by_target.get(b.target.as_str()) else {
                    continue;
                };
                let cols: BTreeSet<_> = links
                    .iter()
                    .filter_map(|id| evidence_by_id.get(id.as_str()).copied())
                    .filter(|e| e.batch == b.batch && has_original(e) && e.stored == b.value)
                    .map(|e| column_name(&e.cell))
                    .collect();
                if cols.len() == 1 {
                    role_columns.extend(cols);
                }
            }
        }
        // A known role excludes other columns. The saved format omits the
        // original role assignments, so ambiguous/unselected evidence is not
        // a license to infer provenance. An absent proposal Description is
        // indistinguishable from an empty current string unless its own source
        // cell and one same-level role can be established.
        let empty_description = *column == Column::Description && value.is_empty() && proposal;
        let own_links = nested_links.unwrap_or(links);
        let valid: Vec<_> = valid
            .into_iter()
            .filter(|e| {
                let proven_role =
                    role_columns.len() == 1 && role_columns.contains(column_name(&e.cell));
                // An unresolved companion source issue is not a confirmed
                // correction. Do not establish its baseline merely by adopting
                // the surrounding proposal. The issue itself remains reviewable.
                if unresolved.contains(e.id.as_str()) {
                    return false;
                }
                if !usable_value(e) {
                    // The current value is already corrected or explicitly
                    // confirmed separately. Only offer the actual original
                    // missing-cache/error cell with an unambiguous role; it is
                    // never a usable current value or an inferred association.
                    proven_role
                        && (!(empty_description
                            || matches!(r.candidate, Some(Candidate::Feature(_))))
                            || own_links.contains(&e.id))
                } else if empty_description {
                    proven_role
                        && own_links.contains(&e.id)
                        && matches!(&e.stored, SourceValue::Text(s) if s.is_empty())
                } else if role_columns.is_empty() {
                    !matches!(column, Column::Extra(_)) && exact_value(e, value)
                } else {
                    role_columns.contains(column_name(&e.cell))
                }
            })
            .collect();
        if empty_description && valid.is_empty() {
            continue;
        }
        let matches = valid
            .iter()
            .filter(|e| {
                exact_value(e, value)
                    && role_columns.len() == 1
                    && role_columns.contains(column_name(&e.cell))
                    && (empty_description
                        || fields
                            .iter()
                            .filter(|(_, col, v)| {
                                !(proposal && *col == Column::Description && v.is_empty())
                                    && exact_value(e, v)
                            })
                            .count()
                            == 1)
            })
            .collect::<Vec<_>>();
        // A real exceptional source in the same role makes provenance
        // ambiguous even if another cell exactly matches the corrected text.
        // Leave that choice explicit instead of locking a guessed baseline.
        let inferred = (matches.len() == 1 && valid.iter().all(|e| usable_value(e)))
            .then(|| matches[0].id.clone());
        out.push(SourceField {
            target: target.clone(),
            column: column.clone(),
            value: value.clone(),
            evidence: valid.into_iter().map(|e| e.id.clone()).collect(),
            inferred,
        });
    }
    out
}

fn source_rows(table: &Table, r: &Review, links: &[SourceLink]) -> Result<Vec<Baseline>> {
    let fields = source_fields(table, r);
    let mut rows = vec![];
    let mut explicit = BTreeSet::new();
    for link in links {
        check(
            fields.iter().any(|f| {
                f.target == link.target
                    && f.column == link.column
                    && link
                        .evidence
                        .as_ref()
                        .is_none_or(|id| f.evidence.contains(id))
                    && f.inferred
                        .as_ref()
                        .is_none_or(|id| link.evidence.as_ref() == Some(id))
            }),
            "reviews.source",
        )?;
        check(
            explicit.insert((&link.target, &link.column)),
            "reviews.source",
        )?;
    }
    for field in fields {
        let choice = links
            .iter()
            .find(|l| l.target == field.target && l.column == field.column)
            .map_or(field.inferred.as_ref(), |l| l.evidence.as_ref());
        let Some(id) = choice else { continue };
        let evidence = table
            .evidence
            .iter()
            .find(|e| &e.id == id)
            .ok_or(Error::Invalid("reviews.source"))?;
        // The same source_fields eligibility controls display and commit.
        // Store the real source type, never the corrected text/default value.
        check(has_original(evidence), "reviews.source")?;
        let key = match &r.candidate {
            Some(Candidate::Option(c)) => {
                let f = feature_for(table, r).ok_or(Error::Invalid("reviews.target"))?;
                Key {
                    segments: original_key(table, f, &r.batch)
                        .ok_or(Error::Invalid("reviews.source"))?
                        .segments,
                    rule: Some(c.rule.clone()),
                }
            }
            Some(Candidate::Feature(f)) => Key {
                segments: f.segments.clone(),
                rule: f
                    .options
                    .iter()
                    .find(|c| c.id == field.target)
                    .map(|c| c.rule.clone()),
            },
            _ => {
                let f = feature_for(table, r).ok_or(Error::Invalid("reviews.target"))?;
                original_target_key(table, f, &field.target, &r.batch)
                    .ok_or(Error::Invalid("reviews.source"))?
            }
        };
        rows.push(Baseline {
            batch: r.batch.clone(),
            target: field.target,
            column: field.column,
            value: evidence.stored.clone(),
            key,
        });
    }
    Ok(rows)
}

/// All decisions are bound to the same candidate snapshot. A single history
/// edit publishes the entire validated copy, or nothing at all.
pub(crate) fn apply(
    table: &mut Table,
    actions: &[Resolution],
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    check(!actions.is_empty(), "reviews.id")?;
    let mut ids = HashSet::new();
    let mut fields = BTreeSet::new();
    let mut prepared = Vec::with_capacity(actions.len());
    for action in actions {
        poll(cancel)?;
        check(ids.insert(&action.id), "reviews.id")?;
        let review = table
            .reviews
            .iter()
            .find(|r| r.id == action.id && r.status == Status::Pending)
            .cloned()
            .ok_or(Error::Invalid("reviews.id"))?;
        if actions.len() > 1 {
            check(
                batchable(table, &review) && action.outcome == Outcome::Adopt,
                "reviews.batch",
            )?;
        }
        if !matches!(review.column, Column::NewFeature | Column::NewOption) {
            check(
                fields.insert((review.target.clone(), review.column.clone())),
                "reviews.batch",
            )?;
        }
        // Establish provenance against the original input, not the order
        // in which other proposals happen to be applied in this batch.
        let rows = if action.outcome == Outcome::KeepSource {
            vec![]
        } else {
            source_rows(table, &review, &action.sources)?
        };
        prepared.push((action, review, rows));
    }
    for (action, review, rows) in prepared {
        poll(cancel)?;
        match action.outcome {
            Outcome::KeepSource => {
                check(
                    action.sources.is_empty() && can_keep_source(&review),
                    "reviews.confirm",
                )?;
                // Final validation still refuses to hide the last mapping
                // issue if it is required for legality of an incomplete item.
                table.resolve_addition(&review.id, Decision::SourceOnly)?;
            }
            Outcome::ConfirmCurrent => {
                check(can_confirm(table, &review), "reviews.confirm")?;
                let id = review
                    .target
                    .as_ref()
                    .ok_or(Error::Invalid("reviews.target"))?;
                let feature = table
                    .features
                    .iter_mut()
                    .find(|f| &f.id == id || f.options.iter().any(|c| &c.id == id))
                    .ok_or(Error::Invalid("reviews.target"))?;
                let evidence = if &feature.id == id {
                    &mut feature.evidence
                } else {
                    &mut feature
                        .options
                        .iter_mut()
                        .find(|c| &c.id == id)
                        .unwrap()
                        .evidence
                };
                append_evidence(evidence, &review.evidence);
                table.reviews.retain(|r| r.id != review.id);
                table.baselines.extend(rows);
            }
            Outcome::Adopt => {
                check(can_adopt(&review), "reviews.candidate")?;
                if matches!(review.column, Column::NewFeature | Column::NewOption) {
                    table.resolve_addition(&review.id, Decision::Adopt)?;
                } else {
                    adopt_field(table, &review)?;
                    table.reviews.retain(|r| r.id != review.id);
                }
                for row in rows {
                    poll(cancel)?;
                    if !table
                        .baselines
                        .iter()
                        .any(|b| b.target == row.target && b.column == row.column)
                    {
                        table.baselines.push(row);
                    }
                }
            }
        }
    }
    table.validate(cancel)
}
