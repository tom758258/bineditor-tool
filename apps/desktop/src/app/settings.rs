use super::*;

pub(super) fn categories(lang: Lang) -> [&'static str; 4] {
    [
        lang.text("介面外觀", "Appearance"),
        lang.text("編輯區", "Editor"),
        lang.text("檔案比較", "Comparison"),
        lang.text("檔案預設", "File defaults"),
    ]
}
fn setting_label(ui: &mut egui::Ui, label: &str) {
    let width = if ui.available_width() >= 390. {
        174.
    } else {
        0.
    };
    if width > 0. {
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(width);
                ui.add(egui::Label::new(label).wrap());
            },
        );
    } else {
        ui.label(label);
    }
}

impl App {
    pub(super) fn open_preferences(
        &mut self,
        ctx: &egui::Context,
    ) -> &mut crate::layout::preferences::Preferences {
        if self.preferences.draft.is_none() {
            let focused = self
                .search
                .menu_owner
                .or_else(|| {
                    self.menu_grid_owner
                        .filter(|id| Some(*id) == self.ws.active)
                        .map(|_| grid::grid_id())
                })
                .or_else(|| {
                    ctx.memory(|m| m.focused()).filter(|id| {
                        *id == grid::grid_id()
                            || *id == self.search_id()
                            || *id == self.replacement_id()
                            || *id == crate::compare_grid::grid_id(0)
                            || *id == crate::compare_grid::grid_id(1)
                    })
                });
            self.settings_focus = focused.map(|id| (self.ws.active, id));
            self.cancel_edit();
        }
        self.preferences.open()
    }
    pub(super) fn restore_settings_focus(&mut self, ctx: &egui::Context) {
        if self.preferences.draft.is_none()
            && let Some((owner, id)) = self.settings_focus.take()
            && self.ws.active == owner
            && !self.modal()
        {
            if id == self.search_id() && self.search.open {
                self.search.focus = true;
            } else if id == self.replacement_id() && self.search.open {
                self.search.replace_focus = true;
            } else if id == grid::grid_id() {
                self.focus_grid = true;
            }
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.preferences.draft.clone() else {
            return;
        };
        let lang = self.ws.lang;
        let screen = ctx.content_rect();
        let mut open = true;
        let mut apply = None;
        let mut cancel = false;
        let mut once = false;
        let mut warning_close = false;
        let locked = self.preferences.busy()
            || self.preferences.sync_pending
            || self.preferences.uncertain
            || self.preferences.reset_confirm;
        let category = &mut self.layout.state.settings_category;
        egui::Window::new(lang.text("設定", "Settings"))
            .id(Id::unique("editor-preferences"))
            .open(&mut open)
            .default_size([760., 540.])
            .default_pos(egui::pos2(20., 35.))
            .max_size(screen.size() - egui::vec2(24., 24.))
            .show(ctx, |ui| {
                let categories = categories(lang);
                let wide = screen.width() >= 780. && ui.available_width() >= 570.;
                let show_categories = |ui: &mut egui::Ui, category: &mut u8| {
                    for (index, label) in categories.into_iter().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.selectable_value(category, index as u8, label)
                        });
                    }
                };
                if !wide {
                    ui.horizontal_wrapped(|ui| show_categories(ui, category));
                }
                let contents =
                    |ui: &mut egui::Ui,
                     selected: u8,
                     draft: &mut crate::layout::preferences::Preferences| {
                        egui::ScrollArea::vertical()
                            .max_height((screen.height() - 260.).clamp(80., 380.))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add_enabled_ui(!locked, |ui| match selected {
                                    0 => {
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("語言", "Language"));
                                            details::hint(ui, lang.text(
                                                "系統語言為中文時使用繁體中文，其他使用英文。",
                                                "System uses Traditional Chinese for Chinese locales and English otherwise.",
                                            ));
                                            for (choice, label) in [
                                                (
                                                    Preference::System,
                                                    lang.text("跟隨系統", "System"),
                                                ),
                                                (Preference::Fixed(Lang::Zh), "繁體中文"),
                                                (Preference::Fixed(Lang::En), "English"),
                                            ] {
                                                radio_value(ui, &mut draft.language, choice, label);
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("主題", "Theme"));
                                            for (theme, label) in theme_options(lang) {
                                                radio_value(ui, &mut draft.theme, theme, label);
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("介面字級", "Interface font size"));
                                            details::hint(ui, lang.text(
                                                "調整選單和對話框，資料和手冊另設。",
                                                "Changes menus and dialogs. Data and manual sizes are separate.",
                                            ));
                                            for n in [12, 14, 16, 18] {
                                                radio_value(ui,
                                                    &mut draft.interface_size,
                                                    n,
                                                    n.to_string(),
                                                );
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("手冊字級", "Manual font size"));
                                            details::hint(ui, lang.text(
                                                "只調整手冊與情境說明。",
                                                "Applies only to the manual and contextual help.",
                                            ));
                                            for n in [14, 16, 18, 20] {
                                                radio_value(ui, &mut draft.manual_size, n, n.to_string());
                                            }
                                        });
                                    }
                                    1 => {
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("資料字級", "Data font size"));
                                            details::hint(ui, lang.text(
                                                "只調整資料格的文字。",
                                                "Changes grid text independently of the interface.",
                                            ));
                                            for n in [12, 14, 16, 18, 20] {
                                                radio_value(ui,
                                                    &mut draft.data_size,
                                                    n,
                                                    n.to_string(),
                                                );
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("行距", "Line spacing"));
                                            for (n, label) in [
                                                lang.text("緊密", "Compact"),
                                                lang.text("標準", "Standard"),
                                                lang.text("寬鬆", "Loose"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            {
                                                radio_value(ui, &mut draft.spacing, n as u8, label);
                                            }
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("格線間隔", "Grid interval"));
                                            details::hint(ui, lang.text(
                                                "每位址 4 Bytes 時可每 4 Bytes 或每 Byte 分隔。",
                                                "With 4 bytes per address, separate every 4 bytes or each byte.",
                                            ));
                                            radio_value(ui,
                                                &mut draft.grid.grid_per_byte,
                                                false,
                                                lang.text(
                                                    "跟隨目前位址單位",
                                                    "Follow address unit",
                                                ),
                                            );
                                            radio_value(ui,
                                                &mut draft.grid.grid_per_byte,
                                                true,
                                                lang.text("每 1 Byte", "Every 1 Byte"),
                                            );
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("每列位元組數", "Bytes per row"));
                                            details::hint(ui, lang.text(
                                                "只改變顯示排列，不修改資料。",
                                                "Changes the layout without editing bytes.",
                                            ));
                                            radio_value(ui,
                                                &mut draft.grid.row_bytes,
                                                16,
                                                "16 Bytes",
                                            );
                                            radio_value(ui,
                                                &mut draft.grid.row_bytes,
                                                32,
                                                "32 Bytes",
                                            );
                                        });
                                        for (value, label) in [
                                            &mut draft.grid.lines,
                                            &mut draft.grid.ascii,
                                            &mut draft.grid.hover,
                                            &mut draft.grid.current_row,
                                            &mut draft.grid.columns,
                                            &mut draft.grid.sub_columns,
                                        ]
                                        .into_iter()
                                        .zip(grid_labels(lang))
                                        {
                                            if label==grid_labels(lang)[5] {
                                                details::option(ui,value,label,lang.text("欄標顯示位址欄，位元組欄號標示組內的每個 Byte。","Headers show address columns. Byte numbers identify individual bytes within a group."));
                                            }else{ui.add(check_box(value, label));}
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("預設位址單位", "Default address unit"));
                                            details::hint(ui, lang.text(
                                                "用於新開文件，不改變已開文件的位址單位。",
                                                "Applies to newly opened documents. Open tabs keep their units.",
                                            ));
                                            for (u, label) in unit_options(lang) {
                                                radio_value(ui, &mut draft.unit, u, label);
                                            }
                                        });
                                    }
                                    2 => {
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("排列", "Arrangement"));
                                            radio_value(ui,
                                                &mut draft.stacked,
                                                false,
                                                lang.text("左右各半", "Side by side"),
                                            );
                                            radio_value(ui,
                                                &mut draft.stacked,
                                                true,
                                                lang.text("上下排列", "Stacked"),
                                            );
                                        });
                                        details::option(ui,&mut draft.list,lang.text("差異清單", "Difference list"),lang.text("比較時預設顯示清單，小視窗會依可用空間調整位置。","Show the list when comparing. Its placement adapts to available space."));
                                    }
                                    _ => {
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("新檔初始填值", "Initial fill for new files"));
                                            details::hint(ui, lang.text(
                                                "20 是 ASCII 空白字元。",
                                                "20 is the ASCII space character.",
                                            ));
                                            ui.add(egui::TextEdit::singleline(&mut draft.new_fill).desired_width(60.));
                                            ui.label("00–FF");
                                        });
                                        ui.label(lang.text("新增 BIN 的起始值（20 為空白字元）", "Initial value for new BIN files (20 is a space)."));
                                        ui.horizontal_wrapped(|ui| {
                                            setting_label(ui, lang.text("空缺填值", "Gap fill"));
                                            details::hint(ui, lang.text(
                                                "空缺沒有資料。填入 FF 會產生實際位元組。",
                                                "Gaps have no data. Filling with FF creates real bytes.",
                                            ));
                                            ui.add(egui::TextEdit::singleline(&mut draft.gap_fill).desired_width(60.));
                                            ui.label("00–FF");
                                        });
                                        ui.label(lang.text("匯入或輸出 BIN 需要補洞時使用", "Used when import or BIN output fills gaps."));
                                        details::option(ui,&mut draft.backup,lang.text("覆寫原檔時保留一代 .bak","Keep one .bak when replacing the original"),lang.text("備份放在原檔旁。備份失敗時會停止覆寫。","Backup is beside the original. Failure stops replacement."));
