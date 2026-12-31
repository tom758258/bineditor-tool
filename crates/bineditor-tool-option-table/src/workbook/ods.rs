use super::*;

type Styles<'a> = BTreeMap<(&'a str, &'a str), &'a Node>;
pub(super) fn load(
    zip: &mut Package,
    w: &mut Work,
    out: Option<&mut Selection>,
) -> Result<Vec<Sheet>> {
    if zip.bytes("mimetype", w)? != b"application/vnd.oasis.opendocument.spreadsheet" {
        return Err(Unsupported);
    }
    if zip.has("META-INF/manifest.xml") {
        let manifest = zip.xml("META-INF/manifest.xml", "m:manifest", w)?;
        if manifest
            .all("m:file-entry")
            .any(|n| n.child("m:encryption-data").is_some())
        {
            return Err(Encrypted);
        }
    }
    let styles = if zip.has("styles.xml") {
        Some(zip.xml("styles.xml", "o:document-styles", w)?)
    } else {
        None
    };
    let content = package::parse(
        &zip.bytes("content.xml", w)?,
        "o:document-content",
        w,
        out.as_ref().map(|s| s.sheet),
    )?;
    let mut index = Styles::new();
    for doc in styles.iter().chain([&content]) {
        for section in doc
            .children
            .iter()
            .filter(|n| matches!(n.tag.as_str(), "o:styles" | "o:automatic-styles"))
        {
            for style in section.all("s:style") {
                w.style()?;
                index.insert(
                    (style.get("s:family").unwrap_or(""), style.need("s:name")?),
                    style,
                );
            }
        }
    }
    let book = content.one("o:body")?.one("o:spreadsheet")?;
    let mut sheets = vec![];
    for t in book.all("t:table") {
        w.check(Stage::Sheets)?;
        let hidden = off(t)
            || chain(t.get("t:style-name"), "table", &index)
                .unwrap_or_default()
                .iter()
                .find_map(|s| s.child("s:table-properties")?.get("t:display"))
                .is_some_and(|v| matches!(v, "false" | "0"));
        sheets.push(Sheet {
            name: t.need("t:name")?.into(),
            hidden,
        });
    }
    if let Some(out) = out {
        let table = book.all("t:table").nth(out.sheet).ok_or(InvalidSheet)?;
        grid(table, &index, out, w)?;
    }
    Ok(sheets)
}

