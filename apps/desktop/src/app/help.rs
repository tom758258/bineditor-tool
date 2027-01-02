//! Offline reading. The two user guides are the single text source.
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use std::sync::OnceLock;

const EN: &str = include_str!("../../../../docs/desktop/USER_GUIDE.md");
const ZH: &str = include_str!("../../../../docs/desktop/USER_GUIDE.zh-TW.md");
const TARGETS: &str = include_str!("../../../../docs/desktop/help/targets.json");
const HEX_IMAGE: &[u8] = include_bytes!("../../../../docs/desktop/help/hex-ascii.png");
const COMPARE_IMAGE: &[u8] = include_bytes!("../../../../docs/desktop/help/comparison.png");
const ABOUT_IMAGE: &[u8] = include_bytes!("../../assets/bineditor-icon.png");
const LICENSES: &[(&str, &str)] = &[
    (
        "egui / eframe — MIT",
        include_str!("../../../../licenses/Egui-MIT.txt"),
    ),
    (
        "Desktop components",
        include_str!("../../../../licenses/Desktop-direct.txt"),
    ),
    (
        "Font and dependency sources",
        include_str!("../../../../licenses/README.md"),
    ),
    ("BinEditor Tool — MIT", include_str!("../../../../LICENSE")),
    (
        "Noto Sans TC — OFL",
        include_str!("../../../../licenses/NotoSansTC-OFL.txt"),
    ),
    (
        "JetBrains Mono — OFL",
        include_str!("../../../../licenses/JetBrainsMono-OFL.txt"),
    ),
    (
        "pulldown-cmark — MIT",
        include_str!("../../../../licenses/PulldownCmark-MIT.txt"),
    ),
    (
        "image — MIT",
        include_str!("../../../../licenses/Image-MIT.txt"),
    ),
    (
        "serde_json / itoa / zmij — MIT",
        include_str!("../../../../licenses/JSON-MIT.txt"),
    ),
];
#[derive(Clone, Copy, Default)]
enum Kind {
    #[default]
    Text,
    Heading,
    Code,
    Table,
}
#[derive(Clone, Copy, Default)]
struct Style {
    emph: bool,
    strong: bool,
    code: bool,
}
struct Run {
    range: Range<usize>,
    style: Style,
}
#[derive(Default)]
struct Block {
    text: String,
    runs: Vec<Run>,
    kind: Kind,
    image: Option<&'static str>,
    anchor: Option<String>,
    cells: Vec<Range<usize>>,
    header: bool,
    // The list marker stays in the searchable text but is displayed separately
    // so wrapped continuation lines align with the item text.
    marker_end: usize,
}
impl Block {
    fn push(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.push_str(text);
        if !text.is_empty() {
            self.runs.push(Run {
                range: start..self.text.len(),
                style,
            });
        }
    }
}
struct Chapter {
    id: &'static str,
    title: String,
    blocks: Vec<Block>,
}