details::option(ui,&mut draft.verify,lang.text("寫入後驗證","Verify after writing"),lang.text("替換原檔前會再讀取並核對輸出內容，需多一點時間。","Rereading the output before replacement takes extra time."));
details::option(ui,&mut draft.record_recent,lang.text("記錄最近開啟的檔案","Record recent files"),lang.text("最多保留 10 筆完整路徑。停用後保留原清單，可另行清空。","Keep up to 10 full paths. Disabling retains the list. Clear it separately."));
                                    }
                                });
                            });
                    };
                if wide {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_min_width(166.);
                            show_categories(ui, category);
                        });
                        ui.vertical(|ui| contents(ui, *category, &mut draft));
                    });
                } else {
                    contents(ui, *category, &mut draft);
                }
                if !draft.valid() {
                    let (target, label) = if !matches!(draft.interface_size, 12 | 14 | 16 | 18) {
                        (0, lang.text("介面字級無效", "Invalid interface font size"))
                    } else if !matches!(draft.manual_size, 14 | 16 | 18 | 20) {
                        (0, lang.text("手冊字級無效", "Invalid manual font size"))
                    } else if crate::layout::preferences::fill_byte(&draft.new_fill).is_none() {
                        (3, lang.text("檔案預設：新檔初始填值必須為兩位十六進位數", "File defaults: Initial fill for new files requires two hex digits"))
                    } else if crate::layout::preferences::fill_byte(&draft.gap_fill).is_none() {
                        (3, lang.text("檔案預設：空缺填值必須為兩位十六進位數", "File defaults: Gap fill requires two hex digits"))
                    } else {
                        (
                            1,
                            lang.text(
                                "資料字級或行距無效",
                                "Invalid data font size or line spacing",
                            ),
                        )
                    };
                    if ui
                        .colored_label(ui.visuals().error_fg_color, label)
                        .interact(egui::Sense::click())
                        .clicked()
                    {
                        *category = target;
                    }
                }
                if let Some(err) = &self.preferences.error {
                    ui.colored_label(ui.visuals().error_fg_color, err.get(lang));
                }
                if self.preferences.once {
                    ui.label(lang.text(
                        "僅本次套用，尚未保存",
                        "Applied for this session only, not saved",
                    ));
                }
                ui.label(lang.text("還原只變更草稿，按套用或確定後才保存。","Reset changes the draft. Use Apply or OK to save."));
                let valid_draft = draft.valid();
                let mut reset_all = false;
                let mut reset_buttons = |ui: &mut egui::Ui| {
                    if ui
                        .add_enabled(
                            !locked,
                            egui::Button::new(lang.text("還原本頁", "Reset page")),
                        )
                        .clicked()
                    {
                        let defaults = crate::layout::preferences::Preferences::default();
                        match *category {
                            0 => {
                                draft.language = defaults.language;
                                draft.theme = defaults.theme;
                                draft.interface_size = defaults.interface_size;
                                draft.manual_size = defaults.manual_size;
                            }
                            1 => {
                                draft.grid = defaults.grid;
                                draft.unit = defaults.unit;
                                draft.data_size = defaults.data_size;
                                draft.spacing = defaults.spacing;
                            }
                            2 => {
                                draft.stacked = defaults.stacked;
                                draft.list = defaults.list;
                            }
                            _ => {
                                draft.new_fill = defaults.new_fill;
                                draft.gap_fill = defaults.gap_fill;
                                draft.backup = defaults.backup;
                                draft.verify = defaults.verify;
                                draft.record_recent = defaults.record_recent;
                            }
                        }
                    }
                    if ui
                        .add_enabled(
                            !locked,
                            egui::Button::new(lang.text("全部還原", "Reset all")),
                        )
                        .clicked()
                    {
                        reset_all = true;
                    }
                };
                let mut accept_buttons = |ui: &mut egui::Ui| {
                    if ui
                        .add_enabled(
                            !self.preferences.busy()
                                && !self.preferences.uncertain
                                && !self.preferences.reset_confirm
                                && valid_draft,
                            egui::Button::new(lang.text("確定", "OK")),
                        )
                        .clicked()
                    {
                        apply = Some(true);
                    }
                    if ui
                        .add_enabled(
                            !self.preferences.busy()
                                && !self.preferences.uncertain
                                && !self.preferences.reset_confirm
                                && valid_draft,
                            egui::Button::new(lang.text("套用", "Apply")),
                        )
                        .clicked()
                    {
                        apply = Some(false);
                    }
                    cancel = ui
                        .add_enabled(!locked, egui::Button::new(lang.text("取消", "Cancel")))
                        .clicked();
                };
                if ui.available_width() >= 450. {
                    ui.horizontal(|ui| {
                        reset_buttons(ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| accept_buttons(ui));
                    });
                } else {
                    ui.horizontal_wrapped(|ui| reset_buttons(ui));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| accept_buttons(ui));
                }
                if reset_all { self.preferences.reset_confirm = true; apply = None; cancel = false; }
                ui.horizontal_wrapped(|ui| {
                    if self.preferences.write_failed && !locked && draft.valid() {
                        once = ui
                            .button(lang.text("僅本次套用", "Use for this session"))
                            .clicked();
                    }
                    if (self.preferences.sync_pending || self.preferences.uncertain)
                        && !self.preferences.busy()
                    {
                        warning_close = ui
                            .button(lang.text("保留警告並關閉", "Close with warning"))
                            .clicked();
                    }
                });
            });
        if self.preferences.reset_confirm {
            egui::Modal::new(Id::unique("reset-settings-confirm")).show(ctx, |ui| {
                title_band(
                    ui,
                    lang.text("還原所有偏好設定？", "Reset all preferences?"),
                    false,
                );
                if ui.button(lang.text("是", "Yes")).clicked() {
                    draft = Default::default();
                    self.preferences.reset_confirm = false;
                }
                if ui.button(lang.text("否", "No")).clicked() {
                    self.preferences.reset_confirm = false;
                }
            });
        }
        let changed = self.preferences.draft.as_ref() != Some(&draft);
        self.preferences.draft = Some(draft);
        if let Some(close) = apply {
            self.preferences.apply(close, ctx);
        }
        if once {
            self.preferences.use_once();
        }
        if warning_close {
            if let Some(error) = self.preferences.error.clone() {
                self.ws.record_failure(error);
            }
            self.preferences.close_with_warning();
        } else if cancel || !open {
            self.preferences.cancel();
        }
        if changed || apply.is_some() || once || cancel || !open {
            ctx.request_repaint();
        }
    }
}
