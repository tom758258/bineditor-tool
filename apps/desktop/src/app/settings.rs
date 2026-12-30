use super::*;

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
                let categories = [
                    lang.text("介面外觀", "Appearance"),
                    lang.text("編輯區", "Editor"),
                    lang.text("檔案比較", "Comparison"),
                ];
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
                                        ui.label(lang.text("語言", "Language"));
                                        for (choice, label) in [
                                            (Preference::System, lang.text("跟隨系統", "System")),
                                            (Preference::Fixed(Lang::Zh), "繁體中文"),
                                            (Preference::Fixed(Lang::En), "English"),
                                        ] {
                                            ui.radio_value(&mut draft.language, choice, label);
                                        }
                                        ui.label(lang.text("主題", "Theme"));
                                        for (theme, label) in theme_options(lang) {
                                            ui.radio_value(&mut draft.theme, theme, label);
                                        }
                                        ui.label(lang.text("介面字級", "Interface font size"));
                                        ui.horizontal(|ui| {
                                            for n in [12, 14, 16, 18] {
                                                ui.radio_value(
                                                    &mut draft.interface_size,
                                                    n,
                                                    n.to_string(),
                                                );
                                            }
                                        });
                                    }
                                    1 => {
                                        ui.label(lang.text("資料字級", "Data font size"));
                                        ui.horizontal(|ui| {
                                            for n in [12, 14, 16, 18, 20] {
                                                ui.radio_value(
                                                    &mut draft.data_size,
                                                    n,
                                                    n.to_string(),
                                                );
                                            }
                                        });
                                        ui.label(lang.text("行距", "Line spacing"));
                                        for (n, label) in [
                                            lang.text("緊密", "Compact"),
                                            lang.text("標準", "Standard"),
                                            lang.text("寬鬆", "Loose"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        {
                                            ui.radio_value(&mut draft.spacing, n as u8, label);
                                        }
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
                                            ui.checkbox(value, label);
                                        }
                                        ui.label(lang.text("預設位址單位", "Default address unit"));
                                        for (u, label) in unit_options(lang) {
                                            ui.radio_value(&mut draft.unit, u, label);
                                        }
                                    }
                                    _ => {
                                        ui.radio_value(
                                            &mut draft.stacked,
                                            false,
                                            lang.text("左右各半", "Side by side"),
                                        );
                                        ui.radio_value(
                                            &mut draft.stacked,
                                            true,
                                            lang.text("上下排列", "Stacked"),
                                        );
                                        ui.checkbox(
                                            &mut draft.list,
                                            lang.text("差異清單", "Difference list"),
                                        );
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
                ui.horizontal_wrapped(|ui| {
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
                            }
                            1 => {
                                draft.grid = defaults.grid;
                                draft.unit = defaults.unit;
                                draft.data_size = defaults.data_size;
                                draft.spacing = defaults.spacing;
                            }
                            _ => {
                                draft.stacked = defaults.stacked;
                                draft.list = defaults.list;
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
                        self.preferences.reset_confirm = true;
                    }
                    cancel = ui
                        .add_enabled(!locked, egui::Button::new(lang.text("取消", "Cancel")))
                        .clicked();
                    if ui
                        .add_enabled(
                            !self.preferences.busy()
                                && !self.preferences.uncertain
                                && !self.preferences.reset_confirm
                                && draft.valid(),
                            egui::Button::new(lang.text("套用", "Apply")),
                        )
                        .clicked()
                    {
                        apply = Some(false);
                    }
                    if ui
                        .add_enabled(
                            !self.preferences.busy()
                                && !self.preferences.uncertain
                                && !self.preferences.reset_confirm
                                && draft.valid(),
                            egui::Button::new(lang.text("確定", "OK")),
                        )
                        .clicked()
                    {
                        apply = Some(true);
                    }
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
                ui.label(lang.text("還原所有偏好設定？", "Reset all preferences?"));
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
