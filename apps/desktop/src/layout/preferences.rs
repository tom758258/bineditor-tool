use super::{
    reason,
    store::{Problem, Store, Stored},
};
use crate::{
    grid::GridOptions,
    i18n::{Lang, Message, Preference},
};
use bineditor_tool_core::AddressUnit;
use eframe::egui::{self, ThemePreference};
use std::{
    path::PathBuf,
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    pub language: Preference,
    pub theme: ThemePreference,
    pub interface_size: u8,
    pub manual_size: u8,
    pub data_size: u8,
    pub spacing: u8,
    pub grid: GridOptions,
    pub unit: AddressUnit,
    pub stacked: bool,
    pub list: bool,
    pub new_fill: String,
    pub gap_fill: String,
    pub backup: bool,
    pub verify: bool,
    pub record_recent: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Preference::System,
            theme: ThemePreference::System,
            interface_size: 14,
            manual_size: 16,
            data_size: 14,
            spacing: 1,
            grid: GridOptions::default(),
            unit: AddressUnit::Byte,
            stacked: false,
            list: true,
            new_fill: "20".into(),
            gap_fill: "FF".into(),
            backup: false,
            verify: false,
            record_recent: true,
        }
    }
}
pub(crate) fn fill_byte(s: &str) -> Option<u8> {
    let s = s.trim();
    (s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u8::from_str_radix(s, 16).ok())
        .flatten()
}
impl Preferences {
    fn normalize(&mut self) {
        if let Some(b) = fill_byte(&self.new_fill) {
            self.new_fill = format!("{b:02X}");
        }
        if let Some(b) = fill_byte(&self.gap_fill) {
            self.gap_fill = format!("{b:02X}");
        }
    }

