//! Desktop-only session layout. No document or egui memory is serialized.
pub(crate) mod bookmarks;
pub(crate) mod preferences;
mod store;
use crate::i18n::{Lang, Message};
use eframe::egui::{self, ViewportCommand as Cmd};
use std::{
    path::PathBuf,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use store::{Problem, Store};

const KEYS: [&str; 4] = ["open_dir", "save_dir", "import_dir", "export_dir"];
#[derive(Debug, PartialEq, Clone, Copy)]
enum Mode {
    Standard,
    LocalSettings,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recent {
    pub path: PathBuf,
    pub format: bineditor_tool_core::Format,
    pub read_only: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub width: f32,
    pub settings_category: u8,
    pub toolbar: bool,
    pub height: f32,
    maximized: bool,
    pos: Option<[i32; 2]>,
    pub inspector: bool,
    pub inspector_width: f32,
    pub list: Option<f32>,
    pub dirs: [Option<PathBuf>; 4],
    pub recent: Vec<Recent>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            width: 1920.,
            settings_category: 0,
            toolbar: true,
            height: 1080.,
            maximized: false,
            pos: None,
            inspector: false,
            inspector_width: 230.,
            list: None,
            dirs: Default::default(),
            recent: Vec::new(),
        }
    }
}
fn reason(e: Problem) -> Message {
    use Problem::*;
    match e {
        Location => msg!("無法判定設定位置", "Cannot locate configuration"),
        Flag => msg!("無法確認獨立設定旗標", "Cannot check local settings flag"),
        Access => msg!(
            "無法安全存取狀態檔或目錄",
            "Cannot safely access state file or directory"
        ),
        Changed | VersionConflict => msg!("狀態檔已被更換或修改", "State file replaced or changed"),
        Newer => msg!("狀態檔或備份版本過新", "Newer state file or backup"),
        Preserve => msg!("無法保留損壞的原件", "Cannot preserve damaged original"),
        Write => msg!(
            "無法建立或寫入暫存檔",
            "Cannot create or write temporary file"
        ),
        Backup => msg!("無法更新備份", "Cannot update backup"),
        Replace => msg!("無法替換狀態檔", "Cannot replace state file"),
        Unknown => msg!("無法確認寫入結果", "Write outcome unknown"),
        Cleanup => msg!(
            "已寫入，但目錄同步失敗",
            "Written, but directory sync failed"
        ),
        Sync => msg!("暫存檔同步失敗", "Temporary file sync failed"),
    }
}

// Resolve only on the picker worker so stale removable drives cannot block startup.
pub fn picker(dirs: impl IntoIterator<Item = Option<PathBuf>>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    if let Some(p) = dirs.into_iter().flatten().find(|p| p.read_dir().is_ok()) {
        let dialog = dialog.set_directory(&p);
        // rfd forwards starting_directory to the portal. Its Zenity fallback
        // uses only --filename, where a trailing slash denotes a folder.
        #[cfg(target_os = "linux")]
        if p.is_absolute()
            && let Some(folder) = p.join("").to_str()
        {
            return dialog.set_file_name(folder);
        }
        dialog
    } else {
        dialog
    }
}

pub(crate) const RESERVED_FILES: [&str; 6] = [
    "state.json",
    "state.json.bak",
    "settings.json",
    "settings.json.bak",
    "bookmarks.json",
    "bookmarks.json.bak",
];

// Called on the existing I/O workers. Account for parent directory aliases too.
pub fn reserved(root: Option<&std::path::Path>, path: &std::path::Path) -> bool {
    let Some(root) = root else { return false };
    let canonical = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let path = path
        .canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(p), Some(n)) => canonical(p).join(n),
            _ => path.to_owned(),
        });
    let root = canonical(root);
    RESERVED_FILES.iter().any(|n| {
        let target = root.join(n);
        path == target || cfg!(windows) && path.as_os_str().eq_ignore_ascii_case(target.as_os_str())
    })
}

#[derive(Default, Debug, PartialEq)]
enum Restore {
    #[default]
    Idle,
    Start,
    Mapped(Instant),
    Normal(Instant),
    Placement(Instant),
    Maximizing(Instant),
}
impl Restore {
    fn advance(&mut self, now: Instant, maximized: bool, want_max: bool) -> Option<RestoreAction> {
        use Restore::*;
        let settle = Duration::from_millis(200);
        match *self {
            Idle => None,
            Start => {
                // Give the compositor a chance to map and place the first frame.
                *self = Mapped(now);
                Some(RestoreAction::Wait)
            }
            Mapped(start) if now.duration_since(start) >= settle => {
                *self = Normal(now);
                Some(RestoreAction::Normalize)
            }
            Normal(start)
                if now.duration_since(start) >= settle
                    && (!maximized || now.duration_since(start) >= Duration::from_secs(1)) =>
            {
                *self = Placement(now);
                Some(RestoreAction::Place)
            }
            Placement(start) if now.duration_since(start) >= settle => {
                if want_max {
                    *self = Maximizing(now);
                    Some(RestoreAction::Maximize)
                } else {
                    *self = Idle;
                    None
                }
            }
            Maximizing(start)
                if maximized || now.duration_since(start) >= Duration::from_secs(1) =>
            {
                *self = Idle;
                None
            }
            _ => Some(RestoreAction::Wait),
        }
    }
}
#[derive(Debug, PartialEq)]
enum RestoreAction {
    Normalize,
    Place,
    Maximize,
    Wait,
}

type Writer = JoinHandle<(Store, Result<(), Problem>, State)>;
#[derive(Default)]
pub struct Layout {
    pub state: State,
    seen: State,
    saved: State,
    mode: Option<Mode>,
    store: Option<Store>,
    writer: Option<Writer>,
    due: Option<Instant>,
    notice: Option<Message>,
    quiet_conflict: bool,
    status_notice: Option<Message>,
    removal_pending: bool,
    writer_covers_removal: bool,
    removal_warning: bool,
    removal_alert: bool,
    failed: bool,
    sync_pending: bool,
    visible: bool,
    pub epoch: u64,
    restore: Restore,
    pub closing: bool,
    initial: bool,
    pub root: Option<PathBuf>,
}