// Parent names stay in the originating family. Accept unqualified styles
// from minimal producers only when no family-specific definition exists.
fn chain<'a>(
    mut name: Option<&'a str>,
    family: &str,
    styles: &Styles<'a>,
) -> Option<Vec<&'a Node>> {
    let mut chain = Vec::new();
    while let Some(k) = name {
        let &n = styles.get(&(family, k)).or_else(|| styles.get(&("", k)))?;
        if chain.len() == 32 {
            return None;
        }
        chain.push(n);
        name = n.get("s:parent-style-name");
    }
    Some(chain)
}
fn style(name: Option<&str>, family: &str, styles: &Styles, base: Style) -> Style {
    let Some(chain) = chain(name, family, styles) else {
        return Style::unknown();
    };
    let mut result = base;
    for s in chain.into_iter().rev() {
        if let Some(bg) = s
            .child("s:table-cell-properties")
            .and_then(|p| p.get("fo:background-color"))
        {
            result.background = if bg == "transparent" {
                Color::None
            } else {
                rgb(bg)
            };
        }
        if let Some(p) = s.child("s:text-properties") {
            if let Some(fg) = p.get("fo:color") {
                result.foreground = rgb(fg)
            }
            if let Some(line) = p.get("s:text-line-through-style") {
                result.strike = Some(line != "none")
            }
        }
    }
    result
}
fn paragraph(
    n: &Node,
    styles: &Styles,
    base: Style,
    parts: &mut Vec<Fragment>,
    text: &mut String,
    w: &mut Work,
) -> Result<()> {
    let family = if n.tag == "text:p" {
        "paragraph"
    } else {
        "text"
    };
    let current = style(n.get("text:style-name"), family, styles, base);
    for c in &n.children {
        w.check(Stage::Cells)?;
        let s = match c.tag.as_str() {
            "" => c.text.clone(),
            "text:s" => {
                let count = c.count("text:c")? as usize;
                w.text(count)?;
                " ".repeat(count)
            }
            "text:tab" => "\t".into(),
            "text:line-break" => "\n".into(),
            "text:span" | "text:a" => {
                paragraph(c, styles, current, parts, text, w)?;
                continue;
            }
            _ => return Err(Unsupported),
        };
        bound(text.len() + s.len(), w.limits.text, "text")?;
        w.charge(128 + 4 * s.len())?;
        text.push_str(&s);
        parts.push(Fragment {
            text: s,
            style: current,
        });
    }
    Ok(())
}
fn cell(n: &Node, styles: &Styles, default: Option<&str>, w: &mut Work) -> Result<Cell> {
    let style = style(
        n.get("t:style-name").or(default),
        "table-cell",
        styles,
        Style::default(),
    );
    let formula = n.get("t:formula").is_some();
    let mut fragments = vec![];
    let mut text = String::new();
    let mut display = false;
    for key in ["o:string-value", "o:value", "o:date-value", "o:time-value"] {
        if let Some(v) = n.get(key) {
            w.text(v.len())?;
        }
    }
    for p in n.all("text:p") {
        if display {
            w.charge(128)?;
            text.push('\n');
            fragments.push(Fragment {
                text: "\n".into(),
                style,
            })
        }
        display = true;
        paragraph(p, styles, style, &mut fragments, &mut text, w)?;
    }
    w.text(text.len())?;
    let kind = n.get("o:value-type");
    let value = if n.get("calc:value-type") == Some("error") || kind == Some("error") {
        Stored::Error(n.get("o:string-value").unwrap_or(&text).to_owned())
    } else {
        match kind {
            Some("float" | "currency" | "percentage") => match n.get("o:value") {
                Some(v) => number(v)?,
                None if formula => Stored::Blank,
                None => return Err(Xml),
            },
            Some("boolean") => Stored::Bool(n.need("o:boolean-value")?.parse().map_err(|_| Xml)?),
            Some("date") => Stored::Date(n.need("o:date-value")?.into()),
            Some("time") => Stored::Date(n.need("o:time-value")?.into()),
            Some("string") => match n.get("o:string-value") {
                Some(v) => Stored::Text(v.into()),
                None if display || !formula => Stored::Text(text.clone()),
                None => Stored::Blank,
            },
            None if !formula && display => Stored::Text(text.clone()),
            None | Some("void") => Stored::Blank,
            _ => return Err(Unsupported),
        }
    };
    Ok(Cell {
        value,
        formula,
        style,
        fragments,
        display: if display {
            w.charge(128)?;
            Display::Original(text)
        } else {
            Display::Stored
        },
    })
}
fn end(start: u32, count: u32, max: u32) -> Result<u32> {
    start
        .checked_add(count - 1)
        .filter(|v| *v <= max)
        .ok_or(Range)
}
fn off(n: &Node) -> bool {
    matches!(n.get("t:display"), Some("false" | "0"))
}
fn collect<'a>(n: &'a Node, ancestor_hidden: bool, items: &mut Vec<(&'a Node, bool)>) {
    for c in &n.children {
        match c.tag.as_str() {
            "t:table-row" | "t:table-column" => items.push((
                c,
                ancestor_hidden || matches!(c.get("t:visibility"), Some("collapse" | "filter")),
            )),
            "t:table-row-group" | "t:table-column-group" => {
                collect(c, ancestor_hidden || off(c), items)
            }
            "t:table-header-rows"
            | "t:table-header-columns"
            | "t:table-rows"
            | "t:table-columns" => collect(c, ancestor_hidden, items),
            _ => (),
        }
    }
}
fn grid(table: &Node, styles: &Styles, out: &mut Selection, w: &mut Work) -> Result<()> {
    let mut items = vec![];
    collect(table, false, &mut items);
    let (mut row, mut column) = (1, 1);
    let mut columns = vec![];
    let mut blocks = vec![];
    for (n, hidden) in items {
        w.check(Stage::Cells)?;
        if n.tag == "t:table-column" {
            let last = end(column, n.count("t:number-columns-repeated")?, COLS)?;
            columns.push((column, last, n, hidden));
            column = last + 1;
            continue;
        }
        let bottom = end(row, n.count("t:number-rows-repeated")?, ROWS)?;
        if hidden {
            out.hidden_rows
                .extend(row.max(out.area.first.row)..=bottom.min(out.area.last.row))
        }
        let mut col = 1;
        for c in &n.children {
            if !matches!(c.tag.as_str(), "t:table-cell" | "t:covered-table-cell") {
                continue;
            }
            w.check(Stage::Cells)?;
            let right = end(col, c.count("t:number-columns-repeated")?, COLS)?;
            let height = c.count("t:number-rows-spanned")?;
            let width = c.count("t:number-columns-spanned")?;
            if height > 1 || width > 1 {
                for y in row..=bottom {
                    for x in col..=right {
                        out.merge(
                            Rect::new(y, x, end(y, height, ROWS)?, end(x, width, COLS)?)?,
                            w,
                        )?;
                    }
                }
            }
            blocks.push((Rect::new(row, col, bottom, right)?, c, n, hidden));
            col = right + 1;
        }
        row = bottom + 1;
    }
    let needed: BTreeSet<_> = out.cells.keys().map(|p| p.col).collect();
    let mut defaults = BTreeMap::new();
    for (first, last, n, hidden) in columns {
        for &col in needed.range(first..=last) {
            if hidden {
                out.hidden_columns.insert(col);
            }
            if let Some(k) = n.get("t:default-cell-style-name") {
                defaults.insert(col, k);
            }
        }
    }
    // Walk only requested rows, including anchors discovered outside the rectangle.
    let rows: BTreeSet<_> = out.cells.keys().map(|p| p.row).collect();
    for (r, n, parent, hidden) in blocks {
        w.check(Stage::Cells)?;
        w.usage.skipped +=
            u64::from(r.last.row - r.first.row + 1) * u64::from(r.last.col - r.first.col + 1);
        if needed.range(r.first.col..=r.last.col).next().is_none() {
            continue;
        }
        let mut cached = BTreeMap::new();
        for &row in rows.range(r.first.row..=r.last.row) {
            w.check(Stage::Cells)?;
            if hidden {
                out.hidden_rows.insert(row);
            }
            for (p, v) in out.cells.range_mut(
                Position {
                    row,
                    col: r.first.col,
                }..=Position {
                    row,
                    col: r.last.col,
                },
            ) {
                w.check(Stage::Cells)?;
                w.usage.skipped -= 1;
                if n.tag == "t:covered-table-cell"
                    && !out.merges.iter().any(|m| m.contains(*p) && m.first != *p)
                {
                    return Err(Merge(*p));
                }
                let key = parent
                    .get("t:default-cell-style-name")
                    .or_else(|| defaults.get(&p.col).copied());
                if let std::collections::btree_map::Entry::Vacant(slot) = cached.entry(key) {
                    slot.insert(Arc::new(
                        cell(n, styles, key, w)
                            .map_err(|e| if e == Xml { Value(*p) } else { e })?,
                    ));
                }
                *v = cached[&key].clone();
            }
        }
    }
    Ok(())
}