    pub fn valid(&self) -> bool {
        matches!(self.interface_size, 12 | 14 | 16 | 18)
            && matches!(self.manual_size, 14 | 16 | 18 | 20)
            && matches!(self.data_size, 12 | 14 | 16 | 18 | 20)
            && self.spacing <= 2
            && matches!(self.grid.row_bytes, 16 | 32)
            && fill_byte(&self.new_fill).is_some()
            && fill_byte(&self.gap_fill).is_some()
    }
}
const FIELDS: [&str; 22] = [
    "language",
    "theme",
    "interface_size",
    "manual_size",
    "data_size",
    "spacing",
    "lines",
    "grid_per_byte",
    "bytes_per_row",
    "ascii",
    "hover",
    "current_row",
    "columns",
    "sub_columns",
    "unit",
    "stacked",
    "difference_list",
    "new_fill",
    "gap_fill",
    "backup",
    "verify",
    "record_recent",
];
impl Stored for Preferences {
    const MAIN: &'static str = "settings.json";
    const BACKUP: &'static str = "settings.json.bak";
    fn allowed(k: &str) -> bool {
        FIELDS.contains(&k)
    }
    fn decode(v: serde_json::Map<String, serde_json::Value>) -> (Self, bool) {
        let mut p = Self::default();
        let mut bad = false;
        macro_rules! field {
            ($name:literal, $field:expr, $parse:expr) => {
                if let Some(value) = v.get($name) {
                    if let Some(x) = $parse(value) {
                        $field = x;
                    } else {
                        bad = true;
                    }
                }
            };
        }
        field!(
            "language",
            p.language,
            |v: &serde_json::Value| match v.as_str()? {
                "system" => Some(Preference::System),
                "zh-TW" => Some(Preference::Fixed(Lang::Zh)),
                "en" => Some(Preference::Fixed(Lang::En)),
                _ => None,
            }
        );
        field!(
            "theme",
            p.theme,
            |v: &serde_json::Value| match v.as_str()? {
                "system" => Some(ThemePreference::System),
                "light" => Some(ThemePreference::Light),
                "dark" => Some(ThemePreference::Dark),
                _ => None,
            }
        );
        field!(
            "interface_size",
            p.interface_size,
            |v: &serde_json::Value| v
                .as_u64()
                .filter(|n| matches!(n, 12 | 14 | 16 | 18))
                .map(|n| n as u8)
        );
        field!("manual_size", p.manual_size, |v: &serde_json::Value| v
            .as_u64()
            .filter(|n| matches!(n, 14 | 16 | 18 | 20))
            .map(|n| n as u8));
        field!("data_size", p.data_size, |v: &serde_json::Value| v
            .as_u64()
            .filter(|n| matches!(n, 12 | 14 | 16 | 18 | 20))
            .map(|n| n as u8));
        field!(
            "spacing",
            p.spacing,
            |v: &serde_json::Value| match v.as_str()? {
                "compact" => Some(0),
                "standard" => Some(1),
                "loose" => Some(2),
                _ => None,
            }
        );
        field!("lines", p.grid.lines, serde_json::Value::as_bool);
        field!(
            "grid_per_byte",
            p.grid.grid_per_byte,
            serde_json::Value::as_bool
        );
        field!(
            "bytes_per_row",
            p.grid.row_bytes,
            |v: &serde_json::Value| v.as_u64().filter(|n| matches!(n, 16 | 32))
        );
        field!("ascii", p.grid.ascii, serde_json::Value::as_bool);
        field!("hover", p.grid.hover, serde_json::Value::as_bool);
        field!(
            "current_row",
            p.grid.current_row,
            serde_json::Value::as_bool
        );
        field!("columns", p.grid.columns, serde_json::Value::as_bool);
        field!(
            "sub_columns",
            p.grid.sub_columns,
            serde_json::Value::as_bool
        );
        field!("unit", p.unit, |v: &serde_json::Value| {
            AddressUnit::try_from(v.as_u64()?).ok()
        });
        field!("stacked", p.stacked, serde_json::Value::as_bool);
        field!("difference_list", p.list, serde_json::Value::as_bool);
        field!("new_fill", p.new_fill, |v: &serde_json::Value| {
            u8::try_from(v.as_u64()?).ok().map(|b| format!("{b:02X}"))
        });
        field!("gap_fill", p.gap_fill, |v: &serde_json::Value| {
            u8::try_from(v.as_u64()?).ok().map(|b| format!("{b:02X}"))
        });
        field!("backup", p.backup, serde_json::Value::as_bool);
        field!("verify", p.verify, serde_json::Value::as_bool);
        field!("record_recent", p.record_recent, serde_json::Value::as_bool);
        (p, bad)
    }
    fn encode(&self) -> Result<Vec<u8>, Problem> {
        if !self.valid() {
            return Err(Problem::Write);
        }
        let language = match self.language {
            Preference::System => "system",
            Preference::Fixed(Lang::Zh) => "zh-TW",
            Preference::Fixed(Lang::En) => "en",
        };
        let theme = match self.theme {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1, "language": language, "theme":theme,
            "interface_size":self.interface_size,"manual_size":self.manual_size,"data_size":self.data_size,
            "spacing":(["compact","standard","loose"][usize::from(self.spacing)]),
            "lines":self.grid.lines,"grid_per_byte":self.grid.grid_per_byte,"bytes_per_row":self.grid.row_bytes,"ascii":self.grid.ascii,"hover":self.grid.hover,
            "current_row":self.grid.current_row,"columns":self.grid.columns,"sub_columns":self.grid.sub_columns,
            "unit":self.unit.bytes(),"stacked":self.stacked,"difference_list":self.list,"new_fill":fill_byte(&self.new_fill),"gap_fill":fill_byte(&self.gap_fill),"backup":self.backup,"verify":self.verify,"record_recent":self.record_recent
        })).map_err(|_| Problem::Write)
    }
}

