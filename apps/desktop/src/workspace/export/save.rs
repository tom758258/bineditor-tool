use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Save {
    pub id: u64,
    core: u64,
    version: u64,
    activation: u64,
    pub target: out::Target,
    pub verify: bool,
    pub backup: bool,
    // Draft generation and explicit write request, carried through the queue.
    pub draft: Option<(u64, bool)>,
}
impl Save {
    pub fn matches(self, t: &Tab) -> bool {
        (t.id, t.core_id, t.version) == (self.id, self.core, self.version)
    }
}
pub(crate) type Pending = (Save, Box<disk::Report>, Box<disk::PendingSave>, bool);
pub(crate) struct Prepared {
    pub key: Save,
    pub to: Option<PathBuf>,
    pub plan: out::Plan,
    pub waited: bool,
    pub serial: u64,
}
pub(super) struct Saved {
    save_as: bool,
    pub(super) report: Box<disk::Report>,
    handoff: Option<disk::Handoff>,
    frozen: bool,
    external: Option<SourceInfo>,
}
#[derive(Default)]
pub(crate) struct Saves {
    pub ready: Option<Prepared>,
    pub failed_draft: Option<u64>,
    pub batch: Batch,
    pub follow: Option<(Save, Route)>,
    route: Option<Route>,
}
impl Workspace {
    pub fn save_key(&self, id: u64) -> Option<Save> {
        let t = self.tabs.iter().find(|t| t.id == id && t.can_edit())?;
        (!self.output.disabled
            && self
                .output
                .running
                .as_ref()
                .is_none_or(|w| w.target() != Some(id)))
        .then(|| {
            Save::new(
                t,
                self.tab_revision,
                self.default_backup,
                self.default_verify,
            )
        })
    }
    pub fn valid_save(&self, k: Save) -> bool {
        self.tab_revision == k.activation && self.tabs.iter().any(|t| k.matches(t) && t.can_edit())
    }
    pub fn planning_copy(&self, k: Save) -> bool {
        k.draft.is_some()
            && (self
                .output
                .running
                .as_ref()
                .is_some_and(|w| w.preview && w.save == Some(k))
                || matches!(&self.queued,Some(Waiting{action:Action::Save(key,_),..}) if *key==k))
    }
    pub fn cancel_copy_plan(&mut self, k: Save) {
        if !self.planning_copy(k) {
            return;
        }
        if let Some(w) = &self.output.running
            && w.save == Some(k)
            && w.preview
        {
            w.cancel()
        }
        if let Some(Waiting {
            action: Action::Save(key, _),
            serial,
            ..
        }) = &self.queued
            && *key == k
        {
            self.withdraw(*serial)
        }
    }
    pub fn plan_save(&mut self, k: Save, to: Option<PathBuf>, ctx: &egui::Context) {
        self.break_group();
        if !self.valid_save(k)
            || self.waiting_full()
            || self.output.disabled
            || self.edit_completion.is_some()
        {
            self.save_stopped();
            return;
        }
        if self.open_incumbent() && self.discard_prompt.is_none() {
            let path = to
                .clone()
                .or_else(|| {
                    self.tabs
                        .iter()
                        .find(|t| k.matches(t))
                        .and_then(|t| t.path.clone())
                })
                .unwrap_or_default();
            self.queued = Some(Waiting {
                path,
                serial: operation_id(),
                action: Action::Save(k, to),
            });
            self.success(msg!("等待工作完成後確認儲存", "Waiting to confirm save"));
            return;
        }
        if self.open_incumbent() || self.edit_blocked() && !self.output.saves.batch.saving {
            self.save_stopped();
            return;
        }
        self.start_save(k, to, false, ctx)
    }
    fn save_stopped(&mut self) {
        self.stop_batch();
        self.unseen_transfer_failure(msg!(
            "文件或工作已變，請重新儲存",
            "Document or job changed. Save again"
        ))
    }
    pub fn start_save(&mut self, k: Save, to: Option<PathBuf>, waited: bool, ctx: &egui::Context) {
        if self.open_incumbent() {
            self.save_stopped();
            return;
        }
        let Some(t) = self.tabs.iter().find(|t| k.matches(t) && t.editable()) else {
            self.save_stopped();
            return;
        };
        if waited && !self.valid_save(k) {
            self.save_stopped();
            return;
        }
        let Some(path) = to.clone().or_else(|| t.path.clone()) else {
            self.save_stopped();
            return;
        };
        let Ok(req) = t
            .doc
            .as_ref()
            .unwrap()
            .output_request(out::Scope::Whole, k.target)
        else {
            self.save_stopped();
            return;
        };
        self.launch_output(ctx, None, path.clone(), true, None, move |session, w, s| {
            if let Some(found) = session.inspect_recovery(&path)? {
                return Ok(Done::Inspect(path, Some(Box::new(found)), None));
            }
            let plan = req
                .plan(&mut |p| {
                    w.0.lock().unwrap().progress = Some(disk::Progress {
                        stage: disk::Stage::Inspect,
                        bytes: p.done,
                        total: p.total,
                    });
                    s.cancelled()
                })
                .map_err(|e| disk::Problem::Plan(e.problem))?;
            Ok(Done::Planned(
                Box::new(Prepared {
                    key: k,
                    to,
                    plan,
                    waited,
                    serial: s.id,
                }),
                waited,
            ))
        });
        self.bind_save(k)
    }
    fn bind_save(&mut self, k: Save) {
        if self.output.running.is_none() {
            self.stop_batch();
            return;
        }
        if let Some(w) = &mut self.output.running {
            w.save = Some(k);
            self.tabs
                .iter_mut()
                .find(|t| k.matches(t))
                .unwrap()
                .edit_busy = true;
        }
    }
    pub fn send_save(
        &mut self,
        Prepared {
            key: k, to, plan, ..
        }: Prepared,
        ctx: &egui::Context,
    ) {
        if self.open_incumbent() {
            self.save_stopped();
            return;
        }
        let Some(t) = self.tabs.iter().find(|t| k.matches(t) && t.editable()) else {
            self.save_stopped();
            return;
        };
        let path = to.clone().or_else(|| t.path.clone()).unwrap();
        let save_as = to.is_some();
        let options = disk::Options {
            verify: k.verify,
            backup: k.backup && !save_as,
        };
        #[cfg(test)]
        {
            self.output.last_core_options = Some((options.verify, options.backup));
        }
        let req = disk::Request::new(
            plan,
            to.map_or(disk::Intent::Save, disk::Intent::SaveAs),
            options,
        );
        let Ok(work) = t.doc.as_ref().unwrap().save_work(req) else {
            self.save_stopped();
            return;
        };
        let res = self.reservations_except(Some(k.id));
        self.launch_output(
            ctx,
            None,
            path,
            false,
            Some(work.cancellation()),
            move |session, w, _| {
                let (report, handoff) = work.run(session, &res(), w);
                let frozen = session.frozen_target(&report.destination);
                Ok(Done::Saved(Box::new(Saved {
                    save_as,
                    external: if matches!(
                        report.problem,
                        Some(disk::Problem::Declined(disk::Reason::External))
                    ) {
                        SourceInfo::probe(&report.destination).ok().filter(|s| {
                            report.previous.as_ref().is_some_and(|v| {
                                s.identity() == v.id
                                    && s.original_len() == v.length
                                    && s.modified() == v.modified
                            })
                        })
                    } else {
                        None
                    },
                    report: Box::new(report),
                    handoff,
                    frozen,
                })))
            },
        );
        self.bind_save(k)
    }
    pub(super) fn collect_save(&mut self, k: Save, s: Saved, ctx: &egui::Context) -> bool {
        let Saved {
            save_as,
            report: r,
            handoff,
            frozen,
            external,
        } = s;
        let path = source_text(&r.destination);
        if frozen && !self.output.frozen.contains(&r.destination) {
            self.output.frozen.push(r.destination.clone())
        }
        self.output.completed = None;
        let route = self.output.saves.route.take();
        let Some(h) = handoff else {
            if !r.cancelled
                && let Some(t) = self.tabs.iter_mut().find(|t| k.matches(t))
            {
                let k = Save {
                    draft: None,
                    activation: self.tab_revision,
                    ..k
                };
                match r.problem {
                    Some(disk::Problem::UseSave) => {
                        self.output.saves.follow = Some((k, Route::Original));
                        return true;
                    }
                    Some(disk::Problem::Declined(
                        reason @ (disk::Reason::External | disk::Reason::Recreate),
                    )) => {
                        t.check = 0;
                        t.external_epoch = operation_id();
                        let next = if let Some(s) = external {
                            external::Status::Changed(s)
                        } else if r.previous.is_none() {
                            external::Status::Missing
                        } else {
                            external::Status::Unknown(msg!("請重查", "Recheck"))
                        };
                        t.observe_external_notice(&next, t.external_epoch);
                        // The explicit save-conflict question already showed
                        // this identifiable observation. Do not immediately
                        // repeat it on Back. An unidentifiable or intervening
                        // observation has not been presented and stays new.
                        let shown = matches!(
                            (&next, reason),
                            (external::Status::Changed(_), disk::Reason::External)
                                | (external::Status::Missing, disk::Reason::Recreate)
                        );
                        t.external = next;
                        if shown {
                            t.acknowledge_external_notice();
                        }
                        if route == Some(Route::Copy) {
                            self.output.saves.follow = Some((k, Route::Copy));
                            return true;
                        }
                        if route == Some(Route::Reload) {
                            self.stop_batch();
                            self.closing = None;
                            self.close_prompt = None;
                            self.switch(k.id);
                            if self.active_tab().is_some_and(Tab::can_reload) {
                                self.request_save_reload(k.id, ctx)
                            } else {
                                self.unseen_transfer_failure(msg!(
                                    "請重查來源再重新載入",
                                    "Recheck the source before reloading"
                                ))
                            }
                            return false;
                        }
                    }
                    _ => {}
                }
            }

            if r.state == disk::State::Unchanged && r.problem.is_none() {
                let message = msg!("沒有修改 · {path}", "No changes · {path}");
                if self.failure.is_some() {
                    self.output.completed = Some(message.clone())
                }
                self.success(message);
                return true;
            }
            if matches!(r.problem, Some(disk::Problem::Protected))
                && self
                    .tabs
                    .iter()
                    .any(|t| k.matches(t) && t.path.as_ref() == Some(&r.destination))
            {
                self.unseen_transfer_failure(msg!("受保護 · {path} · 若原件已刪除，請返回原頁儲存並確認重建","Protected · {path} · If deleted, return to the original tab and use Save to confirm recreation"));
            } else {
                self.unseen_transfer_failure(summary(&r));
            }
            return false;
        };
        let Some(t) = self.tabs.iter_mut().find(|t| k.matches(t) && t.can_edit()) else {
            self.unseen_transfer_failure(msg!(
                "已寫入，原文件已變 · {path}",
                "Written but document changed · {path}"
            ));
            return false;
        };
        let first_path = t.path.is_none();
        let d = t.doc.as_mut().unwrap();
        match h.install(d, &mut self.history) {
            disk::Adoption::Pending { reason, retry } => {
                t.pending_save = Some((k, r, retry, save_as));
                self.unseen_transfer_failure(msg!(
                    "已寫入檔案，分頁尚未更新（不會再次寫入） · {path} · {reason:?}",
                    "File written, tab not updated yet (will not write again) · {path} · {reason:?}"
                ));
                return false;
            }
            disk::Adoption::Installed => {}
            disk::Adoption::Unchanged => unreachable!(),
        }
        let rebuilt = d.id() != k.core;
        let binary = d.format() == Format::Binary;
        if rebuilt {
            let doc = t.doc.take().unwrap();
            let mut next = Tab::new(k.id, doc);
            next.position.unit = t.position.unit;
            next.visible_rows = t.visible_rows;
            next.external_epoch = operation_id();
            *t = next;
            self.tab_revision = self.tab_revision.wrapping_add(1);
        } else {
            t.pending_save = None;
            t.version = d.version();
            t.calculator.invalidate();
            t.source = d.source_opt().cloned();
            t.path = Some(r.destination.clone());
            t.check = 0;
            t.external = Default::default();
            t.external_epoch = operation_id();
            t.external_notice_epoch = t.external_epoch;
            t.external_notice_seen = false;
            t.search.edited();
            t.refresh();
        }
        if first_path {
            self.bookmarks.adopt_first(k.id, &r.destination, !rebuilt);
            self.bookmarks.tick(ctx);
        }
        if save_as {
            self.remember(1, &r.destination);
        }
        if self.active == Some(k.id) {
            self.retire_replace();
        }
        if let Some(c) = self
            .comparison
            .as_mut()
            .filter(|c| c.pair.ids.contains(&k.id))
        {
            if rebuilt {
                let side = c.pair.ids.iter().position(|&id| id == k.id).unwrap();
                c.pair.bases[side] = 0;
            }
            c.clear_round()
        }
        self.reconcile_comparison(ctx);
        let message = if r.state == disk::State::SuccessWithWarning {
            summary(&r)
        } else if rebuilt
            && binary
            && self
                .comparison
                .as_ref()
                .is_some_and(|c| c.pair.ids.contains(&k.id))
        {
            msg!(
                "儲存完成 · {path} · 比較基址已設為 0，可重新指定",
                "Saved · {path} · Comparison base reset to 0. You can set a new base"
            )
        } else {
            msg!("儲存完成 · {path}", "Saved · {path}")
        };
        if self.failure.is_some() {
            self.output.completed = Some(message.clone())
        }
        if r.state == disk::State::SuccessWithWarning {
            self.saved_warning(k.id, message);
            return true;
        }
        self.success(message);
        true
    }
    pub(crate) fn saved_warning(&mut self, id: u64, message: Message) {
        let related = |c: &Close| !matches!(c,Close::Page(page) if *page!=id);
        if self
            .closing
            .or(self.close_prompt)
            .as_ref()
            .is_some_and(related)
            && let Some(which) = self.closing.take().or_else(|| self.close_prompt.take())
        {
            self.begin_batch(which);
            let b = &mut self.output.saves.batch;
            if let Some(k) = b.current.take() {
                b.remaining.push_front(k)
            }
        }
        if self.discard_prompt.as_ref().is_some_and(related) {
            self.output.saves.batch.warning = Some(message.clone())
        } else {
            self.unseen_transfer_failure(message);
            return;
        }
        self.success(message);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Copy,
    Reload,
    Original,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub current: Option<Save>,
    pub saving: bool,
    discarded: Vec<Save>,
    remaining: VecDeque<Save>,
    pub warning: Option<Message>,
}
impl Workspace {
    pub fn begin_batch(&mut self, which: Close) {
        let mut remaining: VecDeque<_> = self
            .tabs
            .iter()
            .filter(|t| t.modified() && !matches!(which,Close::Page(id) if id!=t.id))
            .map(|t| {
                Save::new(
                    t,
                    self.tab_revision,
                    self.default_backup,
                    self.default_verify,
                )
            })
            .collect();
        let current = remaining.pop_front();
        self.output.saves.batch = Batch {
            current,
            remaining,
            ..Default::default()
        };
        self.discard_prompt = Some(which)
    }
    pub fn stop_batch(&mut self) {
        self.output.saves.batch = Default::default();
        if self.discard_prompt.take() == Some(Close::Exit) {
            self.clear_exit_report()
        }
    }
    pub fn next_file(&mut self, discard: bool) {
        let Some(which) = self.discard_prompt else {
            return;
        };
        let batch = &mut self.output.saves.batch;
        if discard && let Some(k) = batch.current {
            batch.discarded.push(k)
        }
        batch.current = batch.remaining.pop_front().map(|item| Save {
            // The previous save may have installed a new document. This
            // next close decision has not yet been presented.
            activation: self.tab_revision,
            ..item
        });
        batch.warning = None;
        batch.saving = false;
        let mut expected = batch
            .discarded
            .iter()
            .chain(batch.current.iter())
            .chain(batch.remaining.iter());
        if self
            .tabs
            .iter()
            .filter(|t| t.modified() && !matches!(which,Close::Page(id) if id!=t.id))
            .any(|t| !expected.next().is_some_and(|k| k.matches(t)))
            || expected.next().is_some()
        {
            self.save_stopped();
            return;
        }
        if batch.current.is_none() {
            self.discard_prompt = None;
            self.output.saves.batch = Default::default();
            self.remove_closed(which)
        }
    }
    pub fn retry_save(&mut self, ctx: &egui::Context) {
        if !self.large_available() {
            return;
        }
        let Some((k, report, retry, save_as)) =
            self.active_tab_mut().and_then(|t| t.pending_save.take())
        else {
            return;
        };
        if !self.tabs.iter().any(|t| k.matches(t) && t.editable()) {
            self.save_stopped();
            return;
        }
        self.launch_output(
            ctx,
            None,
            report.destination.clone(),
            false,
            None,
            move |_, _, _| {
                Ok(Done::Saved(Box::new(Saved {
                    save_as,
                    report,
                    handoff: Some(retry.recheck()),
                    frozen: false,
                    external: None,
                })))
            },
        );
        self.bind_save(k)
    }
    pub fn redirect_save(&mut self, id: u64, route: Route) {
        self.output.saves.route = Some(route);
        self.answer_output(id, false)
    }
}
impl Save {
    fn new(t: &Tab, activation: u64, backup: bool, verify: bool) -> Self {
        Self {
            id: t.id,
            core: t.core_id,
            version: t.version,
            activation,
            target: match t.format {
                Format::Binary => out::Target::Binary(None),
                Format::IntelHex => out::Target::IntelHex(None),
            },
            verify,
            draft: None,
            backup: backup && t.path.is_some(),
        }
    }
}
