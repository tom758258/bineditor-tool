use super::*;
pub(super) struct Styles<'a> {
    theme: [Color; 12],
    palette: Vec<Color>,
    formats: Vec<(Style, Option<&'a str>)>,
}
impl<'a> Styles<'a> {
    pub fn new(doc: Option<&'a Node>, theme: Option<&Node>, w: &mut Work) -> Result<Self> {
        let mut s = Self {
            theme: [Color::Unknown; 12],
            palette: vec![],
            formats: vec![],
        };
        if let Some(scheme) = theme
            .and_then(|t| t.child("a:themeElements"))
            .and_then(|n| n.child("a:clrScheme"))
        {
            for (i, k) in [
                "a:lt1",
                "a:dk1",
                "a:lt2",
                "a:dk2",
                "a:accent1",
                "a:accent2",
                "a:accent3",
                "a:accent4",
                "a:accent5",
                "a:accent6",
                "a:hlink",
                "a:folHlink",
            ]
            .iter()
            .enumerate()
            {
                if let Some(n) = scheme.child(k).and_then(|v| v.children.first()) {
                    s.theme[i] = n
                        .get("lastClr")
                        .or_else(|| n.get("val"))
                        .map(rgb)
                        .unwrap_or(Color::Unknown);
                }
            }
        }
        let Some(doc) = doc else { return Ok(s) };
        if let Some(n) = doc
            .child("x:colors")
            .and_then(|c| c.child("x:indexedColors"))
        {
            for c in n.all("x:rgbColor") {
                w.style()?;
                s.palette.push(rgb(c.need("rgb")?))
            }
        }
        let mut fonts = vec![];
        let mut fills = vec![];
        let mut formats = BTreeMap::new();
        for group in &doc.children {
            for n in &group.children {
                w.style()?;
                match (group.tag.as_str(), n.tag.as_str()) {
                    ("x:fonts", "x:font") => fonts.push(n),
                    ("x:fills", "x:fill") => fills.push(match n.child("x:patternFill") {
                        Some(p) => match p.get("patternType").unwrap_or("none") {
                            "none" => Color::None,
                            "solid" => p
                                .child("x:fgColor")
                                .map(|c| s.color(c))
                                .unwrap_or(Color::Unknown),
                            _ => Color::Unknown,
                        },
                        None => Color::Unknown,
                    }),
                    ("x:numFmts", "x:numFmt") => {
                        formats.insert(n.need("numFmtId")?, n.need("formatCode")?);
                    }
                    _ => (),
                }
            }
        }
        if let Some(xfs) = doc.child("x:cellXfs") {
            for xf in xfs.all("x:xf") {
                let mut style = Style::default();
                if let Some(i) = xf.get("fontId") {
                    style = match fonts.get(i.parse::<usize>().map_err(|_| InvalidStyle)?) {
                        Some(f) => s.font(Some(f), style),
                        None => Style::unknown(),
                    };
                }
                if let Some(i) = xf.get("fillId") {
                    style.background = fills
                        .get(i.parse::<usize>().map_err(|_| InvalidStyle)?)
                        .copied()
                        .unwrap_or(Color::Unknown);
                }
                let fmt = match xf.get("numFmtId").unwrap_or("0") {
                    "0" => Some("General"),
                    "1" => Some("0"),
                    "9" => Some("0%"),
                    "10" => Some("0.00%"),
                    id => formats.get(id).copied(),
                };
                s.formats.push((style, fmt));
            }
        }
        Ok(s)
    }
    pub fn lookup(&self, i: usize) -> (Style, Option<&str>) {
        if i == 0 && self.formats.is_empty() {
            return (Style::default(), Some("General"));
        }
        self.formats
            .get(i)
            .copied()
            .unwrap_or((Style::unknown(), None))
    }
    pub fn font(&self, n: Option<&Node>, mut style: Style) -> Style {
        if let Some(n) = n {
            if let Some(c) = n.child("x:color") {
                style.foreground = self.color(c)
            }
            if let Some(c) = n.child("x:strike") {
                style.strike = Some(c.get("val").is_none_or(|v| yes(Some(v))))
            }
        }
        style
    }
    fn color(&self, n: &Node) -> Color {
        let color = if let Some(s) = n.get("rgb") {
            rgb(s)
        } else if let Some(i) = n.get("theme").and_then(|v| v.parse::<usize>().ok()) {
            self.theme.get(i).copied().unwrap_or(Color::Unknown)
        } else if let Some(i) = n.get("indexed").and_then(|v| v.parse::<usize>().ok()) {
            if self.palette.is_empty() {
                const INDEX: [u32; 64] = [
                    0, 0xffffff, 0xff0000, 0x00ff00, 0xff, 0xffff00, 0xff00ff, 0xffff, 0, 0xffffff,
                    0xff0000, 0x00ff00, 0xff, 0xffff00, 0xff00ff, 0xffff, 0x800000, 0x008000, 0x80,
                    0x808000, 0x800080, 0x8080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc,
                    0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x80, 0xff00ff, 0xffff00,
                    0xffff, 0x800080, 0x800000, 0x8080, 0xff, 0xccff, 0xccffff, 0xccffcc, 0xffff99,
                    0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00,
                    0xff9900, 0xff6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300,
                    0x993300, 0x993366, 0x333399, 0x333333,
                ];
                INDEX
                    .get(i)
                    .copied()
                    .map(Color::Rgb)
                    .unwrap_or(Color::Unknown)
            } else {
                self.palette.get(i).copied().unwrap_or(Color::Unknown)
            }
        } else {
            Color::Unknown
        };
        let (Color::Rgb(c), Some(t)) = (color, n.get("tint")) else {
            return color;
        };
        let Some(t) = t.parse::<f64>().ok().filter(|v| v.abs() <= 1.) else {
            return Color::Unknown;
        };
        // Change HSL lightness while preserving hue and saturation.
        let channels = [c >> 16, (c >> 8) & 255, c & 255];
        let l = f64::from(channels.iter().min().unwrap() + channels.iter().max().unwrap()) / 2.;
        let target = if t < 0. {
            l * (1. + t)
        } else {
            l + (255. - l) * t
        };
        let factor = if l == 0. || l == 255. {
            0.
        } else {
            target.min(255. - target) / l.min(255. - l)
        };
        Color::Rgb(channels.into_iter().fold(0, |acc, v| {
            (acc << 8)
                | ((f64::from(v) - l) * factor + target)
                    .round()
                    .clamp(0., 255.) as u32
        }))
    }
}
// Only reconstruct exact decimal formats. Keep unsupported or rounded values explicit.
pub(super) fn format_number(s: &str, fmt: Option<&str>) -> Display {
    let Some(f) = fmt else {
        return Display::Unknown;
    };
    if f == "General" {
        return Display::Stored;
    }
    if f.is_empty() || f.len() > 64 {
        return Display::Unknown;
    }
    let (sign, s) = s.strip_prefix('-').map_or(("", s), |s| ("-", s));
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    if !a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) {
        return Display::Unknown;
    }
    if let Some(code) = f.strip_suffix('%') {
        let (whole, decimal) = code.split_once('.').unwrap_or((code, ""));
        if whole != "0" || !decimal.bytes().all(|c| c == b'0') {
            return Display::Unknown;
        }
        let mut digits = format!("{a}{b}00");
        let split = a.len() + 2;
        let end = split + decimal.len();
        if digits.len() > end && !digits[end..].bytes().all(|c| c == b'0') {
            return Display::Unknown;
        }
        digits.truncate(end);
        while digits.len() < end {
            digits.push('0')
        }
        if end != split {
            digits.insert(split, '.')
        }
        let start = digits[..split]
            .bytes()
            .take_while(|c| *c == b'0')
            .count()
            .min(split - 1);
        return Display::Formatted(format!("{sign}{}%", &digits[start..]));
    }
    if f.bytes().all(|c| c == b'0') && b.bytes().all(|c| c == b'0') {
        return Display::Formatted(format!(
            "{sign}{:0>width$}",
            a.trim_start_matches('0'),
            width = f.len()
        ));
    }
    Display::Unknown
}