type Screen = ([i32; 2], [u32; 2], f32);
fn on_screen(p: [i32; 2], o: [i32; 2], b: [u32; 2]) -> bool {
    (0..2).all(|i| (0..i64::from(b[i])).contains(&(i64::from(p[i]) - i64::from(o[i]))))
}
fn fit(s: &mut State, screens: &[Screen]) {
    let Some(&(origin, size, scale)) = screens
        .iter()
        .find(|(o, b, _)| s.pos.is_some_and(|p| on_screen(p, *o, *b)))
        .or(screens.first())
    else {
        return;
    };
    let bounds = [size[0] as f32 / scale, size[1] as f32 / scale];
    s.width = s.width.min((bounds[0] - 32.).max(320.));
    s.height = s.height.min((bounds[1] - 96.).max(240.));
    if let Some(p) = &mut s.pos {
        for i in 0..2 {
            let extra = (bounds[i] - [s.width + 16., s.height + 64.][i]).max(0.);
            p[i] = p[i].clamp(origin[i], origin[i].saturating_add((extra * scale) as i32));
        }
    }
}

impl Layout {
    #[cfg(test)]
    pub fn isolated(root: PathBuf) -> Self {
        let (store, state, notice) = Store::<State>::load(root.clone());
        Self {
            store,
            saved: state.clone(),
            seen: state.clone(),
            state,
            notice,
            root: Some(root),
            mode: Some(Mode::Standard),
            ..Default::default()
        }
    }
    #[cfg(test)]
    pub(crate) fn state_saved_for_test(&self) -> bool {
        self.writer.is_none() && self.state == self.saved && !self.sync_pending && !self.failed
    }
    #[cfg(test)]
    pub(crate) fn hold_state_writer_for_test(&mut self) -> std::sync::mpsc::Sender<()> {
        assert!(self.writer.is_none());
        self.seen = self.state.clone();
        self.writer_covers_removal = self.removal_pending;
        let snapshot = self.state.clone();
        let mut store = self.store.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        self.writer = Some(std::thread::spawn(move || {
            receive.recv().unwrap();
            let result = store.save(&snapshot);
            (store, result, snapshot)
        }));
        send
    }
    #[cfg(test)]
    pub(crate) fn assert_test_save_ok(&self) {
        assert!(
            !(self.failed || self.locked() && self.notice.is_some()),
            "window state save failed: {:?}",
            self.notice.as_ref().map(|m| m.get(Lang::En))
        );
        if self.closing {
            assert!(self.writer.is_none(), "window-state writer still running");
            assert_eq!(self.state, self.saved, "latest window state not saved");
            assert!(!self.sync_pending, "window-state directory sync pending");
        }
    }
    pub fn load() -> Self {
        Self::load_from(std::env::current_exe().ok(), |k| {
            std::env::var_os(k).map(PathBuf::from)
        })
    }
    pub(crate) fn load_from(exe: Option<PathBuf>, get: impl Fn(&str) -> Option<PathBuf>) -> Self {
        let mut l = Self::default();
        match store::location(exe, get) {
            Ok((mode, root)) => {
                l.mode = Some(mode);
                l.root = Some(root.clone());
                (l.store, l.state, l.notice) = Store::<State>::load(root);
            }
            Err(e) => l.notice = Some(reason(e)),
        }
        l.visible = l.notice.is_some();
        l.saved = l.state.clone();
        l.seen = l.state.clone();
        l.restore = Restore::Start;
        l.initial = true;
        l
    }
    pub fn reset(&mut self, ctx: &egui::Context) {
        self.state = State {
            dirs: self.state.dirs.clone(),
            recent: self.state.recent.clone(),
            settings_category: self.state.settings_category,
            ..Default::default()
        };
        self.epoch += 1;
        self.initial = false;

        self.restore = Restore::Start;
        ctx.request_repaint();
    }
    pub fn window(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        let Some(w) = frame.winit_window() else {
            return;
        };
        let scale = w.scale_factor() as f32;
        if let Some(action) =
            self.restore
                .advance(Instant::now(), w.is_maximized(), self.state.maximized)
        {
            match action {
                RestoreAction::Normalize => w.set_maximized(false),
                RestoreAction::Place => {
                    let mut s = self.state.clone();
                    let screens: Vec<Screen> = w
                        .current_monitor()
                        .into_iter()
                        .chain(w.primary_monitor())
                        .chain(w.available_monitors())
                        .map(|m| {
                            (
                                m.position().into(),
                                m.size().into(),
                                m.scale_factor() as f32,
                            )
                        })
                        .collect();
                    let positioned = w.outer_position().is_ok();
                    if !positioned {
                        s.pos = None;
                    }
                    if self.epoch > 0 && positioned {
                        s.pos = screens
                            .first()
                            .map(|(o, _, _)| [o[0].saturating_add(24), o[1].saturating_add(24)]);
                    }
                    fit(&mut s, &screens);
                    let scale = s
                        .pos
                        .and_then(|p| screens.iter().find(|(o, b, _)| on_screen(p, *o, *b)))
                        .map_or(scale, |m| m.2);
                    let mut size = w.inner_size();
                    size.width = (s.width * scale).round() as u32;
                    size.height = (s.height * scale).round() as u32;
                    let _ = w.request_inner_size(size);
                    if let Some([x, y]) = s.pos {
                        let mut p = w.outer_position().unwrap_or_default();
                        p.x = x;
                        p.y = y;
                        w.set_outer_position(p);
                    }
                }
                RestoreAction::Maximize => ctx.send_viewport_cmd(Cmd::Maximized(true)),
                RestoreAction::Wait => {}
            }
            ctx.request_repaint_after(Duration::from_millis(32));
            return;
        }
        let size = w.inner_size();
        if w.is_minimized() == Some(true)
            || w.fullscreen().is_some()
            || size.width == 0
            || size.height == 0
        {
            return;
        }
        self.state.maximized = w.is_maximized();
        if !self.state.maximized {
            let (x, y) = (size.width as f32 / scale, size.height as f32 / scale);
            if x >= 320. && y >= 240. {
                self.state.width = x;
                self.state.height = y;
                if let Ok(p) = w.outer_position() {
                    self.state.pos = Some([p.x, p.y]);
                }
            }
        }
        // The initial placement (including the WM-selected origin) is not a user edit.
        if self.initial {
            self.initial = false;
            self.saved.width = self.state.width;
            self.saved.height = self.state.height;
            self.saved.pos = self.state.pos;
        }
    }
    fn locked(&self) -> bool {
        self.store.is_none() && self.writer.is_none()
    }
    pub fn status_notice(&self, lang: Lang) -> Option<&str> {
        self.status_notice.as_ref().map(|m| m.get(lang))
    }
    pub fn recent_removed(&mut self, ctx: &egui::Context) {
        self.removal_pending = true;
        // Any existing writer owns an older snapshot, not this removal.
        self.writer_covers_removal = false;
        if self.failed || self.locked() && self.notice.is_some() {
            self.warn_removal();
        }
        ctx.request_repaint();
    }
    fn warn_removal(&mut self) {
        // The explicit warning also presents the original reason and
        // available retry action; do not open a redundant generic warning.
        self.visible = false;
        self.removal_warning = true;
        self.removal_alert = true;
    }
    fn clear_removal(&mut self) {
        self.removal_pending = false;
        self.removal_warning = false;
        self.removal_alert = false;
    }
    fn recent_unsaved(&self) -> bool {
        self.removal_pending || self.state.recent != self.saved.recent
    }
    fn other_unsaved(&self) -> bool {
        let mut baseline = self.saved.clone();
        baseline.recent.clone_from(&self.state.recent);
        self.state != baseline
    }
    fn failed_write(&mut self, e: Problem, exit: bool) {
        self.failed = true;
        self.notice = Some(reason(e));
        if e == Problem::VersionConflict {
            self.quiet_conflict = true;
            self.visible = false;
            if self.removal_pending {
                self.warn_removal();
            } else if !exit {
                self.status_notice = Some(if self.recent_unsaved() {
                    msg!(
                        "最近開啟紀錄未能保存，本次仍可正常使用。",
                        "Recent files could not be saved. You can continue using this session."
                    )
                } else {
                    msg!(
                        "視窗配置與使用紀錄的變更僅本次有效。",
                        "Window layout and usage changes apply to this session only."
                    )
                });
            }
        } else if self.removal_pending {
            self.visible = false;
            self.warn_removal();
        } else {
            self.visible = true;
        }
    }
    fn tick(&mut self, ctx: &egui::Context, exit: bool) {
        let now = Instant::now();
        // Compare snapshots, including a return to the prior saved value while a write is in flight.
        if self.state != self.seen {
            let recent_changed = self.state.recent != self.seen.recent;
            if recent_changed
                && (self.locked() && self.notice.is_some() || self.failed)
                && !self.quiet_conflict
                && !self.removal_pending
            {
                self.visible = true;
            }
            self.seen = self.state.clone();
            self.due = Some(if recent_changed {
                now
            } else {
                now + Duration::from_secs(1)
            });
        }
        if let Some(job) = self.writer.take() {
            if !job.is_finished() {
                self.writer = Some(job);
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
            let covered_removal = std::mem::take(&mut self.writer_covers_removal);
            let result = match job.join() {
                Ok((store, status, snapshot)) => {
                    if !matches!(
                        status,
                        Err(Problem::Changed
                            | Problem::VersionConflict
                            | Problem::Newer
                            | Problem::Unknown)
                    ) {
                        self.store = Some(store);
                    }
                    self.sync_pending = status == Err(Problem::Cleanup);
                    if status.is_ok() || self.sync_pending {
                        self.saved = snapshot;
                    }
                    status
                }
                Err(_) => Err(Problem::Unknown),
            };
            if let Err(e) = result {
                self.failed_write(e, exit);
            } else if covered_removal {
                self.clear_removal();
            }
        }
        if self.failed {
            return;
        }
        if self.state == self.saved && !self.sync_pending {
            // A removal that restored the saved baseline, with no write
            // outstanding, needs no additional persistence.
            if !self.locked() {
                self.clear_removal();
            }
            return;
        }
        if !exit
            && self.state.recent == self.saved.recent
            && let Some(due) = self.due
            && due > now
        {
            ctx.request_repaint_after(due - now);
            return;
        }
        if let Some(mut store) = self.store.take() {
            let snapshot = self.state.clone();
            match std::thread::Builder::new()
                .name("window-state".into())
                .spawn(move || {
                    let result = store.save(&snapshot);
                    (store, result, snapshot)
                }) {
                Ok(job) => {
                    self.writer = Some(job);
                    self.writer_covers_removal = self.removal_pending;
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Err(_) => self.failed_write(Problem::Write, exit),
            }
        }
    }
    pub fn is_local_settings(&self) -> bool {
        self.mode == Some(Mode::LocalSettings)
    }
    pub fn mode(&self, l: Lang) -> &'static str {
        match self.mode {
            Some(Mode::Standard) => l.text("一般模式", "Standard mode"),
            Some(Mode::LocalSettings) => l.text("獨立設定模式", "Local settings mode"),
            None => l.text("僅本次有效", "Session only"),
        }
    }
    fn failure_actions(&mut self, ui: &mut egui::Ui, l: Lang) {
        if self.locked() {
            ui.label(l.text(
                "無法保存，變更僅本次有效",
                "Cannot save. Changes apply to this session only.",
            ));
        } else if self.failed && ui.button(l.text("重試", "Retry")).clicked() {
            self.failed = false;
            self.visible = false;
            self.notice = None;
            self.removal_warning = false;
            self.removal_alert = false;
            ui.ctx().request_repaint();
        }
    }
    fn warning(&mut self, ui: &mut egui::Ui, l: Lang) {
        if let Some(m) = &self.notice {
            ui.label(m.get(l));
        }
        if self.recent_unsaved() {
            ui.label(l.text(
                "最近清單尚未保存，重新啟動可能顯示舊紀錄。",
                "Recent files not saved. Restarting may show the previous list.",
            ));
        }
        if self.other_unsaved() {
            ui.label(l.text(
                "視窗配置與使用紀錄的變更僅本次有效。",
                "Window layout and usage changes apply to this session only.",
            ));
        }
        self.failure_actions(ui, l);
    }
    pub fn has_recent_warning(&self) -> bool {
        self.removal_warning || self.quiet_conflict && self.recent_unsaved()
    }
    pub fn recent_warning_presented(&mut self) {
        self.removal_alert = false;
    }
    pub fn recent_warning(&mut self, ui: &mut egui::Ui, l: Lang) {
        if !self.removal_warning {
            if self.quiet_conflict && self.recent_unsaved() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    l.text(
                        "最近清單尚未保存，重新啟動可能顯示舊紀錄。",
                        "Recent files not saved. Restarting may show the previous list.",
                    ),
                );
            }
            return;
        }
        ui.colored_label(
            ui.visuals().warn_fg_color,
            l.text(
                "只更新本次清單，重新啟動後可能再次顯示舊紀錄。",
                "Only this session's list was updated. Restarting may show the previous list.",
            ),
        );
        if let Some(m) = &self.notice {
            ui.label(m.get(l));
        }
        self.failure_actions(ui, l);
    }
    pub fn update(&mut self, ctx: &egui::Context, l: Lang, bad_dir: bool, managing_recent: bool) {
        if bad_dir && !self.failed && !self.locked() {
            self.notice = Some(msg!("無法記錄此目錄", "Cannot record this directory"));
            self.visible = true;
        }
        self.tick(ctx, false);
        let outside_removal = self.removal_alert && !managing_recent;
        if self.visible || outside_removal {
            egui::Window::new(l.text("視窗狀態", "Window state"))
                .id(egui::Id::unique("layout-warning"))
                .show(ctx, |ui| {
                    if outside_removal {
                        self.recent_warning(ui, l);
                    } else {
                        self.warning(ui, l);
                    }
                    if ui.button(l.text("確定", "OK")).clicked() {
                        self.visible = false;
                        self.removal_alert = false;
                    }
                });
        }
    }
    pub(crate) fn flush_before_exit(&mut self, ctx: &egui::Context) {
        self.tick(ctx, true);
    }
    pub fn finish(&mut self, ctx: &egui::Context, l: Lang) {
        if self.closing {
            return;
        }
        self.tick(ctx, true);
        if self.writer.is_some() {
            return;
        }
        if (self.failed || self.locked() && self.notice.is_some())
            && (!self.quiet_conflict
                || self.state != self.saved
                || self.sync_pending
                || self.removal_pending)
        {
            egui::Modal::new(egui::Id::unique("layout-exit")).show(ctx, |ui| {
                crate::app::title_band(ui, l.text("視窗狀態", "Window state"), false);
                self.warning(ui, l);
                if ui
                    .button(l.text(
                        "不保存視窗狀態及最近清單並結束",
                        "Exit without saving window state and recent files",
                    ))
                    .clicked()
                {
                    self.closing = true;
                }
            });
        } else {
            self.closing = true;
        }
        if self.closing {
            ctx.send_viewport_cmd(Cmd::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::fs;
    #[test]
    fn independent_roots_and_flag_errors() {
        let t = Temp::new();
        let exe = t.0.join("editor");
        let flag = t.0.join("local-config.flag");
        let old = t.0.join("portable.flag");
        let locate = || {
            store::location(Some(exe.clone()), |k| {
                matches!(k, "APPDATA" | "XDG_CONFIG_HOME").then(|| t.0.join("user"))
            })
        };
        let standard = locate().unwrap();
        assert_eq!(standard, (Mode::Standard, t.0.join("user/bineditor-tool")));
        fs::create_dir(t.0.join("config")).unwrap();
        fs::write(&old, b"old flag must remain").unwrap();
        assert_eq!(locate().unwrap(), standard);
        fs::write(&flag, []).unwrap();
        let local = locate().unwrap();
        assert_eq!(local, (Mode::LocalSettings, t.0.join("config")));
        fs::remove_file(&old).unwrap();
        assert_eq!(locate().unwrap(), local);
        fs::write(&old, b"old flag must remain").unwrap();
        for (path, width) in [(&standard.1, 960.), (&local.1, 1120.)] {
            Store::<State>::load(path.clone())
                .0
                .unwrap()
                .save(&State {
                    width,
                    ..Default::default()
                })
                .unwrap();
        }
        let local_bytes = fs::read(local.1.join("state.json")).unwrap();
        for on in [true, false, true] {
            if on {
                fs::write(&flag, []).unwrap();
            } else {
                fs::remove_file(&flag).unwrap();
            }
            let selected = locate().unwrap();
            assert_eq!(
                selected.0,
                if on {
                    Mode::LocalSettings
                } else {
                    Mode::Standard
                }
            );
            assert_eq!(
                Store::<State>::load(selected.1).1.width,
                if on { 1120. } else { 960. }
            );
            assert_eq!(fs::read(&old).unwrap(), b"old flag must remain");
        }
        fs::remove_file(&flag).unwrap();
        fs::create_dir(&flag).unwrap();
        assert_eq!(locate(), Err(Problem::Flag));
        let unavailable = Layout::load_from(Some(exe), |k| {
            matches!(k, "APPDATA" | "XDG_CONFIG_HOME").then(|| t.0.join("unused"))
        });
        assert!(unavailable.root.is_none());
        assert!(!unavailable.is_local_settings());
        assert_eq!(unavailable.mode(Lang::En), "Session only");
        assert!(!t.0.join("unused").exists());
        assert_eq!(fs::read(local.1.join("state.json")).unwrap(), local_bytes);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn external_image_and_home_fallback() {
        let t = Temp::new();
        let image = t.0.join("outer/editor.AppImage");
        fs::create_dir(t.0.join("outer")).unwrap();
        fs::write(&image, []).unwrap();
        fs::write(t.0.join("local-config.flag"), []).unwrap();
        let find = |xdg: Option<PathBuf>| {
            store::location(Some(t.0.join("editor")), |k| match k {
                "APPIMAGE" => Some(image.clone()),
                "HOME" | "APPDIR" => Some(t.0.clone()),
                "XDG_CONFIG_HOME" => xdg.clone(),
                _ => None,
            })
        };
        for x in [None, Some("".into()), Some("relative".into())] {
            assert_eq!(find(x).unwrap().1, t.0.join(".config/bineditor-tool"));
        }
        fs::write(t.0.join("outer/local-config.flag"), []).unwrap();
        assert_eq!(find(None).unwrap().1, t.0.join("outer/config"));
        fs::remove_file(&image).unwrap();
        assert_eq!(find(None), Err(Problem::Location));
    }
    #[test]
    fn backup_recovery_and_field_validation() {
        let t = Temp::new();
        let main = t.0.join("state.json");
        let bak = t.0.join("state.json.bak");
        let load = || Store::<State>::load(t.0.clone());
        let mut a = State {
            width: 960.,
            height: 580.,
            pos: Some([-1100, 32]),
            ..Default::default()
        };
        let mut store = load().0.unwrap();
        store.save(&a).unwrap();
        let bytes = fs::read(&main).unwrap();
        a.width = 1120.;
        store.save(&a).unwrap();
        assert_eq!(load().1, a);
        assert_eq!(fs::read(&bak).unwrap(), bytes);
        for key in ["width", "inspector_width", "open_dir", "maximized"] {
            let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            v[key] = serde_json::json!([]);
            fs::write(&main, v.to_string()).unwrap();
            let (s, state, msg) = load();
            assert!(msg.is_some());
            assert_eq!(state.width, if key == "width" { 1920. } else { 960. });
            assert_eq!(
                (state.height, state.pos, state.maximized),
                (580., a.pos, false)
            );
            s.unwrap().save(&a).unwrap();
            assert_eq!(fs::read(&bak).unwrap(), bytes);
        }
        fs::remove_file(&main).unwrap();
        assert_eq!(load().1.width, 960.);
        for expected in [960., 1920., 1920.] {
            fs::write(&main, b"broken").unwrap();
            let (s, state, msg) = load();
            assert_eq!(state.width, expected);
            assert!(msg.is_some());
            let mut s = s.unwrap();
            s.fault = Some(Problem::Preserve);
            assert_eq!(s.save(&a), Err(Problem::Preserve));
            assert_eq!(fs::read(&main).unwrap(), b"broken");
            s.fault = None;
            s.save(&a).unwrap();
            assert!(t.0.read_dir().unwrap().flatten().any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("state.json.damaged-")
                    && fs::read(e.path()).unwrap() == b"broken"
            }));
            if bak.exists() {
                fs::remove_file(&bak).unwrap();
            } else {
                fs::write(&bak, b"bad").unwrap();
            }
        }
    }
    #[test]
    fn preserve_newer_external_and_linked_files() {
        let t = Temp::new();
        let main = t.0.join("state.json");
        let bak = t.0.join("state.json.bak");
        let load = || Store::<State>::load(t.0.clone()).0;
        let a = State::default();
        let mut s = load().unwrap();
        fs::write(&main, b"external").unwrap();
        assert_eq!(s.save(&a), Err(Problem::Changed));
        assert_eq!(fs::read(&main).unwrap(), b"external");
        let newer = br#"{"schema_version":2,"unknown":true}"#;
        for p in [&main, &bak] {
            fs::write(p, newer).unwrap();
            assert_eq!(s.save(&a), Err(Problem::Newer));
            assert!(load().is_none());
            assert_eq!(fs::read(p).unwrap(), newer);
            fs::remove_file(p).unwrap();
        }
        fs::create_dir(&main).unwrap();
        assert!(load().is_none());
        #[cfg(unix)]
        {
            fs::remove_dir(&main).unwrap();
            fs::write(&bak, b"KEEP").unwrap();
            std::os::unix::fs::symlink(&bak, &main).unwrap();
            assert!(load().is_none());
            assert_eq!(fs::read(&bak).unwrap(), b"KEEP");
        }
    }
    #[test]
    fn state_conflict_requires_compatible_main_and_backup() {
        use Problem::*;
        enum Change {
            Keep,
            OtherVersion,
            Broken,
            InvalidField,
            Newer,
            Directory,
            Missing,
        }
        use Change::{Broken, Directory, InvalidField, Keep, Missing, OtherVersion};
        // Two valid persisted versions are reused as actual filesystem
        // observations. Mixed pairs prove the first valid mismatch cannot
        // hide an existing error in the other image.
        for (main_change, backup_change, expected) in [
            (OtherVersion, Keep, VersionConflict),
            (Keep, OtherVersion, VersionConflict),
            (OtherVersion, OtherVersion, VersionConflict),
            (Broken, OtherVersion, Changed),
            (OtherVersion, Broken, Changed),
            (InvalidField, OtherVersion, Changed),
            (OtherVersion, InvalidField, Changed),
            (OtherVersion, Change::Newer, Newer),
            (Change::Newer, OtherVersion, Newer),
            (OtherVersion, Directory, Access),
            (Missing, Keep, Changed),
        ] {
            let t = Temp::new();
            let main = t.0.join("state.json");
            let backup = t.0.join("state.json.bak");
            let mut competing = Store::<State>::load(t.0.clone()).0.unwrap();
            competing.save(&State::default()).unwrap();
            competing
                .save(&State {
                    width: 940.,
                    ..Default::default()
                })
                .unwrap();
            let mut stale = Store::<State>::load(t.0.clone()).0.unwrap();
            let valid_main = fs::read(&main).unwrap();
            let valid_backup = fs::read(&backup).unwrap();
            let install = |path: &std::path::Path, change, other: &[u8]| match change {
                Keep => {}
                OtherVersion => fs::write(path, other).unwrap(),
                Broken => fs::write(path, b"external").unwrap(),
                InvalidField => fs::write(path, br#"{"schema_version":1,"width":[]}"#).unwrap(),
                Change::Newer => fs::write(path, br#"{"schema_version":2,"width":1100}"#).unwrap(),
                Directory => {
                    fs::remove_file(path).unwrap();
                    fs::create_dir(path).unwrap();
                }
                Missing => fs::remove_file(path).unwrap(),
            };
            install(&main, main_change, &valid_backup);
            install(&backup, backup_change, &valid_main);
            let observe =
                |path: &std::path::Path| (path.exists(), path.is_dir(), fs::read(path).ok());
            let before = [&main, &backup].map(|p| observe(p));
            let count = fs::read_dir(&t.0).unwrap().count();
            let proposed = State {
                width: 1100.,
                ..Default::default()
            };
            assert_eq!(stale.save(&proposed), Err(expected));
            assert_eq!([&main, &backup].map(|p| observe(p)), before);
            assert_eq!(
                fs::read_dir(&t.0).unwrap().count(),
                count,
                "no temporary or backup mutation"
            );
        }
    }

    #[test]
    fn damaged_external_state_warns_and_remains_unsaved_on_clear_and_exit() {
        let t = Temp::new();
        let root = t.0.clone();
        let main = root.join("state.json");
        let backup = root.join("state.json.bak");
        let recent = Recent {
            path: root.join("sample.bin"),
            format: bineditor_tool_core::Format::Binary,
            read_only: false,
        };
        fs::write(&recent.path, [1, 2]).unwrap();
        let mut seed = Store::<State>::load(root.clone()).0.unwrap();
        let mut state = State {
            recent: vec![recent.clone()],
            ..Default::default()
        };
        seed.save(&state).unwrap();
        state.width = 940.;
        seed.save(&state).unwrap();
        let mut layout = Layout::isolated(root.clone());
        let mut newer = seed;
        newer
            .save(&State {
                width: 980.,
                ..state
            })
            .unwrap();
        // Valid main version plus genuinely invalid backup, including a
        // direct early mismatch that previously hid the later bad item.
        fs::write(&backup, br#"{"schema_version":1,"width":[]}"#).unwrap();
        let before = [&main, &backup].map(|p| fs::read(p).unwrap());

        layout.state.recent.push(Recent {
            path: root.join("another.bin"),
            ..recent.clone()
        });
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !layout.failed {
            layout.tick(&ctx, false);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(layout.visible && layout.locked() && !layout.quiet_conflict);
        assert!(layout.status_notice(Lang::En).is_none());
        assert_eq!(
            layout.notice.as_ref().unwrap().get(Lang::En),
            "State file replaced or changed"
        );
        let daily_frame = |layout: &mut Layout, managing, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1060., 640.),
                    )),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    layout.update(ui.ctx(), Lang::En, false, managing);
                    if managing {
                        layout.recent_warning(ui, Lang::En);
                    }
                },
            );
            out.textures_delta.clear();
            out
        };
        for _ in 0..4 {
            daily_frame(&mut layout, false, vec![]);
        }
        let out = daily_frame(&mut layout, false, vec![]);
        assert!(exit_text(&out, "State file replaced or changed").is_some());
        assert!(exit_text(&out, "Retry").is_none());

        // A user explicitly clears the session list; the existing error
        // remains visible along with the precise unsaved-removal warning.
        layout.state.recent.clear();
        layout.recent_removed(&ctx);
        let out = daily_frame(&mut layout, true, vec![]);
        assert!(
            exit_text(
                &out,
                "Only this session's list was updated. Restarting may show the previous list."
            )
            .is_some()
        );
        assert!(exit_text(&out, "State file replaced or changed").is_some());
        assert!(!layout.closing);
        for _ in 0..4 {
            exit_frame(&mut layout, &ctx, vec![]);
        }
        let out = exit_frame(&mut layout, &ctx, vec![]);
        assert!(
            exit_text(
                &out,
                "Recent files not saved. Restarting may show the previous list."
            )
            .is_some()
        );
        assert!(exit_text(&out, "State file replaced or changed").is_some());
        assert!(exit_text(&out, "Retry").is_none());
        exit_click(
            &mut layout,
            &ctx,
            "Exit without saving window state and recent files",
        );
        assert!(layout.closing);
        assert_eq!([&main, &backup].map(|p| fs::read(p).unwrap()), before);
        assert_eq!(fs::read(&recent.path).unwrap(), [1, 2]);
    }

    #[test]
    fn failed_publication_keeps_valid_files_and_retries() {
        use Problem::*;
        for fault in [Write, Access, Sync, Backup, Replace] {
            let t = Temp::new();
            let mut s = Store::<State>::load(t.0.clone()).0.unwrap();
            let mut a = State::default();
            s.save(&a).unwrap();
            a.width = 940.;
            s.save(&a).unwrap();
            let path = t.0.join("state.json");
            let old = fs::read(&path).unwrap();
            s.fault = Some(fault);
            a.width = 1120.;
            assert_eq!(s.save(&a), Err(fault));
            assert_eq!(fs::read(&path).unwrap(), old);
            assert_eq!(t.0.read_dir().unwrap().count(), 2);
            assert!(Store::<State>::load(t.0.clone()).0.is_some());
            s.fault = None;
            s.save(&a).unwrap();
            assert_eq!(fs::read(t.0.join("state.json.bak")).unwrap(), old);
            assert_eq!(Store::<State>::load(t.0.clone()).1, a);
        }
    }
    #[test]
    fn state_late_conflict_after_backup_publication_is_not_quiet() {
        let t = Temp::new();
        let mut store = Store::<State>::load(t.0.clone()).0.unwrap();
        let mut state = State::default();
        store.save(&state).unwrap();
        state.width = 940.;
        store.save(&state).unwrap();
        let main = t.0.join("state.json");
        let backup = t.0.join("state.json.bak");
        let before = fs::read(&main).unwrap();
        assert_ne!(fs::read(&backup).unwrap(), before);
        store.fault = Some(Problem::VersionConflict);
        state.width = 1120.;
        assert_eq!(store.save(&state), Err(Problem::Changed));
        assert_eq!(fs::read(&main).unwrap(), before);
        assert_eq!(fs::read(&backup).unwrap(), before);
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 2);
    }
    #[test]
    fn latest_layout_survives_older_reply_and_exit() {
        let t = Temp::new();
        let mut l = Layout {
            store: Store::<State>::load(t.0.clone()).0,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        for x in [920., 940., 960.] {
            l.state.width = x;
            l.tick(&ctx, false);
            assert!(l.writer.is_none());
        }
        l.due = Some(Instant::now());
        l.tick(&ctx, false);
        assert!(l.writer.is_some());
        l.state.width = 1120.;
        let until = Instant::now() + Duration::from_secs(10);
        while !l.closing {
            l.finish(&ctx, Lang::En);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert_eq!(Store::<State>::load(t.0.clone()).1.width, 1120.);
        let b: serde_json::Value =
            serde_json::from_slice(&fs::read(t.0.join("state.json.bak")).unwrap()).unwrap();
        assert_eq!(b["width"], 960.);
    }
    #[test]
    fn recent_clear_to_initial_empty_wins_over_older_inflight_write() {
        let t = Temp::new();
        let ctx = egui::Context::default();
        let mut layout = Layout::isolated(t.0.clone());
        let initial = layout.state.clone();
        layout.state.recent.push(Recent {
            path: t.0.join("fixture.bin"),
            format: bineditor_tool_core::Format::Binary,
            read_only: false,
        });
        let snapshot = layout.state.clone();
        let mut stored = layout.store.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        layout.writer = Some(std::thread::spawn(move || {
            receive.recv().unwrap();
            let result = stored.save(&snapshot);
            (stored, result, snapshot)
        }));
        layout.seen = layout.state.clone();
        layout.state.recent.clear();
        layout.recent_removed(&ctx);
        layout.finish(&ctx, Lang::En);
        assert!(!layout.closing);
        assert!(layout.writer.is_some());
        layout.assert_test_save_ok();
        send.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !layout.closing {
            layout.finish(&ctx, Lang::En);
            layout.assert_test_save_ok();
            assert!(
                Instant::now() < until,
                "timed out saving latest recent list"
            );
            std::thread::yield_now();
        }
        layout.assert_test_save_ok();
        let main: serde_json::Value =
            serde_json::from_slice(&fs::read(t.0.join("state.json")).unwrap()).unwrap();
        let backup: serde_json::Value =
            serde_json::from_slice(&fs::read(t.0.join("state.json.bak")).unwrap()).unwrap();
        assert_eq!(main["schema_version"], 1);
        assert_eq!(main["recent"], serde_json::json!([]));
        assert_eq!(backup["schema_version"], 1);
        assert_eq!(backup["recent"].as_array().unwrap().len(), 1);
        let (_, restored, _) = Store::<State>::load(t.0.clone());
        assert_eq!(restored.recent, initial.recent);
        assert!(!layout.removal_pending);
        assert!(!layout.removal_warning);
        assert!(!layout.removal_alert);
    }
    fn exit_frame(
        layout: &mut Layout,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1060., 640.),
                )),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| layout.finish(ui.ctx(), Lang::En),
        );
        out.textures_delta.clear();
        out
    }
    fn exit_text(out: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        fn visit(s: &egui::Shape, clip: egui::Rect, label: &str) -> Option<egui::Pos2> {
            match s {
                egui::Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    (t.galley.text() == label && clip.expand(0.5).contains_rect(rect))
                        .then_some(rect.center())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| visit(s, clip, label)),
                _ => None,
            }
        }
        out.shapes
            .iter()
            .find_map(|s| visit(&s.shape, s.clip_rect, label))
    }
    fn exit_click(layout: &mut Layout, ctx: &egui::Context, label: &str) {
        let p = exit_text(&exit_frame(layout, ctx, vec![]), label).expect(label);
        let button = |pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        exit_frame(
            layout,
            ctx,
            vec![egui::Event::PointerMoved(p), button(true)],
        );
        exit_frame(layout, ctx, vec![button(false)]);
    }
    #[test]
    fn state_conflict_geometry_only_and_exit_decision() {
        use std::fs;
        for discovered_on_exit in [false, true] {
            let ctx = egui::Context::default();
            let t = Temp::new();
            let root = t.0.clone();
            let mut seed = Store::<State>::load(root.clone()).0.unwrap();
            seed.save(&State::default()).unwrap();
            let mut a = Layout::isolated(root.clone());
            let mut b = Layout::isolated(root.clone());
            b.state.width = 940.;
            b.store.as_mut().unwrap().save(&b.state).unwrap();
            let before =
                ["state.json", "state.json.bak"].map(|name| fs::read(root.join(name)).unwrap());
            a.state.width = 1100.;
            let deadline = Instant::now() + Duration::from_secs(10);
            if discovered_on_exit {
                while !a.failed {
                    exit_frame(&mut a, &ctx, vec![]);
                    assert!(Instant::now() < deadline);
                }
                assert!(
                    a.status_notice(Lang::En).is_none(),
                    "no separate daily warning on exit"
                );
            } else {
                a.tick(&ctx, false);
                a.due = Some(Instant::now());
                while !a.failed {
                    a.tick(&ctx, false);
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                let message = "Window layout and usage changes apply to this session only.";
                assert_eq!(a.status_notice(Lang::En), Some(message));
                assert!(!a.visible);
                // No generic recent warning until an actual later mutation.
                a.state.recent.push(Recent {
                    path: root.join("later.bin"),
                    format: bineditor_tool_core::Format::Binary,
                    read_only: false,
                });
                a.tick(&ctx, false);
                assert_eq!(a.status_notice(Lang::En), Some(message));
                assert!(!a.visible);
                assert!(a.recent_unsaved());
                assert!(a.has_recent_warning());
                let mut shown = ctx.run_ui(Default::default(), |ui| a.recent_warning(ui, Lang::En));
                assert!(
                    exit_text(
                        &shown,
                        "Recent files not saved. Restarting may show the previous list."
                    )
                    .is_some()
                );
                assert!(exit_text(&shown, "Only this session's list was updated. Restarting may show the previous list.").is_none());
                shown.textures_delta.clear();
                assert!(!a.removal_alert);
            }
            assert!(a.quiet_conflict && a.locked());
            // The first modal frame may be only an area sizing pass.
            // Verify the fully painted dialog at the controlled screen size.
            for _ in 0..4 {
                exit_frame(&mut a, &ctx, vec![]);
            }
            let out = exit_frame(&mut a, &ctx, vec![]);
            assert!(!a.closing);
            assert!(exit_text(&out, "Retry").is_none());
            assert!(exit_text(&out, "State file replaced or changed").is_some());
            assert_eq!(
                exit_text(
                    &out,
                    "Recent files not saved. Restarting may show the previous list."
                )
                .is_some(),
                !discovered_on_exit
            );
            exit_click(
                &mut a,
                &ctx,
                "Exit without saving window state and recent files",
            );
            assert!(a.closing);
            assert_eq!(
                ["state.json", "state.json.bak"].map(|name| fs::read(root.join(name)).unwrap()),
                before
            );
        }
    }
    #[test]
    fn state_write_fault_retry_on_exit_and_changed_remains_visible() {
        let ctx = egui::Context::default();
        let t = Temp::new();
        let mut l = Layout::isolated(t.0.clone());
        l.state.width = 1100.;
        l.store.as_mut().unwrap().fault = Some(Problem::Write);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !l.failed {
            exit_frame(&mut l, &ctx, vec![]);
            assert!(Instant::now() < deadline);
        }
        assert!(!l.closing && !l.quiet_conflict && l.status_notice(Lang::En).is_none());
        assert!(l.store.is_some());
        l.store.as_mut().unwrap().fault = None;
        exit_click(&mut l, &ctx, "Retry");
        while !l.closing {
            exit_frame(&mut l, &ctx, vec![]);
            assert!(Instant::now() < deadline);
        }
        assert!(l.state_saved_for_test());
        assert_eq!(Layout::isolated(t.0.clone()).state.width, 1100.);
        assert!(
            !t.0.join("state.json.bak").exists(),
            "retry must not duplicate publication"
        );

        // A Changed response from unstable reading or staging is deliberately
        // NOT the confirmed version mismatch, and keeps its original warning.
        let mut l = Layout::isolated(t.0.clone());
        let store = l.store.take().unwrap();
        let snapshot = l.state.clone();
        l.writer = Some(std::thread::spawn(move || {
            (store, Err(Problem::Changed), snapshot)
        }));
        while !l.failed {
            l.tick(&ctx, false);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(l.visible && l.locked() && !l.quiet_conflict);
        assert!(l.status_notice(Lang::En).is_none());
    }
    #[test]
    fn state_targets_are_reserved_only_in_the_selected_root() {
        let t = Temp::new();
        for name in [
            "state.json",
            "state.json.bak",
            "settings.json",
            "settings.json.bak",
            "bookmarks.json",
            "bookmarks.json.bak",
        ] {
            assert!(reserved(Some(&t.0), &t.0.join(name)));
            assert!(!reserved(Some(&t.0), &t.0.join("other").join(name)));
        }
    }
    #[test]
    fn removed_monitor_and_scaled_screen() {
        let mut s = State {
            pos: Some([-1200, 80]),
            width: 920.,
            height: 580.,
            ..Default::default()
        };
        fit(
            &mut s,
            &[([0, 0], [1920, 1080], 1.), ([-1600, 0], [1600, 900], 1.)],
        );
        assert_eq!(s.pos, Some([-1200, 80]));
        for scale in [1.25, 1.5, 2.] {
            fit(&mut s, &[([0, 0], [1280, 900], scale)]);
            assert_eq!(s.pos.unwrap()[0], 0);
            assert!(s.width * scale <= 1280. && s.height * scale <= 900.);
        }
    }
}

#[cfg(test)]
mod restoration_tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::fs;

    #[test]
    fn first_launch_and_reset_use_large_default_but_fit_smaller_monitors() {
        let mut first = State::default();
        assert_eq!((first.width, first.height), (1920., 1080.));
        fit(&mut first, &[([0, 0], [2560, 1440], 1.)]);
        assert_eq!((first.width, first.height), (1920., 1080.));
        fit(&mut first, &[([0, 0], [1280, 720], 1.)]);
        assert_eq!((first.width, first.height), (1248., 624.));
        let mut old = State {
            width: 1060.,
            height: 640.,
            pos: Some([40, 50]),
            maximized: true,
            ..Default::default()
        };
        fit(&mut old, &[([0, 0], [2560, 1440], 1.)]);
        assert_eq!(
            (old.width, old.height, old.pos, old.maximized),
            (1060., 640., Some([40, 50]), true)
        );
        let mut layout = Layout {
            state: old,
            ..Default::default()
        };
        layout.reset(&egui::Context::default());
        assert_eq!(
            (
                layout.state.width,
                layout.state.height,
                layout.state.maximized
            ),
            (1920., 1080., false)
        );
    }

    #[test]
    fn restore_normal_geometry_before_requested_maximization() {
        use RestoreAction::*;
        for want in [false, true] {
            let mut r = Restore::Start;
            let start = Instant::now();
            let mut step = |ms, max| r.advance(start + Duration::from_millis(ms), max, want);
            assert_eq!(step(0, false), Some(Wait));
            assert_eq!(step(200, true), Some(Normalize));
            assert_eq!(step(401, true), Some(Wait));
            assert_eq!(step(450, false), Some(Place));
            assert_eq!(step(500, false), Some(Wait));
            assert_eq!(step(660, false), want.then_some(Maximize));
            assert_eq!(step(680, want), None);
            assert_eq!(step(1800, false), None);
        }
    }

    #[test]
    fn version_precedes_payload_and_bad_fields_stay_local() {
        let deep = format!("{}0{}", "[".repeat(130), "]".repeat(130));
        for value in ["1e400", &deep] {
            let future = format!(r#"{{"next":{value},"schema_version":2}}"#);
            for name in ["state.json", "state.json.bak"] {
                let t = Temp::new();
                let target = t.0.join(name);
                let mut waiting = Layout::isolated(t.0.clone());
                let ctx = egui::Context::default();
                waiting.state.width = 920.;
                waiting.tick(&ctx, false);
                fs::write(&target, &future).unwrap();
                let mut loaded = Layout::isolated(t.0.clone());
                assert!(loaded.locked());
                for l in [&mut loaded, &mut waiting] {
                    l.reset(&ctx);
                    l.state.inspector = true;
                    l.tick(&ctx, true);
                    let limit = Instant::now() + Duration::from_secs(5);
                    while l.writer.is_some() {
                        assert!(Instant::now() < limit);
                        l.tick(&ctx, true);
                        std::thread::yield_now();
                    }
                    assert!(l.locked());
                    assert_eq!(fs::read_to_string(&target).unwrap(), future);
                    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1);
                }
            }
            let t = Temp::new();
            let backup = t.0.join("state.json.bak");
            let good = br#"{"schema_version":1,"width":920,"height":580,"inspector":false}"#;
            fs::write(&backup, good).unwrap();
            fs::write(
                t.0.join("state.json"),
                format!(r#"{{"schema_version":1,"width":{value},"height":680,"inspector":true}}"#),
            )
            .unwrap();
            let (store, mut state, warning) = Store::<State>::load(t.0.clone());
            assert!(warning.is_some());
            assert_eq!(
                (state.width, state.height, state.inspector),
                (1920., 680., true)
            );
            state.width = 930.;
            store.unwrap().save(&state).unwrap();
            assert_eq!(fs::read(backup).unwrap(), good);
        }
    }
}
