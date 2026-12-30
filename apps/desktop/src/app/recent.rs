//! Recent paths are only recorded after Workspace has accepted an open.
use super::*;
use crate::layout::Recent;
use std::{collections::HashMap, path::PathBuf};

#[derive(Default)]
pub(super) struct Panel {
    pub managing: bool,
    pub confirm: Option<Vec<Recent>>,
    cleared: u64,
    removed: HashMap<PathBuf, u64>,
    hover_many: bool,
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Binary => "BIN",
        Format::IntelHex => "Intel HEX",
    }
}
fn display_path(path: &std::path::Path) -> String {
    if let Some(s) = path.to_str()
        && s.chars().any(char::is_control)
    {
        format!("{path:?}")
    } else {
        source_text(path)
    }
}
fn label(entry: &Recent, list: &[Recent], lang: Lang) -> String {
    let name = entry.path.file_name().unwrap_or(entry.path.as_os_str());
    let mut name = display_path(std::path::Path::new(name));
    if list
        .iter()
        .any(|other| other.path != entry.path && other.path.file_name() == entry.path.file_name())
        && let Some(parent) = entry.path.parent()
    {
        // Keep the distinguishing path even when folder names coincide.
        let peers = list
            .iter()
            .filter(|other| {
                other.path != entry.path && other.path.file_name() == entry.path.file_name()
            })
            .collect::<Vec<_>>();
        let components = parent.components().collect::<Vec<_>>();
        let mut suffix = parent.to_owned();
        for len in 1..=components.len() {
            let candidate: PathBuf = components[components.len() - len..].iter().collect();
            if peers
                .iter()
                .all(|other| !other.path.parent().is_some_and(|p| p.ends_with(&candidate)))
            {
                suffix = candidate;
                break;
            }
        }
        name = format!("{} / {}", name, display_path(&suffix));
    }
    let access = if entry.read_only {
        lang.text(" · 指定唯讀", " · Requested read-only")
    } else {
        ""
    };
    format!("{name} · {}{access}", format_name(entry.format))
}

