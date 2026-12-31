// Quick checks follow the disk baseline, not the mutable edit revision.
use super::*;

#[derive(Default)]
pub(super) enum Status {
    #[default]
    Current,
    Changed(SourceInfo),
    Missing,
    Unknown(Message),
}
type Probe = Task<Result<Option<SourceInfo>, Error>>;
#[derive(Default)]
pub(super) struct Checks {
    visible: Option<(DocumentId, Option<[DocumentId; 2]>)>,
    waiting: Vec<(DocumentId, u64, SourceInfo)>,
    running: Option<(DocumentId, u64, Probe)>,
}
impl Checks {
    pub(super) fn finish(&mut self) {
        if let Some((_, _, job)) = self.running.take() {
            let _ = job.join.join();
        }
    }
}
impl Tab {
    pub fn identity(&self) -> u64 {
        self.core_id
    }
    pub fn external_notice(&self, lang: Lang) -> Option<String> {
        let state = match &self.external {
            Status::Current if self.invalid => lang.text("來源失效", "Source invalid"),
            Status::Current => return None,
            Status::Changed(s)
                if self.invalid && self.source.as_ref().is_some_and(|old| old.same_snapshot(s)) =>
            {
                lang.text("需要重開", "Reopen required")
            }
            Status::Changed(s)
                if self
                    .source
                    .as_ref()
                    .is_some_and(|old| old.identity() != s.identity()) =>
            {
                lang.text("檔案已替換", "File replaced")
            }
            Status::Changed(_) => lang.text("磁碟檔案已修改", "File modified on disk"),
            Status::Missing => lang.text("檔案已刪除", "File deleted"),
            Status::Unknown(reason) => {
                return Some(format!(
                    "{} · {} · {}",
                    lang.text("無法確認", "Check failed"),
                    self.memory_state(lang),
                    reason.get(lang)
                ));
            }
        };
        Some(format!("{} · {}", state, self.memory_state(lang)))
    }
    fn memory_state(&self, lang: Lang) -> &'static str {
        if self.invalid {
            lang.text("已停用", "Unavailable")
        } else if self.modified() {
            lang.text("有未存修改", "Unsaved edits")
        } else {
            lang.text("記憶體舊版，無未存修改", "Previous copy, no edits")
        }
    }
    pub fn external_notice_key(&self) -> (DocumentId, u64, u64, u64) {
        (
            self.id,
            self.core_id,
            self.external_notice_epoch,
            self.version,
        )
    }
    pub fn external_notice_checking(&self) -> bool {
        self.check != 0
    }
    pub fn has_external_notice(&self) -> bool {
        self.invalid || !matches!(self.external, Status::Current)
    }
    pub fn external_notice_unseen(&self) -> bool {
        !self.external_notice_seen && self.has_external_notice()
    }
    pub fn acknowledge_external_notice(&mut self) {
        self.external_notice_seen = true;
    }
    pub(super) fn observe_external_notice(&mut self, next: &Status, serial: u64) {
        // A repeated source check or save conflict for the same observation
        // should not reopen the notice. The existing external_epoch remains
        // stricter for independently invalidated previews/bookmark drafts.
        let same = match (&self.external, next) {
            (Status::Current, Status::Current) | (Status::Missing, Status::Missing) => true,
            (Status::Changed(a), Status::Changed(b)) => {
                a.same_snapshot(b) && a.canonical_path() == b.canonical_path()
            }
            (Status::Unknown(a), Status::Unknown(b)) => a == b,
            _ => false,
        };
        if !same {
            self.external_notice_epoch = serial;
            self.external_notice_seen = false;
        }
    }
    pub fn external_notice_hint(&self, lang: Lang) -> Option<&'static str> {
        match self.external {
            Status::Missing => Some(lang.text(
                "請恢復檔案後重新檢查。",
                "Restore the file, then check again.",
            )),
            Status::Unknown(_) => Some(lang.text(
                "請確認檔案可讀取後重新檢查。",
                "Check that the file is readable, then check again.",
            )),
            Status::Current if self.invalid => Some(lang.text(
                "來源無法使用，請重新檢查。",
                "Source unavailable. Check again.",
            )),
            _ => None,
        }
    }
    pub fn can_reload(&self) -> bool {
        self.check == 0 && matches!(self.external, Status::Changed(_))
    }
}
impl Workspace {
    pub fn visible_sources(&self) -> Vec<DocumentId> {
        if let Some(c) = self
            .comparison
            .as_ref()
            .filter(|c| Some(c.page_id) == self.active)
        {
            c.pair.ids.to_vec()
        } else {
            self.active.into_iter().collect()
        }
    }
    pub fn check_visible(&mut self, force: bool, ctx: &egui::Context) {
        let key = self.active.map(|id| {
            (
                id,
                self.comparison
                    .as_ref()
                    .filter(|c| c.page_id == id)
                    .map(|c| c.pair.ids),
            )
        });
        let changed = self.checks.visible != key;
        self.checks.visible = key;
        for id in self.visible_sources() {
            if force
                || changed
                || self.tabs.iter().any(|t| {
                    t.id == id
                        && t.invalid
                        && !t.paused
                        && t.check == 0
                        && matches!(t.external, Status::Current)
                })
            {
                self.recheck(id, ctx);
            }
        }
    }
    pub fn recheck(&mut self, id: DocumentId, ctx: &egui::Context) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let Some(info) = t.source.clone() else { return };
        t.check = operation_id();
        self.checks.waiting.retain(|q| q.0 != id);
        self.checks.waiting.push((id, t.check, info));
        if t.permission == Permission::CapacityReadOnly
            && self
                .edit_work
                .as_ref()
                .is_some_and(|w| w.target() == Some(id))
        {
            self.supersede_copy();
        }
        ctx.request_repaint();
    }
    pub(super) fn poll_checks(&mut self, ctx: &egui::Context) {
        #[cfg(test)]
        if self.hold_source_checks {
            return;
        }
        if self
            .checks
            .running
            .as_ref()
            .is_some_and(|(_, _, j)| j.finished())
        {
            let (id, serial, job) = self.checks.running.take().unwrap();
            let result = job.join.join().unwrap_or(Err(Error::SourceChanged));
            self.receive_check(id, serial, result);
            ctx.request_repaint();
        }
        while self.checks.running.is_none() && !self.checks.waiting.is_empty() {
            let (id, serial, info) = self.checks.waiting.remove(0);
            if !self.tabs.iter().any(|t| t.id == id && t.check == serial) {
                continue;
            }
            match task(ctx, "check-source", move |_| {
                match SourceInfo::probe(info.path()) {
                    Ok(current) => Ok(Some(current)),
                    Err(_)
                        if std::fs::symlink_metadata(info.path())
                            .is_err_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
                    {
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }
            }) {
                Ok(job) => self.checks.running = Some((id, serial, job)),
                Err(source) => self.receive_check(
                    id,
                    serial,
                    Err(Error::Io {
                        operation: "check source",
                        source,
                    }),
                ),
            }
        }
        if self.checks.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30))
        }
    }
    fn receive_check(
        &mut self,
        id: DocumentId,
        serial: u64,
        result: Result<Option<SourceInfo>, Error>,
    ) {
        let Some(t) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && t.check == serial)
        else {
            return;
        };
        t.check = 0;
        let old = t.source.as_ref().unwrap();
        let next = match result {
            Ok(Some(s))
                if (!t.invalid || t.paused)
                    && s.same_snapshot(old)
                    && s.canonical_path() == old.canonical_path() =>
            {
                Status::Current
            }
            Ok(Some(s)) => Status::Changed(s),
            Ok(None) => Status::Missing,
            Err(e) => Status::Unknown(Message::error(&e)),
        };
        // Returning from a native picker probes the same source again.
        // Keep a draft only for an unchanged, identifiable observation.
        let unchanged = match (&t.external, &next) {
            (Status::Current, Status::Current) | (Status::Missing, Status::Missing) => true,
            (Status::Changed(a), Status::Changed(b)) => {
                a.same_snapshot(b) && a.canonical_path() == b.canonical_path()
            }
            _ => false,
        };
        t.observe_external_notice(&next, serial);
        t.external = next;
        if !unchanged {
            t.external_epoch = serial;
        }
        if t.permission != Permission::CapacityReadOnly {
            return;
        }
        let event = t.read_event();
        match t.external {
            Status::Current => return,
            Status::Unknown(_) => {
                if !t.invalid {
                    t.paused = true;
                    t.invalid = true;
                    t.calculator.invalidate();
                    t.refresh();
                    t.search.changed();
                }
            }
            _ => t.invalidate(),
        }
        if let Some(event) = event
            && t.read_event().is_none()
        {
            self.promote_event(event);
        }
        if let Some(c) = self
            .comparison
            .as_mut()
            .filter(|c| c.pair.ids.contains(&id))
        {
            c.clear_round();
        }
        if self
            .edit_work
            .as_ref()
            .is_some_and(|w| w.target() == Some(id))
        {
            self.supersede_copy();
        }
    }
    // Resuming requires both a matching snapshot and the returned document.
    // Collect failures first, including late replies from cancelled reads.
    pub(super) fn resume_checked_sources(&mut self, ctx: &egui::Context) {
        for t in &mut self.tabs {
            if t.paused
                && t.check == 0
                && matches!(t.external, Status::Current)
                && let Some(doc) = &t.doc
            {
                if doc.source_invalid() {
                    t.invalidate();
                } else {
                    t.paused = false;
                    t.invalid = false;
                    t.refresh();
                    if let Some(c) = self
                        .comparison
                        .as_mut()
                        .filter(|c| c.pair.ids.contains(&t.id))
                    {
                        c.resume_checks();
                    }
                }
                ctx.request_repaint();
            }
        }
    }
    pub fn request_reload(&mut self, id: DocumentId, ctx: &egui::Context) {
        self.prepare_reload(id, false, false, ctx)
    }
    pub(super) fn request_save_reload(&mut self, id: DocumentId, ctx: &egui::Context) {
        self.prepare_reload(id, true, false, ctx)
    }
    // The central notice already presents the explicit dirty-data decision.
    // Validate its exact observation and version before reusing the normal
    // source-checked reload. No second confirmation or alternate reload path.
    pub fn request_noticed_reload(
        &mut self,
        key: (DocumentId, u64, u64, u64),
        ctx: &egui::Context,
    ) {
        if self
            .active_tab()
            .is_some_and(|t| t.external_notice_key() == key && t.can_reload())
        {
            self.prepare_reload(key.0, false, true, ctx)
        }
    }
    fn prepare_reload(
        &mut self,
        id: DocumentId,
        confirm: bool,
        already_confirmed: bool,
        ctx: &egui::Context,
    ) {
        let Some(t) = self.active_tab().filter(|t| t.id == id && t.can_reload()) else {
            return;
        };
        let Status::Changed(info) = &t.external else {
            return;
        };
        let request = OpenRequest {
            reload: Some((t.id, t.core_id, t.version)),
            path: info.path().into(),
            expected: Some(info.clone()),
            options: OpenOptions {
                format: FormatChoice::Explicit(t.format),
                read_only: t.requested_read_only,
            },
            serial: operation_id(),
            epoch: None,
            recent: false,
        };
        let dirty = t.modified();
        self.break_group();
        if (dirty || confirm) && !already_confirmed {
            self.reload_prompt = Some(request)
        } else {
            self.start_reload(request, ctx)
        }
    }
    pub fn answer_reload(&mut self, yes: bool, ctx: &egui::Context) {
        if let Some(r) = self.reload_prompt.take() {
            // The existing explicit reload confirmation (including the
            // save-conflict route) already presents this disk observation.
            // A response must not lead to a second automatic question for
            // the same version, or acknowledge an intervening change.
            if self.reload_valid(&r)
                && let Some(t) = self.active_tab_mut()
            {
                t.acknowledge_external_notice();
            }
            if yes {
                self.start_reload(r, ctx)
            }
        }
    }
    fn reload_valid(&self, r: &OpenRequest) -> bool {
        self.active_tab().is_some_and(|t| {
            let (Status::Changed(a), Some(b)) = (&t.external, &r.expected) else {
                return false;
            };
            r.reload == Some((t.id, t.core_id, t.version))
                && t.path.as_ref() == Some(&r.path)
                && a.same_snapshot(b)
                && a.canonical_path() == b.canonical_path()
        })
    }
    fn start_reload(&mut self, r: OpenRequest, ctx: &egui::Context) {
        if !self.reload_valid(&r) {
            self.reload_failed(&r, Error::SourceChanged);
            return;
        }
        if !self.large_available() || self.format_prompt.is_some() || self.picker_exit_pending {
            self.record_failure(msg!(
                "工作進行中，完成後請重試重新載入",
                "Busy. Retry reload when work finishes."
            ));
            return;
        }
        let id = self.active;
        self.launch_open(r, ctx);
        if self.opening() {
            self.reloading = id;
            ctx.request_repaint();
        }
    }
    pub fn reload_active(&self) -> bool {
        self.reloading.is_some() && self.reloading == self.active && self.opening()
    }
    fn reload_failed(&mut self, r: &OpenRequest, e: Error) {
        self.record_failure(msg!(
            lang,
            "{} · 重新載入失敗，已保留原頁。請重新檢查：{}",
            "{} · Reload failed. Original retained. Check again: {}",
            source_text(&r.path),
            lang.error(&e)
        ));
    }
    pub(super) fn accept_reload(
        &mut self,
        r: OpenRequest,
        outcome: OpenOutcome,
        ctx: &egui::Context,
    ) {
        let doc = match outcome {
            OpenOutcome::Checked(inner) => return self.accept_reload(r, *inner, ctx),
            OpenOutcome::Failed(Error::Cancelled) => return,
            OpenOutcome::Failed(e) => return self.reload_failed(&r, e),
            OpenOutcome::Loaded(d) => d,
            _ => return self.reload_failed(&r, Error::SourceChanged),
        };
        let id = r.reload.unwrap().0;
        let mut others = self.existing();
        others.retain(|e| e.id != id);
        if !self.reload_valid(&r)
            || self.edit_blocked()
            || self.discard_prompt.is_some()
            || self.reading.as_ref().is_some_and(|j| j.key.id == id)
            || self.compare_read_borrowed(id)
            || !matches!(matching(doc.source_opt().unwrap(), &others), Ok(None))
        {
            self.reload_failed(&r, Error::SourceChanged);
            return;
        }
        self.handoff(id, *doc, ctx);
        self.success(msg!("已重新載入", "Reloaded"));
    }
    fn handoff(&mut self, id: DocumentId, doc: Document, ctx: &egui::Context) {
        self.promote_read(id);
        self.supersede_copy();
        self.retire_replace();
        let old = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
        let mut next = Tab::new(id, doc);
        next.requested_read_only = old.requested_read_only;
        next.position = old.position.clone();
        next.visible_rows = old.visible_rows;
        next.hex_input = old.hex_input;
        next.mode = old.mode;
        let bounds = next.doc.as_ref().unwrap().bounds();
        if next
            .position
            .selection
            .is_some_and(|s| s.range().start() < bounds.start() || s.range().end() > bounds.end())
        {
            next.position.collapse();
        }
        next.position.set_bounds(bounds, next.visible_rows);
        if old.core_id != next.core_id {
            self.history.forget(old.core_id)
        }
        if let Some(c) = &mut self.comparison
            && let Some(side) = c.pair.ids.iter().position(|&x| x == id)
        {
            if next.format != old.format {
                c.pair.bases[side] = 0
            }
            c.clear_round();
        }
        *old = next;
        self.tab_revision = self.tab_revision.wrapping_add(1);
        self.reconcile_comparison(ctx);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::{Temp, hold_actual_open, wait_for_checked_open};
    use std::fs;
    fn wait(w: &mut Workspace, c: &egui::Context) {
        let until = Instant::now() + Duration::from_secs(10);
        while w.busy() || w.tabs.iter().any(|t| t.check != 0) {
            w.poll(c);
            thread::sleep(Duration::from_millis(1));
            assert!(Instant::now() < until);
        }
    }
    fn load(
        w: &mut Workspace,
        c: &egui::Context,
        path: &Path,
        format: Format,
        read_only: bool,
    ) -> u64 {
        w.launch_open(
            OpenRequest::new(
                path.into(),
                OpenOptions {
                    format: FormatChoice::Explicit(format),
                    read_only,
                },
            ),
            c,
        );
        wait(w, c);
        w.active.unwrap()
    }
    fn check(w: &mut Workspace, c: &egui::Context) {
        w.check_visible(true, c);
        wait(w, c);
    }
    #[test]
    fn external_notice_generation_and_stale_confirmation() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let p = tmp.0.join("observed.bin");
        fs::write(&p, [0x10, 0x20]).unwrap();
        let id = load(&mut w, &c, &p, Format::Binary, false);
        fs::write(&p, [1, 2, 3]).unwrap();
        check(&mut w, &c);
        let changed = w.tabs[0].external_notice_key();
        assert!(w.tabs[0].external_notice_unseen());
        w.tabs[0].acknowledge_external_notice();
        check(&mut w, &c);
        assert_eq!(w.tabs[0].external_notice_key(), changed);
        assert!(!w.tabs[0].external_notice_unseen());
        fs::write(&p, [4]).unwrap();
        check(&mut w, &c);
        assert!(w.tabs[0].external_notice_unseen());
        w.request_noticed_reload(changed, &c);
        assert!(!w.opening());
        assert_eq!(w.tabs[0].cell(0), Cell::Data(0x10));

        let before_edit = w.tabs[0].external_notice_key();
        assert!(w.type_byte(0, 0xab, 1, &c));
        w.request_noticed_reload(before_edit, &c);
        assert!(!w.opening());
        assert_eq!(w.tabs[0].cell(0), Cell::Data(0xab));
        assert_eq!(w.history_summary().undo, 1);
        w.request_reload(id, &c);
        assert!(w.reload_prompt.is_some());
        fs::write(&p, [8, 9]).unwrap();
        check(&mut w, &c);
        // Closing an old explicit confirmation must not acknowledge the
        // newly observed revision that arrived while it was open.
        w.answer_reload(false, &c);
        assert!(w.tabs[0].external_notice_unseen());
        assert!(!w.opening());
        assert_eq!(w.tabs[0].cell(0), Cell::Data(0xab));
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        check(&mut w, &c);
        assert!(w.tabs[0].external_notice_unseen());
        assert!(!w.tabs[0].can_reload());
        let unknown = w.tabs[0].external_notice_key();
        w.tabs[0].acknowledge_external_notice();
        check(&mut w, &c);
        assert_eq!(w.tabs[0].external_notice_key(), unknown);
        assert!(!w.tabs[0].external_notice_unseen());
        fs::remove_dir(&p).unwrap();
        fs::write(&p, [5, 6]).unwrap();
        check(&mut w, &c);
        assert!(w.tabs[0].external_notice_unseen());
        assert_eq!(w.active, Some(id));
        w.request_noticed_reload(w.tabs[0].external_notice_key(), &c);
        wait(&mut w, &c);
        assert_eq!(w.active, Some(id));
        assert_eq!(w.tabs[0].cell(0), Cell::Data(5));
        assert_eq!(w.history_summary().steps, 0);
    }
    #[test]
    fn external_recheck_during_edit_reload_and_alias() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let p = tmp.0.join("image.custom");
        fs::write(&p, b":0100100011DE\n:00000001FF\n").unwrap();
        let a = load(&mut w, &c, &p, Format::IntelHex, false);
        let old = w.tabs[0].core_id;
        fs::write(&p, b"not HEX").unwrap();
        w.recheck(a, &c);
        w.poll(&c);
        assert!(w.type_byte(16, 0x12, 1, &c));
        wait(&mut w, &c);
        assert!(
            w.tabs[0]
                .external_notice(Lang::En)
                .unwrap()
                .contains("Unsaved")
        );
        w.request_reload(a, &c);
        w.answer_reload(true, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].core_id, old);
        assert_eq!(w.tabs[0].cell(16), Cell::Data(18));
        assert_eq!(w.history_summary().undo, 1);
        assert!(w.failure.is_some());
        fs::write(&p, b":0100100022CD\n:00000001FF\n").unwrap();
        check(&mut w, &c);
        w.request_reload(a, &c);
        w.answer_reload(true, &c);
        wait_for_checked_open(&w);
        fs::write(&p, b":0100100033BC\n:00000001FF\n\n").unwrap();
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].core_id, old);
        check(&mut w, &c);
        w.request_reload(a, &c);
        w.answer_reload(true, &c);
        w.cancel_open();
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].cell(16), Cell::Data(18));
        w.request_reload(a, &c);
        w.answer_reload(true, &c);
        w.history_move_with_context(false, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].core_id, old);
        assert_eq!(w.history_summary().redo, 1);
        w.request_reload(a, &c);
        wait(&mut w, &c);
        assert_ne!(w.tabs[0].core_id, old);
        assert_eq!(w.tabs[0].cell(16), Cell::Data(0x33));
        let q = tmp.0.join("sub/image.custom");
        fs::create_dir(q.parent().unwrap()).unwrap();
        fs::copy(&p, &q).unwrap();
        let b = load(&mut w, &c, &q, Format::IntelHex, false);
        assert_ne!(a, b);
        w.switch(a);
        fs::remove_file(&p).unwrap();
        check(&mut w, &c);
        assert!(matches!(w.tabs[0].external, Status::Missing));
        fs::create_dir(&p).unwrap();
        check(&mut w, &c);
        assert!(matches!(w.tabs[0].external, Status::Unknown(_)));
        fs::remove_dir(&p).unwrap();
        fs::hard_link(&q, &p).unwrap();
        check(&mut w, &c);
        let current = w.tabs[0].core_id;
        w.request_reload(a, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].core_id, current);
        assert_eq!(w.active, Some(a));
        eprintln!(
            "explicit HEX invalid, changed during open, cancelled, stale consent, retry, missing, unknown, alias refused"
        );
    }
    #[test]
    fn external_capacity_never_revives_and_keeps_open_intent() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        for requested in [true, false] {
            let mut w = Workspace::default();
            let p = tmp.0.join("capacity.bin");
            fs::File::create(&p)
                .unwrap()
                .set_len(EDIT_LIMIT + 1)
                .unwrap();
            let id = load(&mut w, &c, &p, Format::Binary, requested);
            assert_eq!(w.tabs[0].storage, StorageKind::Paged);
            w.demand_view(2, &c);
            wait(&mut w, &c);
            assert_eq!(w.tabs[0].cell(0), Cell::Data(0));
            let (release, _) = w.hold_visible_read_for_test(&c);
            release.send(()).unwrap();
            while !w.reading_finished_for_test() {
                thread::yield_now()
            }
            let old = tmp.0.join("prior.bin");
            fs::rename(&p, &old).unwrap();
            fs::write(&p, [42]).unwrap();
            check(&mut w, &c);
            assert!(
                w.tabs[0].invalid
                    && w.tabs[0].doc.is_none()
                    && w.tabs[0].view.is_none()
                    && w.copy_target().is_none()
            );
            fs::remove_file(&p).unwrap();
            fs::rename(&old, &p).unwrap();
            check(&mut w, &c);
            assert!(w.tabs[0].invalid);
            fs::write(&p, [42]).unwrap();
            check(&mut w, &c);
            w.request_reload(id, &c);
            wait(&mut w, &c);
            w.demand_view(1, &c);
            wait(&mut w, &c);
            assert_eq!(w.tabs[0].cell(0), Cell::Data(42));
            assert_eq!(w.tabs[0].can_edit(), !requested);
            eprintln!(
                "paged > limit, late success retired, smaller file requested read only {requested}"
            );
        }
    }
    #[test]
    fn external_resident_read_only_and_sparse_capacity() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        for capacity in [false, true] {
            let mut w = Workspace::default();
            let p = tmp.0.join("resident.hex");
            fs::write(&p, b":0100100011DE\n:00000001FF\n").unwrap();
            let a = load(&mut w, &c, &p, Format::IntelHex, true);
            assert_eq!(w.tabs[0].storage, StorageKind::Sparse);
            // Exercise the Desktop capacity policy over real resident sparse storage.
            if capacity {
                w.tabs[0].permission = Permission::CapacityReadOnly;
            }
            w.demand_view(1, &c);
            wait(&mut w, &c);
            assert_eq!(w.tabs[0].cell(16), Cell::Data(17));
            let (release, _) = w.hold_visible_read_for_test(&c);
            w.tabs[0].check = operation_id();
            let serial = w.tabs[0].check;
            w.receive_check(a, serial, Err(Error::SourceChanged));
            assert_eq!(w.tabs[0].invalid, capacity);
            w.recheck(a, &c);
            let deadline = Instant::now() + Duration::from_secs(5);
            while w.tabs[0].check != 0 {
                w.poll(&c);
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            assert_eq!(w.tabs[0].search_ready(), !capacity);
            release.send(()).unwrap();
            wait(&mut w, &c);
            assert!(!w.tabs[0].invalid);
            w.demand_view(1, &c);
            wait(&mut w, &c);
            fs::write(&p, b":0100100022CD\n:00000001FF\n\n").unwrap();
            check(&mut w, &c);
            assert_eq!(w.tabs[0].invalid, capacity);
            assert_eq!(
                w.tabs[0].cell(16),
                if capacity {
                    Cell::Unavailable
                } else {
                    Cell::Data(17)
                }
            );
            assert_eq!(w.tabs[0].read_source.is_none(), capacity);
            w.request_reload(a, &c);
            wait(&mut w, &c);
            w.demand_view(1, &c);
            wait(&mut w, &c);
            assert_eq!(w.tabs[0].cell(16), Cell::Data(34));
        }
    }
    #[test]
    fn external_zero_revision_queue_and_departure() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let p = tmp.0.join("a.bin");
        let q = tmp.0.join("b.bin");
        let r = tmp.0.join("c.bin");
        for path in [&p, &q, &r] {
            fs::write(path, [1, 2]).unwrap()
        }
        let a = load(&mut w, &c, &p, Format::Binary, false);
        let old = w.edit_target().unwrap();
        let (release, _) = hold_actual_open(&mut w, q, &c);
        w.launch_open(OpenRequest::new(r, Default::default()), &c);
        let serial = w.queued.as_ref().unwrap().serial;
        fs::write(&p, [8]).unwrap();
        w.recheck(a, &c);
        while w.tabs[0].check != 0 {
            w.poll(&c);
            thread::sleep(Duration::from_millis(1));
        }
        w.request_reload(a, &c);
        assert_eq!(w.queued.as_ref().unwrap().serial, serial);
        assert!(w.failure.as_ref().unwrap().get(Lang::Zh).contains("重試"));
        release.send(()).unwrap();
        wait(&mut w, &c);
        assert_eq!(w.tabs.len(), 3);
        w.switch(a);
        w.request_reload(a, &c);
        let other = w.tabs[2].id;
        w.switch(other);
        wait(&mut w, &c);
        assert_eq!(w.active, Some(other));
        assert_eq!(w.tabs[0].cell(0), Cell::Data(1));
        w.switch(a);
        w.request_reload(a, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].version, 0);
        assert_eq!(w.tabs[0].cell(0), Cell::Data(8));
        assert!(!w.target_valid(old));
        fs::write(&p, [5, 6]).unwrap();
        check(&mut w, &c);
        w.request_reload(a, &c);
        w.request_close(Close::Page(a));
        wait(&mut w, &c);
        assert!(w.tabs.iter().all(|t| t.id != a));
        let new = load(&mut w, &c, &p, Format::Binary, false);
        assert_ne!(a, new);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(5));
    }

    #[test]
    fn external_handoff_retires_old_checks_and_preserves_pair() {
        use bineditor_tool_core::{
            output::{Scope, Target},
            safe_output::{Adoption, Intent, Request, Session},
        };
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let p = tmp.0.join("source.bin");
        let q = tmp.0.join("peer.bin");
        fs::write(&p, [3, 4, 5]).unwrap();
        fs::write(&q, [6, 7]).unwrap();
        let a = load(&mut w, &c, &p, Format::Binary, false);
        let b = load(&mut w, &c, &q, Format::Binary, false);
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [42, 80],
            },
            &c,
        )
        .unwrap();
        wait(&mut w, &c);
        w.switch(a);
        assert!(w.type_byte(0, 9, 1, &c));
        let old = w.tabs[0].core_id;
        let start = w.tabs[0].position.selection;
        for (name, target, bases) in [
            ("renamed.bin", Target::Binary(None), [42, 80]),
            ("new.bin", Target::IntelHex(Some(30)), [0, 80]),
        ] {
            w.break_group();
            w.recheck(a, &c);
            w.poll(&c);
            let stale = w.tabs[0].check;
            // Synchronous controlled handoff. No frame runs with a borrowed model.
            let mut doc = w.tabs[0].doc.take().unwrap();
            let plan = doc
                .output_request(Scope::Whole, target)
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            let path = tmp.0.join(name);
            let saved = Session::default().save(
                &mut doc,
                &mut w.history,
                Request::new(plan, Intent::SaveAs(path.clone()), Default::default()),
                &Default::default(),
                &mut (),
            );
            assert!(matches!(saved.document, Adoption::Installed));
            w.handoff(a, doc, &c);
            w.receive_check(a, stale, Err(Error::SourceChanged));
            assert_eq!(w.tabs[0].path.as_ref(), Some(&path));
            assert!(w.tabs[0].external_notice(Lang::En).is_none());
            assert_eq!(w.comparison.as_ref().unwrap().pair.bases, bases);
            if name == "renamed.bin" {
                assert_eq!(w.tabs[0].core_id, old);
                assert_eq!(w.tabs[0].position.selection, start);
                assert_eq!(w.history_summary().undo, 1);
            } else {
                assert_ne!(w.tabs[0].core_id, old);
                assert_eq!(w.history_summary().steps, 0);
                assert_eq!(w.tabs[0].cell(30), Cell::Data(9));
            }
            w.enter_comparison();
            wait(&mut w, &c);
            w.switch(a);
            eprintln!("handoff {name} pair={bases:?}");
        }
    }
    #[test]
    fn external_async_typing_boundary() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        let path = tmp.0.join("typed.bin");
        fs::write(&path, vec![0; SYNC_EDIT_BYTES as usize + 1]).unwrap();
        for delay in [999, 1000, 1001] {
            for interrupt in [true, false] {
                let mut w = Workspace::default();
                load(&mut w, &c, &path, Format::Binary, false);
                assert!(w.toggle_mode());
                assert!(w.type_byte(0, 1, 0, &c));
                wait(&mut w, &c);
                assert!(w.type_byte(1, 2, delay, &c));
                assert!(w.editing());
                if interrupt {
                    w.break_group()
                }
                wait(&mut w, &c);
                assert_eq!(
                    w.history_summary().undo,
                    if interrupt || delay > 1000 { 2 } else { 1 }
                );
                assert_eq!(w.tabs[0].cell(1), Cell::Data(2));
                eprintln!(
                    "typed {delay} interrupt={interrupt} steps={}",
                    w.history_summary().steps
                );
            }
        }
    }

    #[test]
    fn external_late_search_copy_and_comparison() {
        use bineditor_tool_core::SearchRequest;
        let tmp = Temp::new();
        let c = egui::Context::default();
        for job in ["search", "copy", "comparison"] {
            let mut w = Workspace::default();
            let path = tmp.0.join("late.hex");
            let other = tmp.0.join("peer.bin");
            fs::write(&path, b":0100100011DE\n:00000001FF\n").unwrap();
            fs::write(&other, [17]).unwrap();
            let peer = load(&mut w, &c, &other, Format::Binary, false);
            let id = load(&mut w, &c, &path, Format::IntelHex, true);
            w.tabs[1].permission = Permission::CapacityReadOnly;
            w.demand_view(1, &c);
            wait(&mut w, &c);
            w.test_clipboard(Some("sentinel"), false);
            match job {
                "copy" => {
                    w.copy(&c);
                    super::super::tests::wait_for_edit_finished(&w);
                }
                "search" => {
                    w.tabs[1].search.text = "11".into();
                    w.tabs[1].search.changed();
                    let q = w.query(SearchRequest::All, 0).unwrap();
                    w.submit_search(q, None, &c);
                    while !w.searching.as_ref().unwrap().job.finished() {
                        thread::yield_now()
                    }
                }
                _ => {
                    w.accept_pair(
                        Pair {
                            ids: [peer, id],
                            bases: [16, 0],
                        },
                        &c,
                    )
                    .unwrap();
                }
            }
            fs::write(&path, b":00000001FF\n").unwrap();
            w.check_visible(true, &c);
            while w.tabs.iter().any(|t| t.check != 0) {
                w.poll_checks(&c);
                thread::sleep(Duration::from_millis(1));
            }
            wait(&mut w, &c);
            assert!(w.tabs[1].invalid && !w.tabs[0].invalid);
            assert!(w.tabs[1].search.list.is_none() && w.tabs[1].search.hit.is_none());
            assert_eq!(w.clipboard_text().as_deref(), Some("sentinel"));
            assert!(!w.compare_valid());
            if let Some(pair) = w.comparison() {
                assert!(pair.result_total().is_none())
            }
            eprintln!("late {job} retired, peer retained");
        }
    }

    #[test]
    fn external_reader_first_and_borrowed_return() {
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let path = tmp.0.join("visible.bin");
        fs::File::create(&path)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        let id = load(&mut w, &c, &path, Format::Binary, true);
        check(&mut w, &c);
        fs::write(&path, [51, 52]).unwrap();
        w.demand_view(1, &c);
        wait(&mut w, &c);
        assert!(w.tabs[0].invalid);
        let event = w.tabs[0].read_event().unwrap();
        w.check_visible(false, &c);
        wait(&mut w, &c);
        assert!(
            w.unseen_transfer_errors
                .iter()
                .any(|e| e.id == event && e.status.is_some())
        );
        assert!(w.tabs[0].can_reload());
        w.request_reload(id, &c);
        wait(&mut w, &c);
        w.demand_view(1, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].cell(0), Cell::Data(51));
        let core = w.tabs[0].core_id;
        let (release, _) = w.hold_visible_read_for_test(&c);
        fs::write(&path, [99]).unwrap();
        w.recheck(id, &c);
        while w.tabs[0].check != 0 {
            w.poll(&c);
            thread::sleep(Duration::from_millis(1));
        }
        w.request_reload(id, &c);
        while w.opening() {
            w.poll(&c);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(w.tabs[0].core_id, core);
        release.send(()).unwrap();
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].doc.as_ref().unwrap().id(), core);
        w.request_reload(id, &c);
        wait(&mut w, &c);
        assert_ne!(w.tabs[0].core_id, core);
        w.demand_view(1, &c);
        wait(&mut w, &c);
        assert_eq!(w.tabs[0].cell(0), Cell::Data(99));
        eprintln!(
            "visible read first, reload without switching; borrowed revision 0 blocked, returned then reloaded 0"
        );
    }
}
