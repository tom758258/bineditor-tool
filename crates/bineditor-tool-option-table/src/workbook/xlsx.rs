use super::*;
mod styles;
use styles::Styles;

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
fn resolve(base: &str, target: &str) -> Result<String> {
    if target.starts_with("//") || target.contains(['\\', ':', '#', '?']) || target.is_empty() {
        return Err(Relationship);
    }
    let mut path = vec![];
    if !target.starts_with('/') {
        path.extend(base.split('/').filter(|s| !s.is_empty()))
    }
    for s in target.split('/') {
        match s {
            "." | "" => (),
            ".." => {
                path.pop().ok_or(Relationship)?;
            }
            _ => path.push(s),
        }
    }
    Ok(path.join("/"))
}
fn links<'a>(
    doc: &'a Node,
    base: &str,
    w: &mut Work,
) -> Result<BTreeMap<&'a str, (&'a str, String)>> {
    let mut map = BTreeMap::new();
    for n in doc.all("p:Relationship") {
        let id = n.need("Id")?;
        let kind = n.need("Type")?.strip_prefix(REL).unwrap_or("");
        let path = if matches!(
            kind,
            "officeDocument" | "worksheet" | "sharedStrings" | "styles" | "theme"
        ) {
            if n.get("TargetMode").unwrap_or("Internal") != "Internal" {
                return Err(Relationship);
            }
            w.check(Stage::Sheets)?;
            w.charge(128 + base.len() + n.need("Target")?.len())?;
            resolve(base, n.need("Target")?)?
        } else {
            String::new()
        };
        if map.insert(id, (kind, path)).is_some() {
            return Err(Relationship);
        }
    }
    Ok(map)
}
fn single<'a>(links: &'a BTreeMap<&str, (&str, String)>, kind: &str) -> Result<Option<&'a str>> {
    let mut it = links.values().filter(|(k, _)| *k == kind);
    let first = it.next().map(|(_, p)| p.as_str());
    if it.next().is_some() {
        return Err(Relationship);
    }
    Ok(first)
}
// OPC uses separate, ASCII case-insensitive keys for parts and extensions.
// Check the entire declaration list so duplicates never depend on document order.
fn workbook_type(types: &Node, path: &str, w: &mut Work) -> Result<()> {
    let mut overrides = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    for n in &types.children {
        w.check(Stage::Sheets)?;
        let (map, key) = match n.tag.as_str() {
            "ct:Override" => (
                &mut overrides,
                n.need("PartName")?.strip_prefix('/').ok_or(Xml)?,
            ),
            "ct:Default" => (&mut defaults, n.need("Extension")?),
            _ => continue,
        };
        let content = n.need("ContentType")?;
        if key.is_empty() || content.is_empty() {
            return Err(Xml);
        }
        w.charge(128 + key.len())?;
        if map.insert(key.to_ascii_lowercase(), content).is_some() {
            return Err(Relationship);
        }
    }
    w.charge(path.len())?;
    let part = path.to_ascii_lowercase();
    let content = overrides.get(&part).or_else(|| {
        let file = part.rsplit('/').next()?;
        let (_, ext) = file.rsplit_once('.')?;
        defaults.get(ext)
    });
    if content.copied()
        != Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml")
    {
        return Err(Unsupported);
    }
    Ok(())
}
pub(super) fn load(
    zip: &mut Package,
    w: &mut Work,
    out: Option<&mut Selection>,
) -> Result<Vec<Sheet>> {
    let types = zip.xml("[Content_Types].xml", "ct:Types", w)?;
    let root = zip.xml("_rels/.rels", "p:Relationships", w)?;
    let root_links = links(&root, "", w)?;
    let path = single(&root_links, "officeDocument")?.ok_or(Relationship)?;
    workbook_type(&types, path, w)?;
    let book = zip.xml(path, "x:workbook", w)?;
    let (base, file) = path.rsplit_once('/').unwrap_or(("", path));
    let rels = zip.xml(
        format!("{base}/_rels/{file}.rels").trim_start_matches('/'),
        "p:Relationships",
        w,
    )?;
    let parts = links(&rels, base, w)?;
    let mut sheets = vec![];
    let mut paths = vec![];
    let mut seen = BTreeSet::new();
    for s in book.one("x:sheets")?.all("x:sheet") {
        w.check(Stage::Sheets)?;
        let ("worksheet", target) = parts.get(s.need("r:id")?).ok_or(Relationship)? else {
            return Err(Unsupported);
        };
        if !seen.insert(target) {
            return Err(Relationship);
        }
        if !zip.has(target) {
            return Err(MissingPart);
        }
        paths.push(target);
        sheets.push(Sheet {
            name: s.need("name")?.into(),
            hidden: match s.get("state").unwrap_or("visible") {
                "visible" => false,
                "hidden" | "veryHidden" => true,
                _ => return Err(Xml),
            },
        });
    }
    if let Some(out) = out {
        let sheet = zip.xml(paths[out.sheet], "x:worksheet", w)?;
        let theme = single(&parts, "theme")?
            .map(|p| zip.xml(p, "a:theme", w))
            .transpose()?;
        let formats = single(&parts, "styles")?
            .map(|p| zip.xml(p, "x:styleSheet", w))
            .transpose()?;
        let styles = Styles::new(formats.as_ref(), theme.as_ref(), w)?;
        let sst = single(&parts, "sharedStrings")?
            .map(|p| zip.xml(p, "x:sst", w))
            .transpose()?;
        let mut strings = vec![];
        if let Some(sst) = &sst {
            for n in sst.all("x:si") {
                w.usage.strings += 1;
                bound(w.usage.strings, w.limits.strings, "strings")?;
                strings.push(n);
            }
        }
        grid(&sheet, out, &styles, &strings, w)?;
    }
    Ok(sheets)
}
fn pos(s: &str) -> Result<Position> {
    let i = s.bytes().take_while(u8::is_ascii_uppercase).count();
    if i == 0 || i > 3 {
        return Err(Range);
    }
    let col = s[..i]
        .bytes()
        .fold(0, |c, b| c * 26 + u32::from(b - b'A' + 1));
    let row = s[i..].parse().map_err(|_| Range)?;
    let p = Position { row, col };
    if !p.valid() {
        return Err(Range);
    }
    Ok(p)
}
fn grid(
    sheet: &Node,
    out: &mut Selection,
    styles: &Styles,
    strings: &[&Node],
    w: &mut Work,
) -> Result<()> {
    for list in sheet.all("x:mergeCells") {
        for m in list.all("x:mergeCell") {
            let (a, b) = m.need("ref")?.split_once(':').ok_or(Range)?;
            let (a, b) = (pos(a)?, pos(b)?);
            out.merge(Rect::new(a.row, a.col, b.row, b.col)?, w)?;
        }
    }
    let mut columns = BTreeMap::new();
    for group in sheet.all("x:cols") {
        for col in group.all("x:col") {
            col.need("min")?;
            col.need("max")?;
            let first = col.count("min")?;
            let last = col.count("max")?;
            if last > COLS || last < first {
                return Err(Range);
            }
            w.charge((last - first + 1) as usize * 64)?;
            for i in first..=last {
                if yes(col.get("hidden")) {
                    out.hidden_columns.insert(i);
                }
                if let Some(s) = col.get("style") {
                    columns.insert(i, s);
                }
            }
        }
    }
    // Sparse positions and merge anchors start with the same column or
    // workbook default as explicit cells. Index zero can carry formatting.
    let column_style = |col: u32| columns.get(&col).copied().unwrap_or("0");
    let blank = Arc::new(Cell {
        style: styles.lookup(0).0,
        ..Cell::default()
    });
    for (p, slot) in &mut out.cells {
        w.check(Stage::Cells)?;
        match column_style(p.col) {
            "0" => *slot = blank.clone(),
            s => Arc::make_mut(slot).style = styles.lookup(s.parse().map_err(|_| InvalidStyle)?).0,
        }
    }
    let mut row = 0u32;
    for r in sheet.one("x:sheetData")?.all("x:row") {
        w.check(Stage::Cells)?;
        let next = r
            .get("r")
            .map_or(Ok(row + 1), |v| v.parse().map_err(|_| Range))?;
        if next <= row || next > ROWS {
            return Err(Range);
        }
        row = next;
        if yes(r.get("hidden")) {
            out.hidden_rows.insert(row);
        }
        // CT_Row defaults customFormat to false and s to zero independently.
        let row_style = yes(r.get("customFormat")).then(|| r.get("s").unwrap_or("0"));
        if let Some(s) = row_style {
            let style = styles.lookup(s.parse().map_err(|_| InvalidStyle)?).0;
            for (_, slot) in out
                .cells
                .range_mut(Position { row, col: 1 }..=Position { row, col: COLS })
            {
                w.check(Stage::Cells)?;
                Arc::make_mut(slot).style = style;
            }
        }
        let mut col = 0;
        for n in r.all("x:c") {
            w.check(Stage::Cells)?;
            let p = match n.get("r") {
                Some(s) => pos(s)?,
                None => Position { row, col: col + 1 },
            };
            if p.row != row || p.col <= col || !p.valid() {
                return Err(Range);
            }
            col = p.col;
            let Some(slot) = out.cells.get_mut(&p) else {
                w.usage.skipped += 1;
                continue;
            };
            let s = n
                .get("s")
                .or(row_style)
                .unwrap_or_else(|| column_style(col));
            *slot = Arc::new(
                cell(n, s, styles, strings, w).map_err(|e| if e == Xml { Value(p) } else { e })?,
            );
        }
    }
    Ok(())
}
fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}
fn cell(n: &Node, s: &str, styles: &Styles, strings: &[&Node], w: &mut Work) -> Result<Cell> {
    let (style, fmt) = styles.lookup(s.parse().map_err(|_| Xml)?);
    let formula = n.child("x:f").is_some();
    let mut fragments = vec![];
    let raw = n.child("x:v").map(|v| v.text.as_str());
    if n.all("x:v").count() > 1 || n.all("x:f").count() > 1 {
        return Err(Xml);
    }
    let kind = n.get("t").unwrap_or("n");
    if kind == "inlineStr" && raw.is_some() || kind != "inlineStr" && n.child("x:is").is_some() {
        return Err(Xml);
    }
    let value = match (kind, raw) {
        ("inlineStr", _) | ("s", Some(_)) => {
            let item = if kind == "s" {
                strings
                    .get(raw.unwrap().parse::<usize>().map_err(|_| Xml)?)
                    .copied()
                    .ok_or(Xml)?
            } else {
                n.one("x:is")?
            };
            let mut text = String::new();
            for r in &item.children {
                w.check(Stage::Cells)?;
                let (part, font) = match r.tag.as_str() {
                    "x:t" => (&r.text, style),
                    "x:r" => (&r.one("x:t")?.text, styles.font(r.child("x:rPr"), style)),
                    "x:rPh" | "x:phoneticPr" => continue,
                    _ => return Err(Unsupported),
                };
                bound(text.len() + part.len(), w.limits.text, "text")?;
                w.charge(part.len() * 4 + 128)?;
                let part = decode_text(part)?;
                text.push_str(&part);
                fragments.push(Fragment {
                    text: part,
                    style: font,
                });
            }
            w.text(text.len())?;
            Stored::Text(text)
        }
        ("str", Some(v)) => Stored::Text(v.into()),
        ("e", Some(v)) => Stored::Error(v.into()),
        ("b", Some("0" | "false")) => Stored::Bool(false),
        ("b", Some("1" | "true")) => Stored::Bool(true),
        ("d", Some(v)) => Stored::Date(v.into()),
        ("n", Some("")) => Stored::Blank,
        ("n", Some(v)) => number(v)?,
        (_, None) if formula || kind == "n" => Stored::Blank,
        _ => return Err(Xml),
    };
    let display = match &value {
        Stored::Number(s) => styles::format_number(s, fmt),
        _ => Display::Stored,
    };
    Ok(Cell {
        value,
        display,
        formula,
        style,
        fragments,
    })
}

// SpreadsheetML escapes encode UTF-16 units. Consume each token exactly once:
// _x005F_x0041_ denotes the literal _x0041_, not the character A.
fn decode_text(mut input: &str) -> Result<String> {
    fn unit(s: &str) -> Option<u16> {
        let hex = s.strip_prefix("_x")?.get(..5)?.strip_suffix('_')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u16::from_str_radix(hex, 16).ok()
    }
    let mut out = String::with_capacity(input.len());
    while let Some(i) = input.find("_x") {
        out.push_str(&input[..i]);
        input = &input[i..];
        let Some(first) = unit(input) else {
            out.push('_');
            input = &input[1..];
            continue;
        };
        input = &input[7..];
        if (0xd800..=0xdbff).contains(&first) {
            let second = unit(input).ok_or(Xml)?;
            out.push(
                char::decode_utf16([first, second])
                    .next()
                    .unwrap()
                    .map_err(|_| Xml)?,
            );
            input = &input[7..];
        } else {
            out.push(char::from_u32(first.into()).ok_or(Xml)?);
        }
    }
    out.push_str(input);
    Ok(out)
}