fn chapters(lang: Lang) -> &'static [Chapter] {
    static E: OnceLock<Vec<Chapter>> = OnceLock::new();
    static Z: OnceLock<Vec<Chapter>> = OnceLock::new();
    let (slot, text) = if lang == Lang::En { (&E, EN) } else { (&Z, ZH) };
    slot.get_or_init(|| {
        // Only anchors followed by an H2 start a chapter. Operation
        // anchors remain in that chapter's Markdown and attach to the
        // first following visible block.
        let starts: Vec<_> = text
            .match_indices("<a id=\"")
            .filter_map(|(at, _)| {
                let rest = &text[at + 7..];
                if at != 0 && text.as_bytes()[at - 1] != b'\n' {
                    return None;
                }
                let (_, body) = rest.split_once("\"></a>\n")?;
                body.starts_with("## ").then_some(at)
            })
            .collect();
        starts
            .iter()
            .enumerate()
            .filter_map(|(i, &start)| {
                let part = &text[start + 7..starts.get(i + 1).copied().unwrap_or(text.len())];
                let (id, body) = part.split_once("\"></a>\n")?;
                let (heading, body) = body.split_once('\n')?;
                let title = heading.strip_prefix("## ")?;
                let mut blocks = Vec::new();
                let mut block = Block::default();
                let mut style = Style::default();
                let mut image = None;
                let mut list = Vec::<Option<u64>>::new();
                let mut cell_start = 0;
                let flush = |blocks: &mut Vec<Block>, block: &mut Block| {
                    if !block.text.trim().is_empty() || block.image.is_some() {
                        blocks.push(std::mem::take(block));
                    }
                };
                block.kind = Kind::Heading;
                block.push(
                    title,
                    Style {
                        strong: true,
                        ..Default::default()
                    },
                );
                flush(&mut blocks, &mut block);
                for event in Parser::new_ext(body, Options::ENABLE_TABLES) {
                    match event {
                        Event::Html(html) | Event::InlineHtml(html) => {
                            if let Some(anchor) =
                                html.trim().strip_prefix("<a id=\"op-").and_then(|v| {
                                    v.strip_suffix("\"></a>").or_else(|| v.strip_suffix("\">"))
                                })
                            {
                                flush(&mut blocks, &mut block);
                                block.anchor = Some(format!("op-{anchor}"));
                            }
                        }
                        Event::Start(Tag::Paragraph) => {
                            if block.marker_end == 0 || block.text.len() > block.marker_end {
                                flush(&mut blocks, &mut block);
                            }
                        }
                        Event::Start(Tag::Heading { .. }) => {
                            flush(&mut blocks, &mut block);
                            block.kind = Kind::Heading;
                        }
                        Event::Start(Tag::CodeBlock(_)) => {
                            flush(&mut blocks, &mut block);
                            block.kind = Kind::Code;
                        }
                        Event::Start(Tag::Table(_)) => {
                            flush(&mut blocks, &mut block);
                            block.kind = Kind::Table;
                        }
                        Event::Start(Tag::TableHead | Tag::TableRow) => {
                            flush(&mut blocks, &mut block);
                            block.kind = Kind::Table;
                            block.header = matches!(event, Event::Start(Tag::TableHead));
                        }
                        Event::Start(Tag::TableCell) => {
                            if !block.cells.is_empty() {
                                block.push(" ", style);
                            }
                            cell_start = block.text.len();
                            block.kind = Kind::Table;
                        }
                        Event::End(TagEnd::TableCell) => {
                            block.cells.push(cell_start..block.text.len());
                        }
                        Event::Start(Tag::List(start)) => list.push(start),
                        Event::End(TagEnd::List(_)) => {
                            list.pop();
                        }
                        Event::Start(Tag::Item) => {
                            flush(&mut blocks, &mut block);
                            if let Some(Some(number)) = list.last_mut() {
                                block.push(&format!("{number}. "), style);
                                *number += 1;
                            } else {
                                block.push("• ", style);
                            }
                            block.marker_end = block.text.len();
                        }
                        Event::Start(Tag::Strong) => style.strong = true,
                        Event::Start(Tag::Emphasis) => style.emph = true,
                        Event::Start(Tag::Image { dest_url, .. }) => {
                            image = match dest_url.as_ref() {
                                "help/hex-ascii.png" => Some("hex"),
                                "help/comparison.png" => Some("comparison"),
                                _ => None,
                            };
                        }
                        Event::End(TagEnd::Image) => block.image = image.take(),
                        Event::End(TagEnd::Strong) => style.strong = false,
                        Event::End(TagEnd::Emphasis) => style.emph = false,
                        Event::End(
                            TagEnd::Paragraph
                            | TagEnd::Heading(_)
                            | TagEnd::CodeBlock
                            | TagEnd::TableHead
                            | TagEnd::TableRow
                            | TagEnd::Table
                            | TagEnd::Item,
                        ) => flush(&mut blocks, &mut block),
                        Event::Text(t) => block.push(&t, style),
                        Event::Code(t) => block.push(
                            &t,
                            Style {
                                code: true,
                                ..style
                            },
                        ),
                        Event::SoftBreak => block.push(" ", style),
                        Event::HardBreak => block.push("\n", style),
                        _ => {}
                    }
                }
                flush(&mut blocks, &mut block);
                Some(Chapter {
                    id,
                    title: title.to_owned(),
                    blocks,
                })
            })
            .collect()
    })
}
fn topic_location(lang: Lang, context: &str) -> Location {
    static MAP: OnceLock<serde_json::Value> = OnceLock::new();
    let target = MAP
        .get_or_init(|| serde_json::from_str(TARGETS).expect("validated help targets"))
        .get(context)
        .and_then(|v| v.as_str())
        .unwrap_or("busy");
    let (chapter, anchor) = target
        .split_once('#')
        .map_or((target, None), |(chapter, anchor)| (chapter, Some(anchor)));
    let block = anchor
        .and_then(|anchor| {
            chapters(lang)
                .iter()
                .find(|c| c.id == chapter)
                .and_then(|c| {
                    c.blocks
                        .iter()
                        .position(|b| b.anchor.as_deref() == Some(anchor))
                })
        })
        .unwrap_or(0);
    Location { chapter, block }
}
fn topic_summary(lang: Lang, topic: &str) -> Option<(&'static Chapter, &'static Block)> {
    let loc = topic_location(lang, topic);
    let chapter = chapters(lang).iter().find(|c| c.id == loc.chapter)?;
    let block = chapter
        .blocks
        .iter()
        .skip(loc.block.max(1))
        .find(|b| matches!(b.kind, Kind::Text))?;
    Some((chapter, block))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    chapter: &'static str,
    block: usize,
}
impl Default for Location {
    fn default() -> Self {
        Self {
            chapter: "quick-start",
            block: 0,
        }
    }
}
#[derive(Clone)]
struct Hit {
    location: Location,
    range: Range<usize>,
}
#[derive(Default)]
struct Reader {
    location: Location,
    history: Vec<Location>,
    jump: Option<Location>,
    query: String,
    search_open: bool,
    focus_search: bool,
    toc: bool,
    matches: Vec<Hit>,
    selected: usize,
    wrapped: bool,
    language: Option<Lang>,
    rendered_size: u8,
}
impl Reader {
    fn show_at(&mut self, id: &'static str) {
        self.go(Location {
            chapter: id,
            block: 0,
        });
    }
    fn go(&mut self, loc: Location) {
        if self.location != loc {
            if self.history.last() != Some(&self.location) {
                self.history.push(self.location);
            }
            if self.history.len() > 256 {
                self.history.remove(0);
            }
        }
        self.location = loc;
        self.jump = Some(loc);
        self.toc = false;
    }
    fn choose_chapter(&mut self, id: &'static str) {
        // Re-selecting the current chapter is not a navigation request.
        if self.location.chapter != id {
            self.show_at(id);
        }
        self.toc = false;
    }
    fn find(&mut self, lang: Lang, jump: bool) {
        self.matches.clear();
        self.selected = 0;
        self.wrapped = false;
        if self.query.trim().is_empty() {
            return;
        }
        let needle = self.query.to_ascii_lowercase();
        for c in chapters(lang) {
            for (i, b) in c.blocks.iter().enumerate() {
                self.matches
                    .extend(b.text.to_ascii_lowercase().match_indices(&needle).map(
                        |(start, text)| Hit {
                            location: Location {
                                chapter: c.id,
                                block: i,
                            },
                            range: start..start + text.len(),
                        },
                    ));
            }
        }
        if jump && let Some(hit) = self.matches.first() {
            self.go(hit.location);
        }
    }
    fn step(&mut self, backwards: bool) {
        let count = self.matches.len();
        if count == 0 {
            self.search_open = true;
            self.focus_search = true;
            return;
        }
        self.wrapped = if backwards {
            self.selected == 0
        } else {
            self.selected + 1 == count
        };
        self.selected = if backwards {
            (self.selected + count - 1) % count
        } else {
            (self.selected + 1) % count
        };
        self.go(self.matches[self.selected].location);
    }
    fn language(&mut self, lang: Lang) {
        if self.language != Some(lang) {
            self.language = Some(lang);
            if !chapters(lang)
                .iter()
                .any(|c| c.id == self.location.chapter && c.blocks.len() > self.location.block)
            {
                self.location.block = 0;
            }
            self.jump = Some(self.location);
            self.find(lang, false);
        }
    }
    fn search_key(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        key: Key,
        shift: bool,
        ctrl: bool,
    ) -> bool {
        match key {
            Key::F if ctrl && !shift => {
                self.search_open = true;
                self.focus_search = true;
            }
            Key::F3 if !ctrl => self.step(shift),
            Key::Escape if !ctrl && !shift && self.search_open => {
                self.search_open = false;
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id)
                    }
                });
            }
            _ => return false,
        }
        self.language(lang);
        true
    }
    fn controls(&mut self, ui: &mut egui::Ui, lang: Lang, search: bool) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.history.is_empty(),
                    egui::Button::new(lang.text("返回", "Back")),
                )
                .clicked()
                && let Some(loc) = self.history.pop()
            {
                self.location = loc;
                self.jump = Some(loc);
                self.toc = false;
            }
            if ui.button(lang.text("首頁", "Home")).clicked() {
                self.show_at("quick-start");
            }
            if search
                && ui
                    .button(lang.text("搜尋 (Ctrl+F)", "Search (Ctrl+F)"))
                    .clicked()
            {
                self.search_open = true;
                self.focus_search = true;
            }
            if ui.max_rect().width() < 680. && ui.button(lang.text("目錄", "Contents")).clicked()
            {
                self.toc = !self.toc;
            }
        });
        if search && self.search_open {
            ui.horizontal_wrapped(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id(Id::unique("manual-query"))
                        .desired_width(220.),
                );
                if std::mem::take(&mut self.focus_search) {
                    r.request_focus();
                }
                if r.changed() {
                    self.find(lang, true);
                }
                if ui.button("↑ F3").clicked() {
                    self.step(true);
                }
                if ui.button("↓ F3").clicked() {
                    self.step(false);
                }
                let n = self.matches.len();
                ui.label(if n == 0 {
                    lang.text("無結果", "No matches").to_owned()
                } else {
                    format!("{} / {n}", self.selected + 1)
                });
                if self.wrapped {
                    ui.label(lang.text("已循環", "Wrapped"));
                }
                if ui.small_button("×").clicked() {
                    self.search_open = false;
                }
            });
        }
    }
    fn text_job(
        &self,
        ui: &egui::Ui,
        b: &Block,
        loc: Location,
        range: Range<usize>,
    ) -> egui::text::LayoutJob {
        let mut job = egui::text::LayoutJob::default();
        let font = if matches!(b.kind, Kind::Heading) {
            egui::TextStyle::Heading.resolve(ui.style())
        } else if matches!(b.kind, Kind::Code) {
            egui::TextStyle::Monospace.resolve(ui.style())
        } else {
            egui::TextStyle::Body.resolve(ui.style())
        };
        for run in &b.runs {
            let mut at = run.range.start.max(range.start);
            let end = run.range.end.min(range.end);
            while at < end {
                let hit =
                    self.matches.iter().enumerate().find(|(_, h)| {
                        h.location == loc && h.range.start <= at && at < h.range.end
                    });
                let next = hit
                    .map_or_else(
                        || {
                            self.matches
                                .iter()
                                .filter(|h| h.location == loc && h.range.start > at)
                                .map(|h| h.range.start)
                                .min()
                                .unwrap_or(end)
                        },
                        |(_, h)| h.range.end,
                    )
                    .min(end);
                let mut format = egui::TextFormat::simple(
                    font.clone(),
                    if ui.visuals().dark_mode {
                        egui::Color32::WHITE
                    } else {
                        ui.visuals().text_color()
                    },
                );
                if run.style.code {
                    format.font_id = egui::TextStyle::Monospace.resolve(ui.style());
                }
                if run.style.strong || b.header || matches!(b.kind, Kind::Heading) {
                    // The bundled fonts are regular weight. A clearly visible,
                    // contrasting underline provides emphasis in both scripts
                    // without changing glyph widths or relying on another font.
                    let emphasis = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(112, 193, 255)
                    } else {
                        egui::Color32::from_rgb(27, 86, 147)
                    };
                    format.underline = egui::Stroke::new(1.5, emphasis);
                }
                format.italics = run.style.emph;
                if let Some((n, _)) = hit {
                    format.background = if ui.visuals().dark_mode {
                        if n == self.selected {
                            egui::Color32::from_rgb(126, 78, 4)
                        } else {
                            egui::Color32::from_rgb(73, 59, 23)
                        }
                    } else if n == self.selected {
                        egui::Color32::from_rgb(255, 194, 65)
                    } else {
                        egui::Color32::from_rgb(220, 211, 134)
                    };
                    if !ui.visuals().dark_mode {
                        format.color = egui::Color32::BLACK;
                    }
                }
                job.append(&b.text[at..next], 0., format);
                at = next;
            }
        }
        job
    }

    fn draw_block(&self, ui: &mut egui::Ui, b: &Block, loc: Location) -> egui::Response {
        if !b.cells.is_empty() {
            // All rows of a table use the same column proportions. Keep a row
            // together as one search/scroll target and wrap each cell separately.
            let n = b.cells.len();
            let width = ui.available_width().max(1.);
            let dark = ui.visuals().dark_mode;
            let fill = if b.header {
                if dark {
                    egui::Color32::from_gray(48)
                } else {
                    egui::Color32::from_gray(215)
                }
            } else if dark {
                egui::Color32::from_gray(27)
            } else {
                egui::Color32::from_gray(247)
            };
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            egui::Frame::new()
                .fill(fill)
                .stroke(stroke)
                .inner_margin(egui::Margin::same(5))
                .show(ui, |ui| {
                    let available =
                        (width - 12. - (n - 1) as f32 * ui.spacing().item_spacing.x).max(n as f32);
                    ui.horizontal_top(|ui| {
                        for (i, range) in b.cells.iter().enumerate() {
                            let ratio = if n == 3 {
                                [0.30, 0.36, 0.34][i]
                            } else {
                                1. / n as f32
                            };
                            let w = available * ratio;
                            ui.allocate_ui_with_layout(
                                egui::vec2(w, 0.),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(w);
                                    ui.set_max_width(w);
                                    let label = |ui: &mut egui::Ui| {
                                        ui.add(
                                            egui::Label::new(self.text_job(
                                                ui,
                                                b,
                                                loc,
                                                range.clone(),
                                            ))
                                            .selectable(true)
                                            .wrap(),
                                        );
                                    };
                                    if loc.chapter == "shortcuts" && i == 0 && !b.header {
                                        egui::Frame::new()
                                            .fill(if dark {
                                                egui::Color32::from_gray(52)
                                            } else {
                                                egui::Color32::from_gray(229)
                                            })
                                            .stroke(stroke)
                                            .corner_radius(3)
                                            .inner_margin(egui::Margin::symmetric(4, 2))
                                            .show(ui, label);
                                    } else {
                                        label(ui);
                                    }
                                },
                            );
                        }
                    });
                })
                .response
        } else if b.marker_end > 0 && b.marker_end < b.text.len() {
            ui.horizontal_top(|ui| {
                ui.add(
                    egui::Label::new(self.text_job(ui, b, loc, 0..b.marker_end)).selectable(true),
                );
                let width = ui.available_width().max(1.);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 0.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(width);
                        ui.add(
                            egui::Label::new(self.text_job(ui, b, loc, b.marker_end..b.text.len()))
                                .selectable(true)
                                .wrap(),
                        );
                    },
                );
            })
            .response
        } else {
            let job = self.text_job(ui, b, loc, 0..b.text.len());
            ui.add(egui::Label::new(job).selectable(true).wrap())
        }
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        textures: &mut Textures,
        search: bool,
        chapter_only: bool,
        manual_size: u8,
    ) {
        self.language(lang);
        if ui.visuals().dark_mode {
            ui.visuals_mut().override_text_color = Some(egui::Color32::WHITE);
            ui.visuals_mut().widgets.noninteractive.fg_stroke.color = egui::Color32::WHITE;
        }
        let toc_before = self.toc;
        if !chapter_only {
            self.controls(ui, lang, search);
        }
        if self.rendered_size != manual_size {
            self.rendered_size = manual_size;
            self.jump = Some(self.location);
        }
        manual_style(ui, manual_size);
        let reveal_toc = !toc_before && self.toc || self.jump.is_some();
        let wide = ui.available_width() >= 680.;
        let mut go = None;
        ui.horizontal_top(|ui| {
            if !chapter_only && (wide || self.toc) {
                egui::ScrollArea::vertical()
                    .id_salt("manual-toc")
                    .max_width(if wide { 220. } else { ui.available_width() })
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            if wide {
                                ui.set_width(210.);
                            }
                            for chapter in chapters(lang) {
                                if let Some(group) = match chapter.id {
                                    "quick-start" => {
                                        Some(lang.text("第一次使用", "Getting started"))
                                    }
                                    "navigate" => Some(lang.text("常用操作", "Common operations")),
                                    "settings" => {
                                        Some(lang.text("查表與設定", "Reference and settings"))
                                    }
                                    _ => None,
                                } {
                                    ui.add_space(8.);
                                    ui.strong(group);
                                }
                                let selected = self.location.chapter == chapter.id;
                                let item = ui.selectable_label(selected, &chapter.title);
                                if selected && reveal_toc {
                                    item.scroll_to_me(Some(egui::Align::Center));
                                }
                                if item.clicked() {
                                    go = Some(chapter.id);
                                }
                            }
                        });
                    });
                if wide {
                    ui.separator();
                }
            }
            if !chapter_only && !wide && self.toc {
                return;
            }
            let requested = self.jump.take();
            let mut visible = None;
            egui::ScrollArea::vertical()
                .id_salt(("manual-body", self.location.chapter))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        // Keep reading paragraphs and tables at a comfortable
                        // width even on the default 1920-point window.
                        ui.set_width(ui.available_width().min(920.));
                        ui.set_max_width(ui.available_width().min(920.));
                        for c in chapters(lang) {
                            if c.id != self.location.chapter {
                                continue;
                            }
                            for (index, b) in c.blocks.iter().enumerate() {
                                let loc = Location {
                                    chapter: c.id,
                                    block: index,
                                };
                                if index > 0 && matches!(b.kind, Kind::Heading) {
                                    ui.add_space(8.);
                                }
                                let r = self.draw_block(ui, b, loc);
                                if visible.is_none()
                                    && r.rect.bottom() >= ui.clip_rect().top()
                                    && r.rect.top() <= ui.clip_rect().bottom()
                                {
                                    visible = Some(loc);
                                }
                                if requested == Some(loc) {
                                    r.scroll_to_me(Some(egui::Align::Min));
                                }
                                if let Some(image) = b.image {
                                    textures.draw(ui, image, ui.available_width());
                                }
                                ui.add_space(match b.kind {
                                    Kind::Heading => 8.,
                                    Kind::Table => 1.,
                                    _ if b.marker_end > 0 => 3.,
                                    _ => 8.,
                                });
                            }
                        }
                    });
                });
            if requested.is_none()
                && let Some(loc) = visible
            {
                self.location = loc;
            }
        });
        if let Some(id) = go {
            self.choose_chapter(id);
        }
    }
}
fn manual_style(ui: &mut egui::Ui, size: u8) {
    for (kind, font) in &mut ui.style_mut().text_styles {
        font.size = f32::from(size)
            + if *kind == egui::TextStyle::Heading {
                4.
            } else {
                0.
            };
    }
}
#[derive(Default)]
struct Textures {
    images: std::collections::HashMap<&'static str, egui::TextureHandle>,
}
impl Textures {
    fn draw(&mut self, ui: &mut egui::Ui, name: &'static str, max: f32) {
        let bytes = match name {
            "hex" => HEX_IMAGE,
            "comparison" => COMPARE_IMAGE,
            _ => ABOUT_IMAGE,
        };
        if !self.images.contains_key(name)
            && let Ok(image) = image::load_from_memory(bytes)
        {
            let rgba = image.to_rgba8();
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                &rgba,
            );
            self.images.insert(
                name,
                ui.ctx()
                    .load_texture(name, color, egui::TextureOptions::LINEAR),
            );
        }
        if let Some(t) = self.images.get(name) {
            let size = t.resolution_vec2();
            let ratio = (max.max(1.) / size.x).min(1.);
            ui.image((t.id(), size * ratio));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrontKind {
    Context(&'static str),
    About,
}
struct Front {
    kind: FrontKind,
    focus: Option<Id>,
    cursor: Option<egui::text::CCursorRange>,
    field: Option<Id>,
    owner: Option<DocumentId>,
    revision: u64,
    content: Option<(u64, u64)>,
    compare: Option<(usize, u64)>,
    reader: Reader,
    expanded: bool,
}
/// Non-modal auxiliary surfaces whose controls may leave focus on the
/// grid. A surface owns contextual Help only after actual interaction and
/// while painted on the current page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    Checksum,
    Inspector,
    OptionPanel,
    Differences,
}
impl Surface {
    fn topic(self) -> &'static str {
        match self {
            Self::Checksum => "checksum",
            Self::Inspector => "inspector",
            Self::OptionPanel => "option-table",
            Self::Differences => "compare",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct SurfaceOwner {
    surface: Surface,
    page: Option<DocumentId>,
    revision: u64,
}
#[derive(Default)]
pub(super) struct Help {
    pub open: bool,
    pub active: bool,
    previous: Option<DocumentId>,
    pub close_all: bool,
    settings_location: Option<(Lang, Location)>,
    surface: Option<SurfaceOwner>,
    surface_seen: bool,
    reader: Reader,
    front: Option<Front>,
    restore: Option<Front>,
    textures: Textures,
    backdrop: Option<(f32, Vec<egui::epaint::ClippedShape>)>,
}
impl Help {
    // Keep only the previous frame's paint list, never its interactive widgets.
    // Foreground Help must not route input to any covered control.
    pub(super) fn remember_backdrop(&mut self, ctx: &egui::Context) {
        let (order, transforms) =
            ctx.memory(|m| (m.layer_ids().collect::<Vec<_>>(), m.to_global.clone()));
        let shapes = ctx.graphics(Clone::clone).drain(&order, &transforms);
        self.backdrop = Some((ctx.pixels_per_point(), shapes));
    }
    pub(super) fn paint_backdrop(&self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        // A changed scale can invalidate cached font glyphs. In that case,
        // a theme-matched neutral background is safer than replaying them.
        ui.painter()
            .rect_filled(screen, 0., ui.visuals().panel_fill);
        if let Some((scale, shapes)) = &self.backdrop
            && *scale == ctx.pixels_per_point()
        {
            ctx.graphics_mut(|graphics| {
                let list = graphics.entry(ui.layer_id());
                for shape in shapes {
                    let idx = list.add(shape.clip_rect.intersect(screen), shape.shape.clone());
                    list.mutate_shape(idx, |entry| {
                        entry.transform_after_tessellation = shape.transform_after_tessellation
                    });
                }
            });
        }
    }
    pub fn front_open(&self) -> bool {
        self.front.is_some()
    }
    pub(super) fn clear_surface(&mut self) {
        self.surface = None;
        self.surface_seen = false;
    }
    pub(super) fn start_surface_frame(&mut self, clear: bool) {
        if clear {
            self.clear_surface();
        }
        self.surface_seen = false;
    }
    pub(super) fn finish_surface_frame(&mut self) {
        if !self.surface_seen {
            self.clear_surface();
        }
    }
    pub(super) fn claim_surface(
        &mut self,
        surface: Surface,
        page: Option<DocumentId>,
        revision: u64,
    ) {
        if self.active || page.is_none() {
            return;
        }
        self.surface = Some(SurfaceOwner {
            surface,
            page,
            revision,
        });
        // A command requests a surface; its actual paint confirms visibility.
        self.surface_seen = false;
    }
    pub(super) fn see_surface(
        &mut self,
        surface: Surface,
        page: Option<DocumentId>,
        revision: u64,
        ctx: &egui::Context,
        region: (egui::Rect, egui::LayerId),
        interactive: bool,
    ) {
        if self.active || page.is_none() || !interactive {
            return;
        }
        let owner = SurfaceOwner {
            surface,
            page,
            revision,
        };
        if self.surface == Some(owner) {
            self.surface_seen = true;
        }
        let (rect, layer) = region;
        let clicked = ctx.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if clicked.is_some_and(|pos| rect.contains(pos) && ctx.layer_id_at(pos) == Some(layer)) {
            self.surface = Some(owner);
            self.surface_seen = true;
        }
    }
    fn current_surface(&self, page: Option<DocumentId>, revision: u64) -> Option<Surface> {
        self.surface
            .filter(|o| {
                o.page == page && o.revision == revision && self.surface_seen && !self.active
            })
            .map(|o| o.surface)
    }
    #[cfg(test)]
    pub(super) fn reading_for_test(&self) -> (&'static str, usize, usize, bool) {
        (
            self.reader.location.chapter,
            self.reader.location.block,
            self.reader.history.len(),
            self.reader.toc,
        )
    }
    pub fn dismiss_for_exit(&mut self, ctx: &egui::Context) {
        self.front = None;
        ctx.request_repaint();
    }
}
fn pressed(ctx: &egui::Context, key: Key, ctrl: bool, shift: bool) -> bool {
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key{key:k,pressed:true,repeat:false,modifiers:m,..} if *k==key && m.ctrl==ctrl && m.shift==shift && !m.alt && !m.mac_cmd)))
}
impl App {
    pub(super) fn open_manual(&mut self, ctx: &egui::Context, target: Option<&str>) {
        if !self.help.active {
            self.help.previous = self.ws.active;
            self.help.clear_surface();
            self.ws.supersede_copy();
            self.ws.depart_to_manual();
            self.cancel_edit();
            self.grid.reset();
            self.focus_grid = false;
            self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
            self.help.active = true;
        }
        self.help.open = true;
        if let Some(context) = target {
            self.help.reader.go(topic_location(self.ws.lang, context));
        }
        ctx.request_repaint();
    }
    pub(super) fn close_manual(&mut self, ctx: &egui::Context) {
        self.help.open = false;
        self.help.reader = Reader::default();
        if !std::mem::take(&mut self.help.active) {
            return;
        }
        let prior = self.help.previous.take().filter(|id| {
            self.ws.tabs.iter().any(|t| t.id == *id)
                || self.ws.comparison().is_some_and(|c| c.page_id == *id)
        });
        let fallback = self
            .ws
            .comparison()
            .map(|c| c.page_id)
            .or_else(|| self.ws.tabs.last().map(|t| t.id));
        if let Some(id) = prior.or(fallback) {
            self.select_help_page(id);
        }
        ctx.request_repaint();
    }
    pub(super) fn select_help_page(&mut self, id: DocumentId) {
        let was_help = std::mem::take(&mut self.help.active);
        self.help.clear_surface();
        if self.ws.comparison().is_some_and(|c| c.page_id == id) {
            if was_help {
                self.ws.resume_comparison_from_manual();
            } else {
                self.ws.enter_comparison();
            }
        } else {
            self.ws.switch(id);
        }
        self.grid.reset();
        self.focus_grid = true;
    }
    pub(super) fn cycle_help_pages(&mut self, ctx: &egui::Context, back: bool) {
        if !self.help.open {
            self.ws.cycle(back);
            return;
        }
        let mut pages: Vec<_> = self.ws.tabs.iter().map(|t| Some(t.id)).collect();
        if let Some(c) = self.ws.comparison() {
            pages.push(Some(c.page_id));
        }
        pages.push(None);
        let current = if self.help.active {
            None
        } else {
            self.ws.active
        };
        let pos = pages
            .iter()
            .position(|id| *id == current)
            .unwrap_or(pages.len() - 1);
        let next = if back {
            (pos + pages.len() - 1) % pages.len()
        } else {
            (pos + 1) % pages.len()
        };
        if let Some(id) = pages[next] {
            self.select_help_page(id);
        } else {
            self.open_manual(ctx, None);
        }
    }
    fn active_help_surface(&self) -> Option<Surface> {
        self.help
            .current_surface(self.ws.active, self.ws.tab_revision())
            .filter(|surface| match surface {
                Surface::Checksum => self.show_checksum && self.ws.active_tab().is_some(),
                Surface::Inspector => self.inspecting && !self.option_panel.tab,
                Surface::OptionPanel => {
                    self.inspecting && self.option_panel.tab && !self.ws.comparison_active()
                }
                Surface::Differences => {
                    self.ws.comparison_active() && self.ws.comparison().is_some_and(|c| c.list_open)
                }
            })
    }
    fn front_snapshot(&self, kind: FrontKind, ctx: &egui::Context) -> Front {
        let surface = self.active_help_surface();
        let focus = ctx.memory(|m| m.focused()).filter(|id| {
            surface.is_none()
                || (!self.current_search_help_field(*id)
                    && !self.current_comparison_help_field(*id))
        });
        let field = focus.filter(|id| {
            !self.modal()
                && (self.current_search_help_field(*id) || self.current_comparison_help_field(*id))
        });
        Front {
            kind,
            focus,
            field,
            cursor: focus
                .and_then(|id| egui::TextEdit::load_state(ctx, id))
                .and_then(|state| state.cursor.char_range()),
            owner: self.ws.active,
            revision: self.ws.tab_revision(),
            content: self
                .ws
                .active_tab()
                .map(|t| (t.identity(), t.content_version())),
            compare: self
                .ws
                .comparison()
                .filter(|_| self.ws.comparison_active())
                .map(|c| (c.view.side, c.revision())),
            reader: Reader::default(),
            expanded: false,
        }
    }
    fn context_topic(&self, ctx: &egui::Context) -> Option<&'static str> {
        if self.table.is_some() || self.option_panel.modal() {
            return Some("option-table");
        }
        if self.help.active && !self.modal() {
            return None;
        }
        if self.preferences.draft.is_some() {
            Some(match self.layout.state.settings_category {
                1 => "navigate",
                2 => "compare",
                3 => "file-defaults",
                _ => "settings",
            })
        } else if self.bookmarks_ui.open() {
            Some("bookmarks")
        } else if self.recent_ui.managing || self.ws.recent_retry.is_some() {
            Some("recent")
        } else if self.ws.array_modal() {
            Some("array")
        } else if self.output_modal() {
            Some(if self.export.save.is_some() {
                "save"
            } else {
                "export"
            })
        } else if self.comparison_ui.pair.is_some() || self.ws.comparison_pending().is_some() {
            Some("compare")
        } else if self.pending_checksum.is_some() {
            Some("checksum")
        } else if self.search.pending.is_some() {
            Some("find")
        } else if self.open_options.is_some()
            || self.pending_open.is_some()
            || self.ws.format_prompt.is_some()
        {
            Some("open")
        } else if let Some(number) = &self.number {
            Some(if number.range { "range" } else { "jump" })
        } else if self.new_dialog.is_some() {
            Some("new")
        } else if self.bits.is_some() {
            Some("bits")
        } else if self.pattern_dialog.is_some() {
            Some("sequence")
        } else if self.size_dialog.is_some() {
            Some("size")
        } else if self.transfer.is_some() {
            Some("transfer")
        } else if self.ws.reload_prompt.is_some() || self.external_prompt.is_some() {
            Some("reload")
        } else if self.ws.discard_prompt.is_some() {
            Some("unsaved-close")
        } else if self.ws.close_prompt.is_some() || self.ws.closing() {
            Some("busy-close")
        } else if self.modal() {
            Some("busy")
        } else if self.help.active {
            None
        } else if let Some(surface) = self.active_help_surface() {
            Some(surface.topic())
        } else if self.owns_search(ctx) {
            Some(if self.owns_replacement(ctx) {
                "replace"
            } else {
                "find"
            })
        } else if self.ws.comparison_active() && self.compare_search_has_focus(ctx) {
            Some("compare-search")
        } else {
            None
        }
    }