type Writer = JoinHandle<(Store<Preferences>, Preferences, Result<(), Problem>)>;
#[derive(Default)]
pub(crate) struct Settings {
    pub applied: Preferences,
    persisted: Preferences,
    store: Option<Store<Preferences>>,
    worker: Option<Writer>,
    pub draft: Option<Preferences>,
    pub error: Option<Message>,
    pub once: bool,
    pub uncertain: bool,
    pub sync_pending: bool,
    pub close_on_success: bool,
    pub reset_confirm: bool,
    pub write_failed: bool,
    // Unlike a startup warning, a rejected submission must be resolved
    // explicitly before a main-window close can discard its draft.
    pub apply_failed: bool,
}
impl Settings {
    pub fn load(root: Option<PathBuf>) -> Self {
        let Some(root) = root else {
            return Self::default();
        };
        let (store, applied, error) = Store::<Preferences>::load(root);
        let write_failed = store.is_none();
        Self {
            write_failed,
            store,
            persisted: applied.clone(),
            applied,
            error: error.map(|e| msg!(lang, "設定：{}", "Settings: {}", e.get(lang))),
            ..Default::default()
        }
    }
    pub fn open(&mut self) -> &mut Preferences {
        if self.draft.is_none() {
            self.apply_failed = false;
        }
        self.draft.get_or_insert_with(|| self.applied.clone())
    }
    pub fn preview(&self) -> &Preferences {
        self.draft.as_ref().unwrap_or(&self.applied)
    }
    pub fn busy(&self) -> bool {
        self.worker.is_some()
    }
    #[cfg(test)]
    pub fn result_ready(&self) -> bool {
        self.worker.as_ref().is_some_and(JoinHandle::is_finished)
    }
    #[cfg(test)]
    pub fn hold_result(&mut self, unknown: bool) -> std::sync::mpsc::Sender<()> {
        let worker = self.worker.take().expect("settings worker");
        let (release, received) = std::sync::mpsc::channel();
        self.worker = Some(thread::spawn(move || {
            let (store, snapshot, result) = worker.join().unwrap();
            // Preserve the real filesystem operation; hold its result until
            // after an independently supplied viewport-close frame.
            let _ = received.recv();
            (
                store,
                snapshot,
                if unknown {
                    Err(Problem::Unknown)
                } else {
                    result
                },
            )
        }));
        release
    }
    #[cfg(test)]
    pub fn fail_directory_sync(&mut self, fail: bool) {
        self.store.as_mut().unwrap().fault = fail.then_some(Problem::Cleanup);
    }
    pub fn cancel(&mut self) {
        if !self.busy() && !self.sync_pending && !self.uncertain {
            self.draft = None;
            self.reset_confirm = false;
        }
    }
    pub fn apply(&mut self, close: bool, ctx: &egui::Context) {
        let Some(mut draft) = self.draft.clone() else {
            return;
        };
        if self.busy() || self.uncertain || !draft.valid() {
            return;
        }
        draft.normalize();
        self.draft = Some(draft.clone());
        self.close_on_success = close;
        if self.store.is_some() && !self.sync_pending && !self.once && draft == self.persisted {
            self.applied = draft;
            if self.apply_failed {
                self.apply_failed = false;
                self.error = None;
                self.write_failed = false;
            }
            if close {
                self.draft = None;
            }
            return;
        }
        let Some(mut store) = self.store.take() else {
            self.write_failed = true;
            self.apply_failed = true;
            if self.error.is_none() {
                self.error = Some(msg!("設定無法保存", "Settings cannot be saved"));
            }
            return;
        };
        let snapshot = if self.sync_pending {
            self.applied.clone()
        } else {
            draft
        };
        let ctx = ctx.clone();
        self.worker = Some(thread::spawn(move || {
            let result = store.save(&snapshot);
            ctx.request_repaint();
            (store, snapshot, result)
        }));
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else {
            return;
        };
        if !worker.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        }
        let worker = self.worker.take().expect("settings worker present");
        match worker.join() {
            Ok((store, snapshot, result)) => {
                self.store = Some(store);
                match result {
                    Ok(()) => {
                        self.applied = snapshot.clone();
                        self.persisted = snapshot;
                        self.error = None;
                        self.write_failed = false;
                        self.apply_failed = false;
                        self.once = false;
                        self.sync_pending = false;
                        if self.close_on_success {
                            self.draft = None;
                        }
                    }
                    Err(Problem::Cleanup) => {
                        self.applied = snapshot.clone();
                        self.persisted = snapshot;
                        self.error = Some(msg!(
                            lang,
                            "設定：{}",
                            "Settings: {}",
                            reason(Problem::Cleanup).get(lang)
                        ));
                        self.once = false;
                        self.sync_pending = true;
                    }
                    Err(e) => {
                        self.error =
                            Some(msg!(lang, "設定：{}", "Settings: {}", reason(e).get(lang)));
                        self.write_failed = true;
                        self.apply_failed = true;
                        self.uncertain = e == Problem::Unknown;
                        if matches!(e, Problem::Changed | Problem::Newer | Problem::Unknown) {
                            self.store = None;
                        }
                    }
                }
            }
            Err(_) => {
                self.uncertain = true;
                self.error = Some(msg!(
                    lang,
                    "設定：{}",
                    "Settings: {}",
                    reason(Problem::Unknown).get(lang)
                ));
            }
        }
        ctx.request_repaint();
    }
    pub fn close_with_warning(&mut self) {
        if !self.busy() && (self.sync_pending || self.uncertain) {
            self.draft = None;
            self.reset_confirm = false;
        }
    }
    pub fn use_once(&mut self) {
        if self.busy() || self.uncertain || self.sync_pending || !self.write_failed {
            return;
        }
        if let Some(mut draft) = self.draft.clone().filter(Preferences::valid) {
            draft.normalize();
            self.draft = Some(draft.clone());
            self.applied = draft;
            self.once = true;
            self.apply_failed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::{fs, time::Instant};

    fn finish(settings: &mut Settings, ctx: &egui::Context) {
        let until = Instant::now() + Duration::from_secs(5);
        while settings.busy() {
            settings.poll(ctx);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
    }
    #[test]
    fn file_defaults_reject_invalid_hex_and_decode_each_field_independently() {
        for bad in ["", "A", "GG", "100", "FF 03", "ＡＡ"] {
            assert!(fill_byte(bad).is_none());
        }
        assert_eq!(fill_byte(" a5 "), Some(165));
        let (value, bad) = Preferences::decode(serde_json::from_str(r#"{"new_fill":0,"gap_fill":256,"backup":true,"verify":false,"bytes_per_row":32,"grid_per_byte":true}"#).unwrap());
        assert!(bad);
        assert_eq!(value.manual_size, 16);
        assert_eq!(value.new_fill, "00");
        assert_eq!(value.gap_fill, "FF");
        assert!(value.backup && !value.verify && value.grid.grid_per_byte);
        assert_eq!(value.grid.row_bytes, 32);
    }

    #[test]
    fn explicit_settings_commit_cancel_and_previous_backup() {
        let dir = Temp::new();
        let root = dir.0.join("prefs");
        let ctx = egui::Context::default();
        let mut settings = Settings::load(Some(root.clone()));
        settings.open().manual_size = 20;
        settings.cancel();
        assert!(!root.exists());
        let first = settings.open();
        first.language = Preference::Fixed(Lang::Zh);
        first.data_size = 18;
        first.manual_size = 18;
        first.grid.ascii = false;
        first.unit = AddressUnit::FourBytes;
        let a = first.clone();
        settings.apply(false, &ctx);
        finish(&mut settings, &ctx);
        assert_eq!(settings.applied, a);
        assert!(settings.draft.is_some());
        let bytes = fs::read(root.join("settings.json")).unwrap();
        settings.open().manual_size = 20;
        settings.cancel();
        assert_eq!(settings.applied, a);
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), bytes);
        let b = settings.open();
        b.interface_size = 18;
        b.stacked = true;
        let b = b.clone();
        settings.apply(true, &ctx);
        finish(&mut settings, &ctx);
        assert!(settings.draft.is_none());
        assert_eq!(Settings::load(Some(root.clone())).applied, b);
        assert_eq!(Settings::load(Some(root.clone())).applied.manual_size, 18);
        assert_eq!(fs::read(root.join("settings.json.bak")).unwrap(), bytes);
        let backup = fs::read(root.join("settings.json.bak")).unwrap();
        settings.open();
        settings.apply(true, &ctx);
        assert!(!settings.busy());
        assert_eq!(fs::read(root.join("settings.json.bak")).unwrap(), backup);
    }

    #[test]
    fn settings_fault_sync_retry_uses_published_snapshot() {
        let dir = Temp::new();
        let root = dir.0.join("prefs");
        let ctx = egui::Context::default();
        let mut p = Settings::load(Some(root.clone()));
        p.open().data_size = 16;
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        let a = fs::read(root.join("settings.json")).unwrap();
        p.open().data_size = 20;
        p.store.as_mut().unwrap().fault = Some(Problem::Cleanup);
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        assert!(p.sync_pending);
        assert_eq!(p.applied.data_size, 20);
        let b = fs::read(root.join("settings.json")).unwrap();
        let backup = fs::read(root.join("settings.json.bak")).unwrap();
        assert_eq!(backup, a);
        // Synthetic C draft cannot become a disk write while retrying B.
        p.open().data_size = 12;
        p.store.as_mut().unwrap().fault = None;
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        assert!(!p.sync_pending);
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), b);
        assert_eq!(fs::read(root.join("settings.json.bak")).unwrap(), a);
        p.cancel();
        assert_eq!(p.applied.data_size, 20);
        assert_eq!(Settings::load(Some(root)).applied.data_size, 20);
    }

    #[test]
    fn settings_invalid_fields_future_file_and_external_changes() {
        let d = Temp::new();
        let root = d.0.clone();
        let main = root.join("settings.json");
        let backup = root.join("settings.json.bak");
        fs::write(
            &main,
            br#"{"schema_version":1,"data_size":9,"manual_size":99,"hover":false,"unit":4,"interface_size":16}"#,
        )
        .unwrap();
        let read = Settings::load(Some(root.clone()));
        assert_eq!(read.applied.data_size, 14);
        assert_eq!(read.applied.manual_size, 16);
        assert!(!read.applied.grid.hover);
        assert_eq!(read.applied.unit, AddressUnit::FourBytes);
        assert_eq!(read.applied.interface_size, 16);
        let future = format!(
            r#"{{"schema_version":2,"future":{}0{}}}"#,
            "[".repeat(140),
            "]".repeat(140)
        );
        for target in [&main, &backup] {
            let prior = fs::read(target).ok();
            fs::write(target, &future).unwrap();
            let mut locked = Settings::load(Some(root.clone()));
            assert!(locked.store.is_none());
            locked.open().interface_size = 18;
            locked.apply(false, &egui::Context::default());
            assert!(!locked.busy());
            assert_eq!(fs::read_to_string(target).unwrap(), future);
            if let Some(prior) = prior {
                fs::write(target, prior).unwrap();
            } else {
                fs::remove_file(target).unwrap();
            }
        }
        let mut p = Settings::load(Some(root.clone()));
        let ctx = egui::Context::default();
        p.open().data_size = 20;
        fs::write(&main, b"external replacement").unwrap();
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        assert!(p.error.is_some() && p.store.is_none());
        assert_eq!(fs::read(&main).unwrap(), b"external replacement");
        p.use_once();
        assert!(p.once);
        assert_eq!(p.applied.data_size, 20);
        assert_eq!(fs::read(&main).unwrap(), b"external replacement");
    }

    #[test]
    fn settings_failed_write_preserves_file_and_allows_explicit_session_use() {
        let d = Temp::new();
        let root = d.0.clone();
        let ctx = egui::Context::default();
        let mut p = Settings::load(Some(root.clone()));
        p.open().interface_size = 16;
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        let a = fs::read(root.join("settings.json")).unwrap();
        p.open().interface_size = 18;
        p.store.as_mut().unwrap().fault = Some(Problem::Replace);
        p.apply(false, &ctx);
        finish(&mut p, &ctx);
        assert_eq!(p.applied.interface_size, 16);
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), a);
        assert!(p.draft.is_some() && p.error.is_some());
        p.use_once();
        assert_eq!(p.applied.interface_size, 18);
        assert!(p.once);
        p.open().interface_size = 12;
        p.cancel();
        assert_eq!(p.applied.interface_size, 18);
        assert_eq!(
            Settings::load(Some(root.clone())).applied.interface_size,
            16
        );
        p.open();
        p.store.as_mut().unwrap().fault = None;
        p.apply(true, &ctx);
        finish(&mut p, &ctx);
        assert!(!p.once && p.draft.is_none());
        assert_eq!(Settings::load(Some(root)).applied.interface_size, 18);
    }

    #[test]
    fn state_and_settings_modes_and_protection_are_independent() {
        use super::super::State;
        let temp = Temp::new();
        let personal = temp.0.join("personal");
        let portable = temp.0.join("portable");
        let mut state = super::super::store::Store::<State>::load(personal.clone())
            .0
            .unwrap();
        let chosen = State {
            settings_category: 2,
            toolbar: false,
            ..Default::default()
        };
        state.save(&chosen).unwrap();
        let mut prefs = Settings::load(Some(personal.clone()));
        let ctx = egui::Context::default();
        prefs.open().data_size = 20;
        prefs.apply(true, &ctx);
        finish(&mut prefs, &ctx);
        assert_eq!(Settings::load(Some(portable.clone())).applied.data_size, 14);
        let mut separate = Settings::load(Some(portable.clone()));
        separate.open().data_size = 12;
        separate.apply(true, &ctx);
        finish(&mut separate, &ctx);
        assert_eq!(Settings::load(Some(personal.clone())).applied.data_size, 20);
        assert_eq!(Settings::load(Some(portable)).applied.data_size, 12);
        let loaded = super::super::store::Store::<State>::load(personal.clone()).1;
        assert_eq!(loaded.settings_category, 2);
        assert!(!loaded.toolbar);
        let future = br#"{"schema_version":999,"unrecognized":{"deeper":true}}"#;
        fs::write(personal.join("state.json"), future).unwrap();
        let mut next = Settings::load(Some(personal.clone()));
        next.open().data_size = 16;
        next.apply(true, &ctx);
        finish(&mut next, &ctx);
        assert_eq!(fs::read(personal.join("state.json")).unwrap(), future);
        assert_eq!(Settings::load(Some(personal.clone())).applied.data_size, 16);
        assert!(
            super::super::store::Store::<State>::load(personal)
                .0
                .is_none()
        );
    }
}