impl App {
    pub(super) fn collect_recent(&mut self, ctx: &egui::Context) {
        if let Some((serial, entry)) = self.ws.opened_recent.take()
            && self.preferences.applied.record_recent
            && serial > self.recent_ui.cleared
            && self
                .recent_ui
                .removed
                .get(&entry.path)
                .is_none_or(|cutoff| serial > *cutoff)
        {
            if entry.path.is_absolute() && entry.path.to_str().is_some() {
                let list = &mut self.layout.state.recent;
                list.retain(|e| e.path != entry.path);
                list.insert(0, entry);
                list.truncate(10);
            } else {
                self.ws.success(msg!(
                    "開啟成功，但無法無損記錄此路徑",
                    "Opened, but this path cannot be recorded without loss"
                ));
            }
            ctx.request_repaint();
        }
        // Removal cutoffs are needed only while an earlier open can still be adopted.
        if !self.ws.open_incumbent()
            && self.ws.queued.is_none()
            && self.picker.is_none()
            && self.pending_open.is_none()
        {
            self.recent_ui.removed.clear();
        }
    }
    fn remove_recent(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.recent_ui
            .removed
            .insert(path.clone(), crate::workspace::operation_id());
        self.layout.state.recent.retain(|e| e.path != path);
        ctx.request_repaint();
    }
    fn clear_recent(&mut self, ctx: &egui::Context) {
        self.recent_ui.cleared = crate::workspace::operation_id();
        self.recent_ui.removed.clear();
        self.layout.state.recent.clear();
        ctx.request_repaint();
    }
    pub(super) fn open_path(&mut self, path: PathBuf, entry: Option<Recent>, ctx: &egui::Context) {
        if self.modal() || self.ws.waiting_full() || self.ws.closing() {
            self.ws.success(msg!(
                "請先完成目前操作",
                "Finish the current operation first"
            ));
            return;
        }
        let options = entry
            .as_ref()
            .map_or_else(OpenOptions::default, |e| OpenOptions {
                format: FormatChoice::Explicit(e.format),
                read_only: e.read_only,
            });
        let recent = entry.is_some();
        let serial = crate::workspace::operation_id();
        let repaint = ctx.clone();
        self.cancel_edit();
        match thread::Builder::new()
            .name("open-known-path".into())
            .spawn(move || {
                let result = OpenRequest::selected(path.clone(), options)
                    .map(|mut r| {
                        r.recent = recent;
                        r.serial = serial;
                        r
                    })
                    .map_err(|e| {
                        msg!(
                            lang,
                            "{} · 開啟失敗：{}",
                            "{} · Open failed: {}",
                            source_text(&path),
                            lang.error(&e)
                        )
                    });
                repaint.request_repaint();
                Some(result)
            }) {
            Ok(join) => {
                self.picker = Some(Picker {
                    join,
                    ignored: false,
                })
            }
            Err(e) => self
                .ws
                .record_failure(msg!("無法開始開啟：{e}", "Cannot start open: {e}")),
        }
    }
    pub(super) fn recent_list(&mut self, ui: &mut egui::Ui, menu: bool) {
        let lang = self.ws.lang;
        if !self.preferences.applied.record_recent {
            ui.label(lang.text("已暫停記錄", "Recording paused"));
        }
        let list = self.layout.state.recent.clone();
        if list.is_empty() {
            ui.label(lang.text("尚無最近開啟的檔案", "No recent files"));
        }
        let max_height = if menu {
            (ui.ctx().content_rect().height() - 100.).max(60.)
        } else {
            ui.available_height().max(50.)
        };
        let mut selected = None;
        egui::ScrollArea::vertical()
            .id_salt(if menu { "recent-menu" } else { "recent-empty" })
            .max_height((max_height - 32.).max(20.))
            .auto_shrink([true, true])
            .show(ui, |ui| {
                for entry in &list {
                    let clicked = ui
                        .push_id(
                            (&entry.path, format_name(entry.format), entry.read_only),
                            |ui| {
                                ui.add_enabled(
                                    self.ws.queued.is_none(),
                                    egui::Button::new(label(entry, &list, lang)).truncate(),
                                )
                                .on_hover_text(display_path(&entry.path))
                                .clicked()
                            },
                        )
                        .inner;
                    if clicked {
                        selected = Some(entry.clone());
                    }
                }
            });
        if ui
            .button(lang.text("管理清單…", "Manage recent files…"))
            .clicked()
        {
            self.recent_ui.managing = true;
            self.recent_ui.confirm = None;
            if menu {
                egui::Popup::close_all(ui.ctx());
            }
        }
        if let Some(entry) = selected {
            if menu {
                egui::Popup::close_all(ui.ctx());
            }
            self.open_path(entry.path.clone(), Some(entry), ui.ctx());
        }
    }
    pub(super) fn recent_dialogs(&mut self, ctx: &egui::Context, escape: bool) {
        let lang = self.ws.lang;
        if self.recent_ui.managing {
            let list = self.layout.state.recent.clone();
            let mut remove = None;
            let mut open = true;
            egui::Window::new(lang.text("管理最近清單", "Manage recent files"))
                .id(Id::unique("recent-management"))
                .open(&mut open)
                .default_width(520.)
                .max_width((ctx.content_rect().width() - 40.).max(180.))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 160.).max(80.))
                        .show(ui, |ui| {
                            for entry in &list {
                                ui.push_id(&entry.path, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.button(lang.text("移除", "Remove")).clicked() {
                                            remove = Some(entry.path.clone());
                                        }
                                        ui.add(egui::Label::new(label(entry, &list, lang)).wrap())
                                            .on_hover_text(display_path(&entry.path));
                                    })
                                });
                            }
                        });
                    if ui
                        .add_enabled(
                            !list.is_empty(),
                            egui::Button::new(lang.text("清空全部…", "Clear all…")),
                        )
                        .clicked()
                    {
                        self.recent_ui.confirm = Some(list.clone());
                    }
                    if ui.button(lang.text("返回", "Return")).clicked() {
                        self.recent_ui.managing = false;
                    }
                });
            if let Some(path) = remove {
                self.remove_recent(path, ctx);
            }
            if let Some(shown) = self.recent_ui.confirm.clone() {
                if shown != self.layout.state.recent {
                    self.recent_ui.confirm = None;
                    self.ws.success(msg!(
                        "清單已變更，請重新確認",
                        "List changed. Confirm again."
                    ));
                } else {
                    let mut yes = false;
                    let mut back = escape;
                    egui::Modal::new(Id::unique("recent-clear")).show(ctx, |ui| {
                        ui.label(lang.text(
                            "只清除最近清單，不刪除原檔或書籤。",
                            "Clear recent files only, not original files or bookmarks.",
                        ));
                        back |= ui.button(lang.text("返回", "Return")).clicked();
                        yes = ui.button(lang.text("清空全部", "Clear all")).clicked();
                    });
                    if back || yes {
                        self.recent_ui.confirm = None;
                    }
                    if yes && !back {
                        self.clear_recent(ctx);
                    }
                }
            } else if escape || !open {
                self.recent_ui.managing = false;
            }
            if !self.recent_ui.managing {
                self.recent_ui.confirm = None;
            }
            return;
        }
        if let Some((request, error)) = self.ws.recent_retry.take() {
            let mut reselect = false;
            let mut back = escape;
            egui::Modal::new(Id::unique(("recent-format-retry", request.serial))).show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                ui.label(error.get(lang));
                reselect = ui
                    .button(lang.text("重新選擇格式…", "Choose format again…"))
                    .clicked();
                back |= ui.button(lang.text("返回", "Return")).clicked();
            });
            if reselect && !back {
                self.ws.format_prompt = Some(request);
            } else if !back {
                self.ws.recent_retry = Some((request, error));
            }
        }
    }
    pub(super) fn dropped_files(&mut self, ctx: &egui::Context) {
        let (hovered, dropped) = ctx.input_mut(|i| {
            (
                i.raw.hovered_files.len(),
                std::mem::take(&mut i.raw.dropped_files),
            )
        });
        if hovered > 1 {
            self.recent_ui.hover_many = true;
        }
        if dropped.is_empty() {
            if hovered == 0 {
                self.recent_ui.hover_many = false;
            }
            return;
        }
        let many = std::mem::take(&mut self.recent_ui.hover_many) || dropped.len() > 1;
        if many {
            self.ws
                .success(msg!("請一次拖放一個檔案", "Drop one file at a time"));
        } else if dropped[0].path().is_absolute() {
            self.open_path(dropped[0].path().to_owned(), None, ctx);
        } else {
            self.ws
                .success(msg!("沒有可用檔案路徑", "No usable file path"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::time::Instant;

    fn run(app: &mut App, ctx: &egui::Context, input: egui::RawInput) {
        ctx.run_ui(input, |ui| app.frame(ui)).textures_delta.clear();
    }
    fn settle(app: &mut App, ctx: &egui::Context) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            run(app, ctx, Default::default());
            if app.picker.is_none() && !app.ws.busy() {
                run(app, ctx, Default::default());
                if app.picker.is_none() && !app.ws.busy() {
                    break;
                }
            }
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
    }
    fn fixture() -> (App, egui::Context, Temp) {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let temp = Temp::new();
        let mut app = App::empty(&ctx);
        app.layout = crate::layout::Layout::isolated(temp.0.join("state"));
        (app, ctx, temp)
    }
    #[test]
    fn recent_order_and_restart_reopen_explicit_format() {
        let (mut app, ctx, temp) = fixture();
        for n in 1..=10 {
            let path = temp.0.join(format!("P{n:02}.bin"));
            std::fs::write(&path, [n]).unwrap();
            app.open_path(path, None, &ctx);
            settle(&mut app, &ctx);
        }
        let path = temp.0.join("Test.otp");
        std::fs::write(&path, [0, 10, 13, 128, 255]).unwrap();
        app.open_path(path.clone(), None, &ctx);
        settle(&mut app, &ctx);
        assert!(app.ws.format_prompt.is_some());
        assert_eq!(app.layout.state.recent.len(), 10);
        app.ws.answer_format(Some(Format::Binary), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.layout.state.recent[0].path, path);
        assert!(
            !app.layout
                .state
                .recent
                .iter()
                .any(|e| e.path.ends_with("P01.bin"))
        );
        let p4 = temp.0.join("P04.bin");
        app.open_path(p4.clone(), None, &ctx);
        settle(&mut app, &ctx);
        let expected = [
            "P04.bin", "Test.otp", "P10.bin", "P09.bin", "P08.bin", "P07.bin", "P06.bin",
            "P05.bin", "P03.bin", "P02.bin",
        ];
        assert_eq!(
            app.layout
                .state
                .recent
                .iter()
                .map(|r| r.path.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(app.ws.tabs.len(), 11);
        app.ws.request_close(Close::All);
        let until = Instant::now() + Duration::from_secs(10);
        while !app.ws.tabs.is_empty() {
            run(&mut app, &ctx, Default::default());
            assert!(Instant::now() < until);
        }
        app.layout.finish(&ctx, Lang::En);
        while !app.layout.closing {
            app.layout.finish(&ctx, Lang::En);
            assert!(Instant::now() < until);
        }
        let saved = crate::layout::Layout::isolated(temp.0.join("state"));
        assert_eq!(saved.state.recent, app.layout.state.recent);
        let mut next = App::empty(&ctx);
        next.layout = saved;
        assert!(next.ws.tabs.is_empty());
        let entry = next.layout.state.recent[1].clone();
        next.open_path(entry.path.clone(), Some(entry), &ctx);
        settle(&mut next, &ctx);
        assert!(next.ws.format_prompt.is_none());
        assert_eq!(next.ws.active_tab().unwrap().cell(3), Cell::Data(128));
    }
    #[test]
    fn recent_pause_and_removal_block_earlier_completion() {
        let (mut app, ctx, temp) = fixture();
        let path = temp.0.join("test.bin");
        std::fs::write(&path, [1, 2]).unwrap();
        app.open_path(path.clone(), None, &ctx);
        settle(&mut app, &ctx);
        let entry = app.layout.state.recent[0].clone();
        app.preferences.applied.record_recent = false;
        app.open_path(temp.0.join("missing.bin"), None, &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.layout.state.recent, vec![entry.clone()]);
        app.preferences.applied.record_recent = true;
        app.open_path(path.clone(), Some(entry.clone()), &ctx);
        app.remove_recent(path.clone(), &ctx);
        settle(&mut app, &ctx);
        assert!(app.layout.state.recent.is_empty());
        app.open_path(path.clone(), Some(entry), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.layout.state.recent.len(), 1);
        app.clear_recent(&ctx);
        assert!(app.layout.state.recent.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), [1, 2]);
    }
    #[test]
    fn recent_parse_retry_retains_readonly_and_never_guesses() {
        let (mut app, ctx, temp) = fixture();
        let path = temp.0.join("Test.otp");
        std::fs::write(&path, b":0100000001FE\n:00000001FF\n").unwrap();
        let entry = Recent {
            path: path.clone(),
            format: Format::IntelHex,
            read_only: true,
        };
        app.open_path(path.clone(), Some(entry.clone()), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.ws.active_tab().unwrap().cell(0), Cell::Data(1));
        app.ws.request_close(Close::All);
        let until = Instant::now() + Duration::from_secs(10);
        while !app.ws.tabs.is_empty() {
            run(&mut app, &ctx, Default::default());
            assert!(Instant::now() < until);
        }
        std::fs::write(&path, b":0100000001FF\n:00000001FF\n").unwrap();
        app.open_path(path.clone(), Some(entry.clone()), &ctx);
        settle(&mut app, &ctx);
        assert!(app.ws.tabs.is_empty());
        assert_eq!(app.layout.state.recent, vec![entry]);
        let (request, _) = app
            .ws
            .recent_retry
            .take()
            .expect("explicit retry, no fallback");
        app.ws.format_prompt = Some(request);
        app.ws.answer_format(Some(Format::Binary), &ctx);
        settle(&mut app, &ctx);
        let tab = app.ws.active_tab().unwrap();
        assert!(!tab.editable());
        assert_eq!(tab.cell(0), Cell::Data(0x3a));
        assert_eq!(app.layout.state.recent[0].format, Format::Binary);
        assert!(app.layout.state.recent[0].read_only);
    }
    #[derive(Debug)]
    struct Drop(PathBuf);
    impl egui::DroppedFile for Drop {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("drop should use path only")
        }
    }
    #[test]
    fn drop_unknown_format_reasks_but_recent_uses_last_explicit_format() {
        let (mut app, ctx, temp) = fixture();
        let path = temp.0.join("校正.otp");
        std::fs::write(&path, b":01001000A54A\n:00000001FF\n").unwrap();
        let drop = || egui::RawInput {
            dropped_files: vec![std::sync::Arc::new(Drop(path.clone()))],
            ..Default::default()
        };
        let close = |app: &mut App| {
            app.ws.request_close(Close::All);
            let until = Instant::now() + Duration::from_secs(10);
            while !app.ws.tabs.is_empty() {
                run(app, &ctx, Default::default());
                assert!(Instant::now() < until);
            }
        };
        run(&mut app, &ctx, drop());
        settle(&mut app, &ctx);
        assert!(app.ws.format_prompt.is_some());
        app.ws.answer_format(Some(Format::Binary), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.ws.active_tab().unwrap().cell(0), Cell::Data(0x3a));
        close(&mut app);
        let entry = app.layout.state.recent[0].clone();
        app.open_path(path.clone(), Some(entry), &ctx);
        settle(&mut app, &ctx);
        assert!(app.ws.format_prompt.is_none());
        assert_eq!(app.ws.active_tab().unwrap().cell(0), Cell::Data(0x3a));
        close(&mut app);
        run(&mut app, &ctx, drop());
        settle(&mut app, &ctx);
        assert!(app.ws.format_prompt.is_some());
        app.ws.answer_format(Some(Format::IntelHex), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(app.ws.active_tab().unwrap().cell(0x10), Cell::Data(0xa5));
        assert_eq!(app.layout.state.recent.len(), 1);
        assert_eq!(app.layout.state.recent[0].format, Format::IntelHex);
    }
    #[test]
    fn file_drop_routes_single_path_and_rejects_batch_and_modal() {
        let (mut app, ctx, temp) = fixture();
        let path = temp.0.join("test.BiN");
        std::fs::write(&path, [42]).unwrap();
        let drop = || std::sync::Arc::new(Drop(path.clone())) as egui::DroppedFileHandle;
        run(
            &mut app,
            &ctx,
            egui::RawInput {
                dropped_files: vec![drop(), drop()],
                ..Default::default()
            },
        );
        assert!(app.ws.tabs.is_empty());
        app.recent_ui.managing = true;
        run(
            &mut app,
            &ctx,
            egui::RawInput {
                dropped_files: vec![drop()],
                ..Default::default()
            },
        );
        assert!(app.ws.tabs.is_empty());
        app.recent_ui.managing = false;
        run(
            &mut app,
            &ctx,
            egui::RawInput {
                dropped_files: vec![drop()],
                ..Default::default()
            },
        );
        settle(&mut app, &ctx);
        assert_eq!(app.ws.tabs.len(), 1);
        assert_eq!(app.ws.active_tab().unwrap().cell(0), Cell::Data(42));
        assert_eq!(app.layout.state.recent.len(), 1);
        run(
            &mut app,
            &ctx,
            egui::RawInput {
                dropped_files: vec![drop()],
                ..Default::default()
            },
        );
        settle(&mut app, &ctx);
        assert_eq!(app.ws.tabs.len(), 1);
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::time::Instant;
    #[test]
    #[ignore = "manual: two real sparse capacity-boundary files"]
    fn recent_large_capacity_is_not_remembered_as_explicit_read_only() {
        let t = Temp::new();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        let frame = |app: &mut App| {
            ctx.run_ui(Default::default(), |ui| app.frame(ui))
                .textures_delta
                .clear();
        };
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(15);
            while app.picker.is_some() || app.ws.busy() {
                frame(app);
                assert!(Instant::now() < until);
            }
            frame(app);
        };
        for requested in [false, true] {
            let path = t.0.join(format!("{requested}.bin"));
            let file = std::fs::File::create(&path).unwrap();
            file.set_len(256 * 1024 * 1024 + 1).unwrap();
            drop(file);
            app.open_path(
                path.clone(),
                Some(Recent {
                    path: path.clone(),
                    format: Format::Binary,
                    read_only: requested,
                }),
                &ctx,
            );
            settle(&mut app);
            assert!(!app.ws.active_tab().unwrap().editable());
            let entry = app.layout.state.recent[0].clone();
            assert_eq!(entry.read_only, requested);
            app.ws.request_close(Close::All);
            let until = Instant::now() + Duration::from_secs(10);
            while !app.ws.tabs.is_empty() {
                frame(&mut app);
                assert!(Instant::now() < until);
            }
            std::fs::write(&path, [7]).unwrap();
            app.open_path(path.clone(), Some(entry), &ctx);
            settle(&mut app);
            assert_eq!(app.ws.active_tab().unwrap().editable(), !requested);
            assert_eq!(app.ws.active_tab().unwrap().cell(0), Cell::Data(7));
            app.ws.request_close(Close::All);
            while !app.ws.tabs.is_empty() {
                frame(&mut app);
                assert!(Instant::now() < until);
            }
        }
    }
}

#[cfg(test)]
mod additional_tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::time::Instant;
    #[test]
    fn current_and_alias_files_keep_the_adopted_format_and_access() {
        let temp = Temp::new();
        let path = temp.0.join("original.bin");
        let alias = temp.0.join("alias.otp");
        std::fs::write(&path, [9]).unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(15);
            loop {
                ctx.run_ui(Default::default(), |ui| app.frame(ui))
                    .textures_delta
                    .clear();
                if app.picker.is_none() && !app.ws.busy() {
                    break;
                }
                assert!(Instant::now() < until);
            }
        };
        app.open_path(
            path.clone(),
            Some(Recent {
                path: path.clone(),
                format: Format::Binary,
                read_only: true,
            }),
            &ctx,
        );
        settle(&mut app);
        app.open_path(
            alias.clone(),
            Some(Recent {
                path: alias.clone(),
                format: Format::IntelHex,
                read_only: false,
            }),
            &ctx,
        );
        settle(&mut app);
        assert_eq!(app.ws.tabs.len(), 1);
        assert_eq!(app.layout.state.recent.len(), 2);
        assert_eq!(
            app.layout.state.recent[0],
            Recent {
                path: alias,
                format: Format::Binary,
                read_only: true
            }
        );
        assert!(!app.ws.active_tab().unwrap().editable());
        let count = app.layout.state.recent.len();
        app.open_path(temp.0.join("missing.bin"), None, &ctx);
        settle(&mut app);
        assert_eq!(app.layout.state.recent.len(), count);
    }
    #[test]
    fn recent_labels_retain_distinct_parent_suffix_and_format() {
        let root = Temp::new();
        let a = Recent {
            path: root.0.join("甲 組/shared/校正.otp"),
            format: Format::Binary,
            read_only: false,
        };
        let b = Recent {
            path: root.0.join("乙 組/shared/校正.otp"),
            format: Format::IntelHex,
            read_only: true,
        };
        let list = vec![a.clone(), b.clone()];
        let first = label(&a, &list, Lang::Zh);
        let second = label(&b, &list, Lang::Zh);
        assert!(first.contains("甲 組"));
        assert!(first.contains("BIN"));
        assert!(second.contains("乙 組"));
        assert!(second.contains("Intel HEX"));
        assert!(second.contains("指定唯讀"));
    }
}