    pub(super) fn open_about(&mut self, ctx: &egui::Context) {
        self.help.front = Some(self.front_snapshot(FrontKind::About, ctx));
        self.ws.supersede_copy();
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
        ctx.request_repaint();
    }
    fn close_help_front(&mut self, ctx: &egui::Context) {
        self.help.restore = self.help.front.take();
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
        ctx.request_repaint();
    }
    pub(super) fn restore_help_focus(&mut self, ctx: &egui::Context) {
        let Some(front) = self.help.restore.take() else {
            return;
        };
        let now = self.front_snapshot(front.kind, ctx);
        let valid = front.owner == now.owner
            && front.revision == now.revision
            && front.content == now.content
            && front.compare == now.compare
            && if let Some(id) = front.field {
                !self.modal()
                    && (self.current_search_help_field(id)
                        || self.current_comparison_help_field(id))
            } else {
                match front.kind {
                    FrontKind::Context(topic) => self.context_topic(ctx) == Some(topic),
                    FrontKind::About => true,
                }
            };
        if !valid {
            self.ws.success(msg!(
                "原操作狀態已變更",
                "The original operation has changed."
            ));
            return;
        }
        if let Some(id) = front.focus {
            if let Some(cursor) = front.cursor
                && let Some(mut state) = egui::TextEdit::load_state(ctx, id)
            {
                state.cursor.set_char_range(Some(cursor));
                state.store(ctx, id);
            }
            ctx.memory_mut(|m| m.request_focus(id));
            if front.field == Some(id) {
                self.restore_search_help_field(id);
                self.restore_comparison_help_field(id);
            }
            if let Some(dialog) = &mut self.pattern_dialog {
                dialog.restore_field_after_help(id);
            }
        }
    }
    // Handle F1 before any owner-specific key routing. IME and native pickers
    // keep their input, including their completion frame.
    pub(super) fn help_f1(&mut self, ctx: &egui::Context) {
        let ime_events = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        if self.ime
            || ime_events
            || self.picker.is_some()
            || !ctx.input(|i| i.focused)
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        if pressed(ctx, Key::F1, false, false) {
            ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::F1);
            });
            if self.help.front_open() || (self.help.active && self.context_topic(ctx).is_none()) {
                return;
            }
            if let Some(topic) = self.context_topic(ctx) {
                let mut front = self.front_snapshot(FrontKind::Context(topic), ctx);
                front.reader.location = topic_location(self.ws.lang, topic);
                self.help.front = Some(front);
                self.drain_help_input(ctx);
                self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
                // Do not route a held lower pointer or clipboard command.
                self.ws.supersede_copy();
            } else {
                self.open_manual(
                    ctx,
                    Some(if self.ws.comparison_active() {
                        "compare"
                    } else if self.ws.active.is_some() {
                        "navigate"
                    } else {
                        "open"
                    }),
                );
                self.drain_help_input(ctx);
            }
        }
    }
    fn read_help_ime(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            for e in &i.events {
                if let egui::Event::Ime(e) = e {
                    match e {
                        egui::ImeEvent::Preedit { text, .. } => self.ime = !text.is_empty(),
                        egui::ImeEvent::Commit(_) => self.ime = false,
                        _ => {}
                    }
                }
            }
        });
    }
    pub(super) fn manual_keys(&mut self, ctx: &egui::Context) {
        self.read_help_ime(ctx);
        if self.ime
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
        {
            return;
        }
        let lang = self.ws.lang;
        if pressed(ctx, Key::W, true, false) {
            self.close_manual(ctx);
            self.drain_help_input(ctx);
            return;
        }
        for back in [false, true] {
            if pressed(ctx, Key::Tab, true, back) {
                self.cycle_help_pages(ctx, back);
                self.drain_help_input(ctx);
                return;
            }
        }
        if pressed(ctx, Key::O, true, false) {
            self.execute(Command::Open(false), ctx);
            self.drain_help_input(ctx);
            return;
        }
        if pressed(ctx, Key::N, true, false) {
            self.execute(Command::New, ctx);
            self.drain_help_input(ctx);
            return;
        }
        if pressed(ctx, Key::Comma, true, false) {
            self.open_preferences(ctx);
            self.drain_help_input(ctx);
            return;
        }
        for (key, ctrl, shift) in [
            (Key::F, true, false),
            (Key::F3, false, false),
            (Key::F3, false, true),
            (Key::Escape, false, false),
        ] {
            if pressed(ctx, key, ctrl, shift)
                && self.help.reader.search_key(ctx, lang, key, shift, ctrl)
            {
                let modifiers = Modifiers {
                    ctrl,
                    shift,
                    ..Default::default()
                };
                ctx.input_mut(|i| {
                    i.consume_key(modifiers, key);
                });
                return;
            }
        }
        if self.help.reader.search_open && ctx.memory(|m| m.has_focus(Id::unique("manual-query"))) {
            self.route_text_clipboard(ctx);
        }
    }
    fn drain_help_input(&self, ctx: &egui::Context) {
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_) | egui::Event::WindowFocused(_)
                )
            })
        });
    }
    pub(super) fn keep_help_settings_location(&mut self) {
        if self.preferences.draft.is_some() {
            if self.help.settings_location.is_none() {
                self.help.settings_location = Some((
                    self.help.reader.language.unwrap_or(self.ws.lang),
                    self.help.reader.location,
                ));
            }
        } else if let Some((lang, loc)) = self.help.settings_location.take()
            && lang == self.ws.lang
        {
            self.help.reader.location = loc;
            self.help.reader.jump = Some(loc);
        }
    }
    pub(super) fn draw_manual(&mut self, ui: &mut egui::Ui) {
        let size = self.shown_preferences.manual_size;
        self.help
            .reader
            .body(ui, self.ws.lang, &mut self.help.textures, true, false, size);
    }
    // A foreground Help panel does not rebuild the covered widgets, so the
    // UI library cannot deliver release/shortcut events to an old approval.
    pub(super) fn draw_help_front(&mut self, ctx: &egui::Context) {
        let Some(mut front) = self.help.front.take() else {
            return;
        };
        self.read_help_ime(ctx);
        let lang = self.ws.lang;
        let mut dismiss = false;
        let esc = self.fresh_escape(ctx) && !egui::Popup::is_any_open(ctx);
        let screen = ctx.content_rect();
        let size = self.shown_preferences.manual_size;
        let shade = if ctx.theme() == egui::Theme::Dark {
            85
        } else {
            45
        };
        let modal = egui::Modal::new(Id::unique("help-foreground"))
            .backdrop_color(egui::Color32::from_black_alpha(shade));
        modal.show(ctx, |ui| {
            ui.set_width((screen.width() - 42.).clamp(
                200.,
                if front.kind == FrontKind::About {
                    520.
                } else {
                    860.
                },
            ));
            if matches!(front.kind, FrontKind::Context(_)) && ui.visuals().dark_mode {
                ui.visuals_mut().override_text_color = Some(egui::Color32::WHITE);
            }
            dismiss |= super::dialog_heading(
                ui,
                match front.kind {
                    FrontKind::About => lang.text("關於 BinEditor Tool", "About BinEditor Tool"),
                    _ => lang.text("情境說明", "Contextual Help"),
                },
            );
            match front.kind {
                FrontKind::Context(topic) => {
                    if front.expanded {
                        egui::ScrollArea::vertical()
                            .id_salt("context-content")
                            .max_height((screen.height() - 160.).max(80.))
                            .show(ui, |ui| {
                                front.reader.body(
                                    ui,
                                    lang,
                                    &mut self.help.textures,
                                    false,
                                    true,
                                    size,
                                )
                            });
                        if ui
                            .button(lang.text("返回摘要", "Back to summary"))
                            .clicked()
                        {
                            front.expanded = false;
                        }
                    } else {
                        if let Some((chapter, block)) = topic_summary(lang, topic) {
                            ui.scope(|ui| {
                                manual_style(ui, size);
                                ui.heading(&chapter.title);
                                let loc = topic_location(lang, topic);
                                front.reader.draw_block(ui, block, loc);
                            });
                        }
                        if ui
                            .button(lang.text("閱讀完整章節", "Read full chapter"))
                            .clicked()
                        {
                            front.expanded = true;
                            front.reader.go(topic_location(lang, topic));
                        }
                    }
                }
                FrontKind::About => {
                    egui::ScrollArea::vertical()
                        .id_salt(("about-content", front.expanded))
                        .max_height((screen.height() - 145.).max(80.))
                        .show(ui, |ui| {
                            if !front.expanded {
                                ui.horizontal_wrapped(|ui| {
                                    self.help.textures.draw(ui, "about", 80.);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new("BinEditor Tool")
                                                .strong()
                                                .size(22.),
                                        );
                                        ui.label(format!(
                                            "{} {}",
                                            lang.text("版本", "Version"),
                                            env!("CARGO_PKG_VERSION")
                                        ));
                                    });
                                });
                                ui.separator();
                                egui::Grid::new("about-fields")
                                    .num_columns(2)
                                    .min_col_width(125.)
                                    .max_col_width(340.)
                                    .spacing([18., 5.])
                                    .show(ui, |ui| {
                                        for (label, value) in version_fields(self) {
                                            ui.strong(label);
                                            ui.add(egui::Label::new(value).wrap().selectable(true));
                                            ui.end_row();
                                        }
                                    });
                            } else {
                                ui.label(concat!(
                                    "image ",
                                    env!("BINEDITOR_IMAGE"),
                                    " · pulldown-cmark ",
                                    env!("BINEDITOR_PULLDOWN_CMARK"),
                                    " · arboard ",
                                    env!("BINEDITOR_ARBOARD"),
                                    " · rfd ",
                                    env!("BINEDITOR_RFD"),
                                    " · serde_json ",
                                    env!("BINEDITOR_SERDE_JSON"),
                                    " · sys-locale ",
                                    env!("BINEDITOR_SYS_LOCALE")
                                ));
                                #[cfg(target_os = "linux")]
                                ui.label(concat!(
                                    "async-io ",
                                    env!("BINEDITOR_ASYNC_IO"),
                                    " · futures-lite ",
                                    env!("BINEDITOR_FUTURES_LITE"),
                                    " · zbus ",
                                    env!("BINEDITOR_ZBUS")
                                ));
                                for (title, text) in LICENSES {
                                    ui.collapsing(*title, |ui| {
                                        ui.add(egui::Label::new(*text).selectable(true).wrap());
                                    });
                                }
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(lang.text("複製版本資訊", "Copy version information"))
                            .clicked()
                        {
                            ui.ctx().copy_text(version_info(self));
                        }
                        if ui
                            .button(if front.expanded {
                                lang.text("返回關於", "Back to About")
                            } else {
                                lang.text("檢視授權", "View licenses")
                            })
                            .clicked()
                        {
                            front.expanded = !front.expanded;
                        }
                    });
                }
            }
            if let Some(error) = &self.ws.failure {
                egui::ScrollArea::vertical()
                    .id_salt("help-current-error")
                    .max_height(48.)
                    .show(ui, |ui| {
                        ui.colored_label(ui.visuals().error_fg_color, error.get(lang));
                    });
            }
        });
        if esc && front.kind == FrontKind::About && front.expanded {
            front.expanded = false;
        } else {
            dismiss |= esc;
        }
        self.help.front = Some(front);
        if ctx.output(|o| {
            o.commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(_)))
        }) {
            self.ws.supersede_copy();
        }
        if dismiss {
            self.close_help_front(ctx);
            self.drain_help_input(ctx);
        }
    }
}
fn version_fields(app: &App) -> Vec<(&'static str, String)> {
    let lang = app.ws.lang;
    let missing = lang.text("無法取得", "Unavailable");
    let value = |v: &'static str| if v.is_empty() { missing } else { v }.to_owned();
    let language = if lang == Lang::En {
        "English"
    } else {
        "繁體中文"
    };
    vec![
        (
            lang.text("系統環境", "Platform"),
            format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
        ),
        ("Rust", value(env!("BINEDITOR_RUST"))),
        ("egui", value(env!("BINEDITOR_EGUI"))),
        ("eframe", value(env!("BINEDITOR_EFRAME"))),
        (
            lang.text("設定模式", "Settings mode"),
            app.layout.mode(lang).to_owned(),
        ),
        (
            lang.text("語言", "Language"),
            match app.preference {
                Preference::System => format!("{} ({language})", lang.text("跟隨系統", "System")),
                Preference::Fixed(_) => language.to_owned(),
            },
        ),
        (
            lang.text("主題", "Theme"),
            match app.theme {
                ThemePreference::System => lang.text("跟隨系統", "System"),
                ThemePreference::Light => lang.text("淺色", "Light"),
                ThemePreference::Dark => lang.text("深色", "Dark"),
            }
            .to_owned(),
        ),
    ]
}
fn version_info(app: &App) -> String {
    let mut text = concat!("BinEditor Tool ", env!("CARGO_PKG_VERSION")).to_owned();
    for (label, value) in version_fields(app) {
        text.push_str(&format!("\n{label}: {value}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_structured_tables_and_dark_highlight_keep_cell_text_white() {
        for lang in [Lang::En, Lang::Zh] {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            ctx.set_visuals(egui::Visuals::dark());
            let chapter = chapters(lang).iter().find(|c| c.id == "checksum").unwrap();
            let (index, row) = chapter
                .blocks
                .iter()
                .enumerate()
                .find(|(_, b)| b.header && b.text.contains("CRC-16/MODBUS"))
                .unwrap();
            assert_eq!(row.cells.len(), 3);
            assert!(chapter.blocks.iter().any(|b| b.text.starts_with("1. ")));
            let shortcuts = chapters(lang).iter().find(|c| c.id == "shortcuts").unwrap();
            assert_eq!(shortcuts.blocks.iter().filter(|b| b.header).count(), 6);
            assert_eq!(
                shortcuts
                    .blocks
                    .iter()
                    .filter(|b| b.cells.len() == 3 && !b.header)
                    .count(),
                42
            );
            let mut reader = Reader {
                query: "CRC-16/MODBUS".into(),
                ..Default::default()
            };
            reader.find(lang, true);
            let loc = Location {
                chapter: chapter.id,
                block: index,
            };
            reader.selected = reader
                .matches
                .iter()
                .position(|h| h.location == loc)
                .unwrap();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(680., 440.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(620.);
                    let r = reader.draw_block(ui, row, loc);
                    assert!(r.rect.width() <= 621.);
                },
            );
            out.textures_delta.clear();
            let texts = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text(),
                        t.galley.rect.translate(t.pos.to_vec2()),
                        s.clip_rect,
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let a = texts
                .iter()
                .find(|(s, _, _)| *s == "CRC-16/MODBUS")
                .unwrap()
                .1;
            let b = texts
                .iter()
                .find(|(s, _, _)| *s == "CRC-32/ISO-HDLC")
                .unwrap()
                .1;
            assert!(a.right() < b.left());
            let mut job = ctx.run_ui(Default::default(), |ui| {
                let job = reader.text_job(ui, row, loc, row.cells[1].clone());
                assert!(
                    job.sections
                        .iter()
                        .all(|s| s.format.color == egui::Color32::WHITE)
                );
                assert!(
                    job.sections
                        .iter()
                        .any(|s| s.format.background == egui::Color32::from_rgb(126, 78, 4))
                );
            });
            job.textures_delta.clear();
        }
    }

    #[test]
    fn help_manual_emphasis_and_wrapped_steps_keep_search_and_font_size() {
        for (lang, size, dark, phrase, button) in [
            (Lang::Zh, 16, false, "按套用", "套用"),
            (Lang::En, 20, true, "Choose Apply", "Apply"),
        ] {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            let chapter = chapters(lang).iter().find(|c| c.id == "settings").unwrap();
            let (index, block) = chapter
                .blocks
                .iter()
                .enumerate()
                .find(|(_, b)| b.marker_end > 0 && b.text.contains(phrase))
                .unwrap();
            assert_eq!(&block.text[..block.marker_end], "3. ");
            let loc = Location {
                chapter: chapter.id,
                block: index,
            };
            let mut reader = Reader {
                query: phrase.into(),
                ..Default::default()
            };
            reader.find(lang, true);
            assert!(reader.matches.iter().any(|h| h.location == loc));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(680., 440.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    manual_style(ui, size);
                    ui.set_width(210.);
                    ui.set_max_width(210.);
                    let job = reader.text_job(ui, block, loc, block.marker_end..block.text.len());
                    assert!(
                        job.sections
                            .iter()
                            .all(|s| s.format.font_id.size == f32::from(size))
                    );
                    if dark {
                        assert!(
                            job.sections
                                .iter()
                                .all(|s| s.format.color == egui::Color32::WHITE)
                        );
                    }
                    let mut emphasized = false;
                    let mut normal_search = false;
                    for section in &job.sections {
                        let text = &job.text[section.byte_range.start.0..section.byte_range.end.0];
                        if text == button {
                            emphasized |= section.format.underline.width >= 1.
                                && section.format.background != egui::Color32::TRANSPARENT;
                        } else if section.format.underline.width == 0. {
                            normal_search |=
                                section.format.background != egui::Color32::TRANSPARENT;
                        }
                    }
                    assert!(
                        emphasized && normal_search,
                        "highlight spans regular and emphasized runs"
                    );
                    let response = reader.draw_block(ui, block, loc);
                    assert!(response.rect.width() <= 211.);
                },
            );
            out.textures_delta.clear();
            let texts = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text(), t.pos, t.galley.rows.len())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let (_, marker, _) = texts.iter().find(|(text, _, _)| *text == "3. ").unwrap();
            let (_, body, rows) = texts
                .iter()
                .find(|(text, _, _)| text.contains(phrase))
                .unwrap();
            assert!(body.x > marker.x);
            assert!(*rows > 1, "long item wraps under its own text");
        }
    }

    #[test]
    fn help_reader_has_aligned_visible_chapters_and_search_wrap() {
        assert_eq!(
            chapters(Lang::En).iter().map(|c| c.id).collect::<Vec<_>>(),
            chapters(Lang::Zh).iter().map(|c| c.id).collect::<Vec<_>>()
        );
        for (lang, word) in [(Lang::En, "crc"), (Lang::Zh, "書籤")] {
            let mut reader = Reader {
                query: word.into(),
                ..Default::default()
            };
            reader.language(lang);
            let expected = chapters(lang)
                .iter()
                .flat_map(|c| &c.blocks)
                .map(|b| b.text.to_ascii_lowercase().matches(word).count())
                .sum::<usize>();
            assert!(expected > 1);
            assert_eq!(reader.matches.len(), expected);
            reader.find(lang, true);
            assert_eq!(reader.location, reader.matches[0].location);
            reader.step(true);
            assert_eq!(reader.selected, expected - 1);
            assert!(reader.wrapped);
            reader.step(false);
            assert_eq!(reader.selected, 0);
            assert!(reader.wrapped);
            reader.query = "help/hex-ascii.png".into();
            reader.find(lang, true);
            assert!(reader.matches.is_empty());
            reader.query.clear();
            reader.find(lang, true);
            assert!(reader.matches.is_empty());
        }
    }

    #[test]
    fn help_operation_anchors_and_summaries_match_both_guides() {
        for (topic, chapter, anchor, en, zh) in [
            (
                "jump",
                "navigate",
                "op-jump",
                &["Ctrl+G", "HEX/DEC", "Byte address"][..],
                &["Ctrl+G", "HEX／DEC", "Byte 位址"][..],
            ),
            (
                "range",
                "navigate",
                "op-range",
                &["Ctrl+Shift+G", "end address (inclusive)", "nonzero length"],
                &["Ctrl+Shift+G", "結束位址（含）", "非零長度"],
            ),
            (
                "sequence",
                "editing",
                "op-sequence",
                &["complete HEX Bytes", "half-Byte", "preview", "confirm"],
                &["完整 HEX", "半碼", "預覽", "確認"],
            ),
            (
                "array",
                "inspector",
                "op-copy-array",
                &["Copy as C array", "1 MiB", "Gaps"],
                &["複製為 C 陣列", "1 MiB", "空缺"],
            ),
            (
                "unsaved-close",
                "save",
                "op-unsaved-close",
                &["Save, discard or cancel", "earlier saves"],
                &["儲存、捨棄或取消", "成功的儲存"],
            ),
            (
                "busy-close",
                "busy",
                "op-busy-close",
                &["Wait then close", "Cancel work then close"],
                &["等待後關閉", "取消工作並關閉"],
            ),
            (
                "compare-search",
                "compare",
                "op-compare-search",
                &["Ctrl+F", "comparison search", "active side"],
                &["Ctrl+F", "比較搜尋", "作用側"],
            ),
        ] {
            for (lang, expected) in [(Lang::En, en), (Lang::Zh, zh)] {
                let loc = topic_location(lang, topic);
                assert_eq!(loc.chapter, chapter);
                assert!(loc.block > 0, "{topic}/{lang:?} anchor missing");
                let (c, b) = topic_summary(lang, topic).unwrap();
                assert_eq!(b.anchor.as_deref(), Some(anchor));
                assert!(std::ptr::eq(b, &c.blocks[loc.block]));
                for word in expected {
                    assert!(
                        b.text.contains(word),
                        "{topic}/{lang:?} missing {word}: {}",
                        b.text
                    );
                }
                let mut reader = Reader {
                    query: anchor.into(),
                    ..Default::default()
                };
                reader.find(lang, true);
                assert!(
                    reader.matches.is_empty(),
                    "hidden anchor searchable: {anchor}"
                );
            }
        }
    }
    #[test]
    fn help_language_preference_and_effective_language_are_distinct() {
        let ctx = egui::Context::default();
        let mut app = App::empty(&ctx);
        for (lang, system, fixed) in [
            (Lang::En, "Language: System (English)", "Language: English"),
            (Lang::Zh, "語言: 跟隨系統 (繁體中文)", "語言: 繁體中文"),
        ] {
            app.ws.lang = lang;
            app.preference = Preference::System;
            let followed = version_info(&app);
            app.preference = Preference::Fixed(lang);
            let selected = version_info(&app);
            assert!(followed.lines().any(|l| l == system));
            assert!(selected.lines().any(|l| l == fixed));
            assert_eq!(followed.lines().count(), 8);
            assert_eq!(selected.lines().count(), 8);
            assert!(!followed.contains("Build commit") && !selected.contains("提交短碼"));
            assert_ne!(selected, followed);
        }
    }
    #[test]
    fn help_resources_decode_without_runtime_files_and_version_is_allowlisted() {
        for image in [HEX_IMAGE, COMPARE_IMAGE] {
            assert!(
                image::load_from_memory_with_format(image, image::ImageFormat::Png)
                    .unwrap()
                    .width()
                    > 100
            );
        }
        let icon = image::load_from_memory_with_format(ABOUT_IMAGE, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(icon.dimensions(), (1254, 1254));
        assert_eq!(icon.get_pixel(0, 0).0[3], 0);
        let ctx = egui::Context::default();
        let app = App::empty(&ctx);
        let value = version_info(&app);
        assert!(value.starts_with(concat!("BinEditor Tool ", env!("CARGO_PKG_VERSION"), "\n")));
        assert_eq!(value.lines().count(), 8);
        assert!(!value.contains("Build commit") && !value.contains("(modified)"));
        for label in [
            "Platform:",
            "Rust:",
            "egui:",
            "eframe:",
            "Settings mode:",
            "Language:",
            "Theme:",
        ] {
            assert!(value.lines().any(|l| l.starts_with(label)));
        }
        for (name, license) in LICENSES {
            assert!(!name.is_empty());
            assert!(license.len() > 700);
        }
        for lang in [Lang::En, Lang::Zh] {
            let c = chapters(lang).iter().find(|c| c.id == "checksum").unwrap();
            assert!(c.blocks.iter().any(|b| b.text.contains("4B37")));
            assert!(c.blocks.iter().any(|b| b.text.contains("CBF43926")));
        }
    }
}
