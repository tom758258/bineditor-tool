#[allow(dead_code)]
mod support;
use bineditor_tool_core::safe_output::Reservations;
use bineditor_tool_option_table::workbook::*;
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};
use support::Temp;
use zip::{ZipWriter, write::SimpleFileOptions};

fn pack(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(vec![]));
    for (name, text) in parts {
        let mut options = SimpleFileOptions::default();
        if *name == "mimetype" {
            options = options.compression_method(zip::CompressionMethod::Stored)
        }
        z.start_file(*name, options).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}
const X: &str = r#"<cols><col min="2" max="2" hidden="1"/></cols><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>Start</t></is></c><c r="B1"><v>123</v></c></row>
<row r="2" hidden="1"><c r="A2" t="str"><v>0</v></c><c r="B2"><f t="shared" si="0">0</f><v>0</v></c>
<c r="D2" t="s" s="1"><v>0</v></c><c r="E2" s="1"><v>0.375</v></c>
<c r="F2" t="inlineStr"><is><r><rPr><strike/></rPr><t>5</t></r></is></c>
<c r="ER2" s="2"><v>19</v></c></row>
<row r="3"><c r="A3" t="str"><f/><v/></c><c r="B3"><f t="shared" si="0"/></c><c r="C3"><v>900719925474099312345</v></c></row>
</sheetData><mergeCells><mergeCell ref="A1:A2"/></mergeCells>"#;
fn xlsx(body: &str) -> Vec<u8> {
    with_strings(
        body,
        r#"<si><r><rPr><color rgb="FFFF0000"/></rPr><t>Red</t></r><r><t>&amp;青</t></r></si>"#,
    )
}
const MAIN_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
fn with_strings(body: &str, strings: &str) -> Vec<u8> {
    with_types(
        body,
        strings,
        &format!(r#"<Override PartName="/data/book.xml" ContentType="{MAIN_TYPE}"/>"#),
    )
}
fn with_types(body: &str, strings: &str, types: &str) -> Vec<u8> {
    let x = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let p = "http://schemas.openxmlformats.org/package/2006/relationships";
    let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    pack(&[
        (
            "[Content_Types].xml",
            &format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            &format!(
                r#"<Relationships xmlns="{p}"><Relationship Id="b" Target="data/book.xml" Type="{r}/officeDocument"/></Relationships>"#
            ),
        ),
        (
            "data/book.xml",
            &format!(
                r#"<workbook xmlns="{x}" xmlns:l="{r}"><sheets><sheet name="星" sheetId="1" l:id="a"/><sheet name="Other" sheetId="2" l:id="b" state="hidden"/></sheets></workbook>"#
            ),
        ),
        (
            "data/_rels/book.xml.rels",
            &format!(
                r#"<Relationships xmlns="{p}"><Relationship Id="a" Target="../main.xml" Type="{r}/worksheet"/><Relationship Id="b" Target="/next.xml" Type="{r}/worksheet"/><Relationship Id="c" Target="text.xml" Type="{r}/sharedStrings"/><Relationship Id="d" Target="style.xml" Type="{r}/styles"/><Relationship Id="e" Target="theme.xml" Type="{r}/theme"/></Relationships>"#
            ),
        ),
        (
            "data/text.xml",
            &format!(r#"<sst xmlns="{x}">{strings}</sst>"#),
        ),
        (
            "data/theme.xml",
            r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme><a:dk1><a:srgbClr val="000000"/></a:dk1></a:clrScheme></a:themeElements></a:theme>"#,
        ),
        (
            "data/style.xml",
            &format!(
                r#"<styleSheet xmlns="{x}"><numFmts><numFmt numFmtId="165" formatCode="0.0%"/><numFmt numFmtId="166" formatCode="0000"/></numFmts><fonts><font><strike/><color indexed="23"/></font><font><color rgb="FF114477"/></font></fonts><fills><fill><patternFill patternType="solid"><fgColor theme="1" tint="0.5"/></patternFill></fill></fills><cellXfs><xf fontId="1"/><xf fillId="0" fontId="0" numFmtId="165"/><xf numFmtId="166"/></cellXfs></styleSheet>"#
            ),
        ),
        (
            "main.xml",
            &format!(r#"<worksheet xmlns="{x}">{body}</worksheet>"#),
        ),
        (
            "next.xml",
            &format!(
                r#"<worksheet xmlns="{x}"><sheetData><row><c t="b"><v>1</v></c></row></sheetData></worksheet>"#
            ),
        ),
    ])
}
const O: &str = r##"<t:table-column/><t:table-column t:visibility="collapse"/>
<t:table-row><t:table-cell t:number-rows-spanned="2" o:value-type="string"><v:p>Start</v:p></t:table-cell></t:table-row>
<t:table-row t:visibility="collapse"><t:covered-table-cell o:value-type="string"><v:p>0</v:p></t:covered-table-cell><t:table-cell t:formula="of:=0" o:value-type="float" o:value="0"/><t:table-cell/>
<t:table-cell t:style-name="child" o:value-type="string"><v:p>[<v:span v:style-name="cut">4:</v:span>2]</v:p><v:p>青<v:s v:c="2"/><v:tab/>&amp;</v:p></t:table-cell>
<t:table-cell t:formula="of:=88" o:value-type="float" o:value="88"><v:p>$ 88</v:p></t:table-cell>
<t:table-cell t:formula="of:=0" o:value-type="string"><v:p>0</v:p></t:table-cell>
<t:table-cell t:formula="of:=NA()" o:value-type="string" calc:value-type="error"><v:p>#N/A</v:p></t:table-cell>
<t:table-cell t:formula="of:=1" o:value-type="float" o:value="1"/>
<t:table-cell t:number-columns-repeated="16376"/></t:table-row>
<t:table-row><t:table-cell t:formula="of:=" o:value-type="string" o:string-value=""/><t:table-cell t:formula="of:=1"><v:p>1</v:p></t:table-cell><t:table-cell o:value-type="float" o:value="900719925474099312345"/></t:table-row>
<t:table-row t:number-rows-repeated="1048573"><t:table-cell t:number-columns-repeated="16384"/></t:table-row>"##;
fn ods(body: &str) -> Vec<u8> {
    ods_styles(
        body,
        r##"<s:style s:name="child" s:parent-style-name="base"/><s:style s:name="base"><s:table-cell-properties f:background-color="#888888"/></s:style><s:style s:name="cut"><s:text-properties s:text-line-through-style="solid"/></s:style>"##,
    )
}
fn ods_styles(body: &str, styles: &str) -> Vec<u8> {
    let ns = "urn:oasis:names:tc:opendocument:xmlns";
    pack(&[
        ("mimetype", "application/vnd.oasis.opendocument.spreadsheet"),
        (
            "content.xml",
            &format!(
                r##"<o:document-content xmlns:o="{ns}:office:1.0" xmlns:t="{ns}:table:1.0" xmlns:v="{ns}:text:1.0" xmlns:s="{ns}:style:1.0" xmlns:f="{ns}:xsl-fo-compatible:1.0" xmlns:calc="urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0">
<o:automatic-styles>{styles}
<s:style s:name="off" s:family="table"><s:table-properties t:display="false"/></s:style>
<s:style s:name="off" s:family="text"/></o:automatic-styles>
<o:body><o:spreadsheet><t:table t:name="星">{body}</t:table><t:table t:name="Other" t:style-name="off"><t:table-row><t:table-cell o:value-type="boolean" o:boolean-value="true"/></t:table-row></t:table></o:spreadsheet></o:body></o:document-content>"##
            ),
        ),
    ])
}
fn open(path: &Path, l: Limits) -> Result<Workbook> {
    Workbook::open(path, l, &mut Reservations::default(), &|_| false)
}
fn p(row: u32, col: u32) -> Position {
    Position { row, col }
}
fn sample(b: &Workbook) -> Result<Selection> {
    b.select(0, Rect::new(2, 1, 3, 9)?, &|_| false)
}
#[test]
fn coordinates_values_and_styles() {
    let temp = Temp::new();
    for (bytes, format) in [(xlsx(X), Format::Xlsx), (ods(O), Format::Ods)] {
        let path = temp.path("測 試.bin");
        fs::write(&path, &bytes).unwrap();
        let b = open(&path, Limits::default()).unwrap();
        assert_eq!(b.format(), format);
        assert_eq!(
            b.sheets(),
            [
                Sheet {
                    name: "星".into(),
                    hidden: false
                },
                Sheet {
                    name: "Other".into(),
                    hidden: true
                }
            ]
        );
        let s = sample(&b).unwrap();
        println!("{format:?} {:?}", s.usage);
        assert_eq!(s.usage.cells, 19);
        assert!(s.hidden_columns.contains(&2) && s.hidden_rows.contains(&2));
        let get = |r, c| s.cell(p(r, c)).unwrap();
        assert_eq!(s.merged(p(2, 1)), Some(Rect::new(1, 1, 2, 1).unwrap()));
        assert_eq!(
            s.anchor(p(2, 1)).unwrap().value,
            Stored::Text("Start".into())
        );
        assert!(s.cell(p(1, 2)).is_none());
        assert_eq!(get(2, 1).value, Stored::Text("0".into()));
        assert_eq!(get(2, 2).value, Stored::Number("0".into()));
        assert!(get(2, 2).formula);
        assert_eq!(get(2, 3).value, Stored::Blank);
        assert!(!get(2, 3).formula);
        assert_eq!(get(3, 1).value, Stored::Text("".into()));
        assert!(get(3, 1).formula);
        assert_eq!(get(3, 2).value, Stored::Blank);
        assert!(get(3, 2).formula);
        assert_eq!(
            get(3, 3).value,
            Stored::Number("900719925474099312345".into())
        );
        assert_eq!(
            b.select(1, Rect::new(1, 1, 1, 1).unwrap(), &|_| false)
                .unwrap()
                .cell(p(1, 1))
                .unwrap()
                .value,
            Stored::Bool(true)
        );
        let d = get(2, 4);
        match format {
            Format::Xlsx => {
                assert_eq!(
                    d.style,
                    Style {
                        background: Color::Rgb(0x808080),
                        foreground: Color::Rgb(0x808080),
                        strike: Some(true)
                    }
                );
                assert_eq!(d.fragments[0].style.foreground, Color::Rgb(0xff0000));
                assert_eq!(d.value, Stored::Text("Red&青".into()));
                assert_eq!(get(2, 5).display, Display::Formatted("37.5%".into()));
                assert_eq!(get(2, 6).fragments[0].style.strike, Some(true));
                let far = p(2, 148);
                assert_eq!(far.a1(), "ER2");
                assert_eq!(
                    b.select(0, Rect::new(2, 148, 2, 148).unwrap(), &|_| false)
                        .unwrap()
                        .cell(far)
                        .unwrap()
                        .display,
                    Display::Formatted("0019".into())
                );
            }
            Format::Ods => {
                assert_eq!(d.style.background, Color::Rgb(0x888888));
                assert_eq!(d.fragments[1].style.strike, Some(true));
                assert_eq!(d.value, Stored::Text("[4:2]\n青  \t&".into()));
                assert_eq!(get(2, 5).display, Display::Original("$ 88".into()));
                assert_eq!(get(2, 5).value, Stored::Number("88".into()));
                assert_eq!(get(2, 6).value, Stored::Text("0".into()));
                assert_eq!(get(2, 7).value, Stored::Error("#N/A".into()));
                assert_eq!(get(2, 8).value, Stored::Number("1".into()));
                for (row, col) in [(4, 1), (5000, 900), (1048576, 16384)] {
                    let t = b
                        .select(0, Rect::new(row, col, row, col).unwrap(), &|_| false)
                        .unwrap();
                    assert_eq!(t.usage.cells, 1);
                    assert!(t.usage.skipped > 17_000_000_000);
                }
            }
        }
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn limits_and_cancellation() {
    let temp = Temp::new();
    let path = temp.path("source.xlsx");
    let bytes = xlsx(X);
    fs::write(&path, &bytes).unwrap();
    let run = |l| sample(&open(&path, l)?);
    let u = run(Limits::default()).unwrap().usage;
    macro_rules! edge {
        ($key:ident,$actual:expr) => {
            for cap in [$actual - 1, $actual, $actual + 1] {
                let r = run(Limits {
                    $key: cap,
                    ..Default::default()
                });
                if cap < $actual {
                    assert_eq!(r.unwrap_err(), Failure::Limit(stringify!($key)))
                } else {
                    r.unwrap();
                }
            }
        };
    }
    edge!(source, u.source);
    edge!(entries, u.entries);
    edge!(inflated, u.inflated);
    edge!(depth, u.depth);
    edge!(event, u.event);
    edge!(text, u.text);
    edge!(strings, u.strings);
    edge!(styles, u.styles);
    edge!(merges, u.merges);
    edge!(cells, u.cells);
    edge!(budget, u.charged);
    let mut reserved = Reservations::default();
    assert!(matches!(
        Workbook::open(&path, Limits::default(), &mut reserved, &|s| s
            == Stage::Sheets),
        Err(Failure::Cancelled)
    ));
    let b = Workbook::open(&path, Limits::default(), &mut reserved, &|_| false).unwrap();
    assert!(b.version().check_destination(&reserved).is_err());
    for stage in [
        Stage::Source,
        Stage::Directory,
        Stage::Inflate,
        Stage::Xml,
        Stage::Cells,
        Stage::Verify,
        Stage::Deliver,
    ] {
        assert_eq!(
            b.select(0, Rect::new(2, 1, 3, 9).unwrap(), &|s| s == stage)
                .unwrap_err(),
            Failure::Cancelled
        );
        sample(&b).unwrap();
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn workbook_content_type_uses_override_then_extension() {
    let t = Temp::new();
    let path = t.path("source.xlsx");
    let read = |types: &str| {
        let bytes = with_types(X, "<si><t>Sample</t></si>", types);
        fs::write(&path, &bytes).unwrap();
        let result = open(&path, Limits::default()).and_then(|b| sample(&b));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        result.map(|s| s.cell(p(2, 4)).unwrap().value.clone())
    };
    let default = format!(r#"<Default Extension="XML" ContentType="{MAIN_TYPE}"/>"#);
    let part = format!(r#"<Override PartName="/Data/BOOK.xml" ContentType="{MAIN_TYPE}"/>"#);
    let generic = r#"<Default Extension="xml" ContentType="application/xml"/>"#;
    let wrong = r#"<Override PartName="/data/book.xml" ContentType="application/xml"/>"#;
    for types in [
        default.clone(),
        format!("{generic}{part}"),
        format!("{part}{generic}"),
    ] {
        assert_eq!(read(&types), Ok(Stored::Text("Sample".into())));
    }
    assert_eq!(
        read(&format!("{default}{wrong}")),
        Err(Failure::Unsupported)
    );
    for types in [
        format!("{part}{wrong}"),
        format!("{generic}{default}"),
        format!("{part}{part}"),
    ] {
        assert_eq!(read(&types), Err(Failure::Relationship));
    }
    assert_eq!(
        read(&format!(
            r#"{default}<Override PartName="/data/book.xml"/>"#
        )),
        Err(Failure::Xml)
    );
}

#[test]
fn rejects_incomplete_or_ambiguous_input() {
    let t = Temp::new();
    let path = t.path("source.ods");
    let check = |bytes: Vec<u8>| {
        fs::write(&path, &bytes).unwrap();
        let r = open(&path, Limits::default()).and_then(|b| sample(&b));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        r.unwrap_err()
    };
    assert_eq!(check(vec![0xd0, 0xcf, 0x11, 0xe0]), Failure::Unsupported);
    assert_eq!(check(pack(&[("file", "text")])), Failure::Unsupported);
    assert_eq!(
        check(pack(&[(
            "mimetype",
            "application/vnd.oasis.opendocument.spreadsheet"
        )])),
        Failure::MissingPart
    );
    let mut encrypted = xlsx(X);
    let i = encrypted
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .unwrap();
    encrypted[i + 8] |= 1;
    assert_eq!(check(encrypted), Failure::Encrypted);
    assert_eq!(check(xlsx("<sheetData>")), Failure::Xml);
    assert_eq!(
        check(xlsx(&X.replace("s=\"1\"><v>0<", "s=\"1\"><v>9<"))),
        Failure::Value(p(2, 4))
    );
    assert_eq!(
        check(xlsx(&X.replace(
            "</mergeCells>",
            "<mergeCell ref=\"A2:B2\"/></mergeCells>"
        ))),
        Failure::Merge(p(2, 1))
    );
    for count in ["0", "-1", "1048574", "4294967295", "4294967296"] {
        assert_eq!(check(ods(&O.replace("1048573", count))), Failure::Range);
    }
    assert_eq!(
        check(ods(&O.replace("v:c=\"2\"", "v:c=\"99999999\""))),
        Failure::Limit("text")
    );
    let large = "Z".repeat(300000);
    assert_eq!(
        check(xlsx(&X.replace(">Start<", &format!(">{large}<")))),
        Failure::Limit("event")
    );
}

#[test]
fn late_changes_never_publish_a_selection() {
    let t = Temp::new();
    let path = t.path("a.xlsx");
    let original = xlsx(X);
    fs::write(&path, &original).unwrap();
    let b = open(&path, Limits::default()).unwrap();
    sample(&b).unwrap();
    let mut changed = original.clone();
    changed[12] ^= 1;
    let once = std::cell::Cell::new(false);
    let r = b.select(0, Rect::new(2, 1, 3, 9).unwrap(), &|s| {
        // Change the source between reads. Windows denies writes while Core verifies it.
        if s == Stage::Cells && !once.replace(true) {
            fs::write(&path, &changed).unwrap()
        }
        false
    });
    assert_eq!(r.unwrap_err(), Failure::Stale);
    assert_eq!(fs::read(&path).unwrap(), changed);
    fs::rename(&path, t.path("old")).unwrap();
    fs::write(&path, &original).unwrap();
    assert_eq!(sample(&b).unwrap_err(), Failure::Stale);
    fs::remove_file(&path).unwrap();
    assert_eq!(sample(&b).unwrap_err(), Failure::Io);
    assert!(!path.exists());
}

fn read_region(bytes: Vec<u8>, area: Rect) -> Selection {
    let dir = Temp::new();
    let path = dir.path("sample");
    fs::write(&path, &bytes).unwrap();
    let s = open(&path, Limits::default())
        .unwrap()
        .select(0, area, &|_| false)
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
    s
}

#[test]
fn spreadsheet_text_decodes_once_per_fragment() {
    let plain = "<t>左_x000D_右_x005F_x0041_</t>";
    let rich = "<r><rPr><strike/></rPr><t>左_x005F_x000D_右</t></r><r><t>_x0041_</t></r>";
    let strings = format!("<si>{plain}</si><si>{rich}</si>");
    let sheet = format!(
        r#"<sheetData><row><c t="s"><v>0</v></c><c t="s"><v>1</v></c><c t="inlineStr"><is>{plain}</is></c><c t="inlineStr"><is>{rich}</is></c></row></sheetData>"#
    );
    let s = read_region(
        with_strings(&sheet, &strings),
        Rect::new(1, 1, 1, 4).unwrap(),
    );
    for col in 1..=4 {
        let c = s.cell(p(1, col)).unwrap();
        let expected = if col % 2 == 1 {
            "左\r右_x0041_"
        } else {
            assert_eq!(c.fragments[0].style.strike, Some(true));
            "左_x000D_右A"
        };
        assert_eq!(c.value, Stored::Text(expected.into()));
        assert_eq!(
            c.fragments
                .iter()
                .map(|f| f.text.as_str())
                .collect::<String>(),
            expected
        );
    }
}

#[test]
fn sparse_blanks_inherit_column_then_row_defaults() {
    let s = read_region(
        xlsx(
            r#"<cols><col min="2" max="2" style="1"/></cols><sheetData>
 <row r="1"><c r="B1"/></row>
 <row r="3" s="1" customFormat="1"><c r="A3" s="0"/></row>
 <row r="4" s="0" customFormat="true"/>
 <row r="5" s="1"><c r="A5"><v>19</v></c></row>
 <row r="6" s="1" customFormat="false"><c r="A6"/></row>
 <row r="7" s="0" customFormat="0"><c r="B7"/></row>
 <row r="8" s="0" customFormat="false"><c r="C8" s="1"/></row>
 <row r="9" customFormat="1"><c r="B9"><v>0.375</v></c></row>
 <row r="10" customFormat="true"><c r="B10"/></row>
 <row r="11" customFormat="1"/></sheetData><mergeCells><mergeCell ref="B11:B12"/></mergeCells>"#,
        ),
        Rect::new(1, 1, 12, 3).unwrap(),
    );
    for pos in [
        p(1, 2),
        p(2, 2),
        p(3, 2),
        p(3, 3),
        p(7, 2),
        p(8, 2),
        p(8, 3),
    ] {
        let c = s.cell(pos).unwrap();
        assert_eq!(c.style.background, Color::Rgb(0x808080), "{pos:?}");
        assert_eq!(c.value, Stored::Blank);
    }
    // An enabled row without s uses the workbook's actual format 0.
    let zero = s.cell(p(3, 1)).unwrap().style;
    assert_eq!(zero.foreground, Color::Rgb(0x114477));
    for pos in [p(2, 1), p(9, 2), p(10, 2), p(11, 2)] {
        let c = s.cell(pos).unwrap();
        assert_eq!(c.style, zero, "{pos:?}");
        assert_eq!(c.display, Display::Stored);
    }
    assert_eq!(
        s.cell(p(9, 2)).unwrap().value,
        Stored::Number("0.375".into())
    );
    assert_eq!(s.cell(p(5, 1)).unwrap().value, Stored::Number("19".into()));
    for pos in [
        p(2, 1),
        p(3, 1),
        p(4, 2),
        p(5, 1),
        p(5, 3),
        p(6, 1),
        p(6, 3),
    ] {
        assert_eq!(s.cell(pos).unwrap().style.background, Color::None);
    }
}

#[test]
fn ods_styles_are_scoped_to_their_family() {
    let cell = r##"<s:style s:name="base" s:family="table-cell"><s:table-cell-properties f:background-color="#888888"/></s:style><s:style s:name="same" s:family="table-cell" s:parent-style-name="base"/>"##;
    let text = r##"<s:style s:family="text" s:name="same"><s:text-properties s:text-line-through-style="solid" f:color="#888888"/></s:style><s:style s:family="paragraph" s:name="same"><s:text-properties f:color="#FF0000"/></s:style>"##;
    for styles in [format!("{cell}{text}"), format!("{text}{cell}")] {
        let s = read_region(
            ods_styles(
                r#"<t:table-row><t:table-cell t:style-name="same"><v:p v:style-name="same">[<v:span v:style-name="same">4:</v:span>2]</v:p></t:table-cell></t:table-row>"#,
                &styles,
            ),
            Rect::new(1, 1, 1, 1).unwrap(),
        );
        let c = s.cell(p(1, 1)).unwrap();
        assert_eq!(c.style.background, Color::Rgb(0x888888));
        assert_eq!(c.style.strike, None);
        assert_eq!(c.fragments[0].style.foreground, Color::Rgb(0xff0000));
        assert_eq!(c.fragments[1].style.foreground, Color::Rgb(0x888888));
        assert_eq!(c.fragments[1].style.strike, Some(true));
        assert_eq!(c.fragments[2].style.strike, None);
    }
}

#[test]
fn ods_group_visibility_keeps_positions() {
    let data = ods(
        r#"<t:table-column-group t:display="false"><t:table-column/></t:table-column-group><t:table-column/>
 <t:table-row/><t:table-row-group t:display="false"><t:table-row-group t:display="true"><t:table-row t:number-rows-repeated="2"><t:table-cell><v:p>_x000D_</v:p></t:table-cell></t:table-row></t:table-row-group></t:table-row-group>
 <t:table-row/><t:table-row t:visibility="filter"/>"#,
    );
    let s = read_region(data, Rect::new(1, 1, 5, 2).unwrap());
    assert_eq!(s.hidden_columns, [1].into());
    assert_eq!(s.hidden_rows, [2, 3, 5].into());
    assert_eq!(
        s.cell(p(3, 1)).unwrap().value,
        Stored::Text("_x000D_".into())
    );
}

#[path = "workbook/extraction.rs"]
mod extraction;
