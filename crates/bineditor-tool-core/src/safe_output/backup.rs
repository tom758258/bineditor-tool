use super::*;
use recovery::{LIMIT, binding, log, suffix};

#[derive(Debug)]
pub struct Backup {
    pub path: PathBuf,
    pub identification: PathBuf,
    pub state: State,
    pub identified: bool,
    pub observed: Option<Version>,
    pub errors: Vec<Problem>,
}
fn marker(f: &Folder, s: &Stamp, v: &Version) -> Result<[u8; 32]> {
    // ReplaceFileW preserves the old creation time. Windows file IDs
    // already include a generation. On Unix also bind birth times.
    let h = binding(f);
    #[cfg(unix)]
    let h = h
        .chain_update(recovery::token(s)?)
        .chain_update(recovery::token(&v.stamp)?);
    Ok(h.chain_update(b"backup")
        .chain_update(s.id.bytes())
        .chain_update(v.id.bytes())
        .chain_update(v.length.to_le_bytes())
        .chain_update(v.digest)
        .finalize()
        .into())
}
pub(super) fn identified(f: &Folder, v: &Version) -> Result<Stamp> {
    let p = suffix(&f.target, ".bak.bineditor-id.tmp");
    let mut file = open(&p, false, true)?;
    let s = Stamp::read(&file)?;
    let mut data = [0; 32];
    file.read_exact(&mut data)?;
    if s.len != 32 || data != marker(f, &s, v)? {
        return Err(Problem::Changed);
    }
    exact(&p, Some(&s))?;
    Ok(s)
}

struct Piece {
    role: Role,
    path: PathBuf,
    stamp: Stamp,
    _pin: File,
}
impl Piece {
    fn actual(&self, f: &Folder) -> PathBuf {
        f.path.join(self.path.file_name().unwrap())
    }
    fn check(&self, ctx: &Context) -> Result<()> {
        ctx.fresh(&self.path, self.stamp.id)?;
        exact(&self.actual(&ctx.folder), Some(&self.stamp))
    }
}
#[derive(Default)]
struct Rotation {
    parts: Vec<Piece>,
    old: Vec<Version>,
    locks: Vec<File>,
    attempted: bool,
    moved: usize,
}
fn official(f: &Folder, i: usize) -> PathBuf {
    suffix(
        &f.target,
        if i == 0 {
            ".bak"
        } else {
            ".bak.bineditor-id.tmp"
        },
    )
}
impl Rotation {
    fn inspect(&mut self, session: &Session, ctx: &Context, w: &mut Work) -> Result<()> {
        let f = &ctx.folder;
        let mut versions = vec![];
        for i in 0..2 {
            let p = official(f, i);
            let name = f.native.with_file_name(p.file_name().unwrap());
            let s = stat(&p)?;
            session.available(ctx, &name, s.as_ref().map(|s| s.id))?;
            exact(&log(&p), None)?;
            if let Some(s) = s {
                writable(&p, &s)?;
                if i == 1 && s.len != 32 {
                    return Err(Problem::Changed);
                }
                let v = scan(&p, Stage::Backup, w)?.ok_or(Problem::Changed)?;
                if v.stamp != s {
                    return Err(Problem::Changed);
                }
                let handle = open(&p, false, false)?;
                if Stamp::read(&handle)? != s {
                    return Err(Problem::Changed);
                }
                #[cfg(unix)]
                handle.try_lock().map_err(io::Error::from)?;
                self.locks.push(handle);
                versions.push(v)
            }
        }
        if !versions.is_empty()
            && (versions.len() != 2 || identified(f, &versions[0])? != versions[1].stamp)
        {
            return Err(Problem::Changed);
        }
        self.old = versions;
        Ok(())
    }
    fn prepare(&mut self, ctx: &Context, j: &mut Journal, w: &mut Work) -> Result<()> {
        let f = &ctx.folder;
        let src = ctx.old.as_ref().unwrap();
        let mut input = open(&f.target, false, true)?;
        if Stamp::read(&input)? != src.stamp {
            return Err(Problem::Changed);
        }
        let mut next = None;
        for (i, role) in [Role::Backup, Role::Identification].into_iter().enumerate() {
            let name = j.name(role);
            let path = f.path.join(name.file_name().unwrap());
            let mode = if i == 0 {
                src.stamp.mode & self.old.first().map_or(0o777, |v| v.stamp.mode)
            } else {
                0o600
            };
            j.check(f)?;
            let mut file = os::create(&path, Some(mode))?;
            let stamp = Stamp::read(&file).inspect_err(|_| w.report.retained.push(name.clone()))?;
            let hold =
                pin(&path, stamp.id).inspect_err(|_| w.report.retained.push(name.clone()))?;
            self.parts.push(Piece {
                role,
                path: name,
                stamp: stamp.clone(),
                _pin: hold,
            });
            j.register(role, &stamp, None)?;
            let (length, digest) = if i == 0 {
                copy(&mut input, &mut file, src, w)?;
                (src.length, src.digest)
            } else {
                let data = marker(f, &stamp, next.as_ref().unwrap())?;
                file.write_all(&data)?;
                (32, Sha256::digest(data).into())
            };
            file.flush()?;
            os::protect(&file, mode)?;
            w.step(Stage::BackupSync, i as u64, 2)?;
            #[cfg(test)]
            if FAIL_SYNC.replace(false) {
                return Err(io::Error::other("backup sync").into());
            }
            file.sync_all()?;
            os::close(file)?;
            let v = scan(&path, Stage::Backup, w)?.ok_or(Problem::Changed)?;
            if v.id != stamp.id || v.length != length || v.digest != digest || v.stamp.links != 1 {
                return Err(Problem::Changed);
            }
            j.register(role, &v.stamp, Some(digest))?;
            self.parts[i].stamp = v.stamp.clone();
            next = Some(v)
        }
        drop(input);
        // Hard links retain both previous objects, without copying a second
        // generation. Neither name is retired until the main file is verified.
        for (i, v) in self.old.iter().enumerate() {
            let role = [Role::PreviousBackup, Role::PreviousIdentification][i];
            let name = j.name(role);
            let p = f.path.join(name.file_name().unwrap());
            let from = official(f, i);
            let hold = pin(&from, v.id)?;
            exact(&from, Some(&v.stamp))?;
            j.register(role, &v.stamp, Some(v.digest))?;
            fs::hard_link(&from, &p)?;
            let mut stamp = v.stamp.clone();
            stamp.links = 2;
            self.parts.push(Piece {
                role,
                path: name,
                stamp: stamp.clone(),
                _pin: hold,
            });
            let actual = stat(&p)?.ok_or(Problem::Changed)?;
            if !stamp.relocated(&actual) {
                return Err(Problem::Changed);
            }
            self.parts[2 + i].stamp = actual;
        }
        Ok(())
    }
    fn check(&self, ctx: &Context, j: &Journal) -> Result<()> {
        j.check(&ctx.folder)?;
        self.check_official(ctx)?;
        for part in &self.parts[self.moved..] {
            part.check(ctx)?
        }
        Ok(())
    }
    fn check_official(&self, ctx: &Context) -> Result<()> {
        let f = &ctx.folder;
        for i in 0..2 {
            let p = official(f, i);
            let stamp = if i < self.moved {
                Some(&self.parts[i].stamp)
            } else {
                self.parts.get(i + 2).map(|x| &x.stamp)
            };
            ctx.clear(
                &f.native.with_file_name(p.file_name().unwrap()),
                stamp.map(|s| s.id),
            )?;
            exact(&p, stamp)?;
            exact(&log(&p), None)?;
        }

        Ok(())
    }
    fn publish(&mut self, ctx: &Context, j: &Journal, w: &mut Work) -> Result<()> {
        let f = &ctx.folder;
        for i in 0..2 {
            self.check(ctx, j)?;
            let from = self.parts[i].actual(f);
            let to = official(f, i);
            self.attempted = true;
            os::publish(&from, &to, !self.old.is_empty())?;
            self.moved += 1;
            os::sync(&f.dir)?;
            exact(&from, None)?;
            let actual = stat(&to)?.ok_or(Problem::Changed)?;
            if !self.parts[i].stamp.relocated(&actual) {
                return Err(Problem::Changed);
            }
            self.parts[i].stamp = actual;
            if let Some(old) = self.parts.get_mut(i + 2) {
                let s = stat(&old.actual(f))?.ok_or(Problem::Changed)?;
                old.stamp.links = 1;
                if !old.stamp.relocated(&s) {
                    return Err(Problem::Changed);
                }
                old.stamp = s;
            }
            if i == 0 {
                w.step(Stage::BackupPublished, 1, 2)?
            }
        }
        let v = scan(&official(f, 0), Stage::Backup, w)?.ok_or(Problem::Changed)?;
        if v.stamp != self.parts[0].stamp
            || v.digest != ctx.old.as_ref().unwrap().digest
            || identified(f, &v)? != self.parts[1].stamp
        {
            return Err(Problem::Changed);
        }
        self.check(ctx, j)?;
        let b = w.report.backup.as_mut().unwrap();
        b.state = State::Success;
        b.observed = Some(v);
        b.identified = true;
        w.step(Stage::BackupVerified, 2, 2)
    }
    fn reconcile(&self, f: &Folder, b: &mut Backup) {
        let mut noop = ();
        let mut w = Work::new(&mut noop, Ticket::default(), f.native.clone());
        b.state = State::Unknown;
        b.identified = false;
        match scan(&official(f, 0), Stage::Reconcile, &mut w) {
            Ok(v) => {
                if let Some(v) = &v {
                    if v.id == self.parts[0].stamp.id {
                        b.state = State::PublishedWithIssue
                    } else if self
                        .old
                        .first()
                        .is_some_and(|x| x.id == v.id && x.digest == v.digest)
                    {
                        b.state = State::NotPublished
                    }
                    match identified(f, v) {
                        Ok(_) => b.identified = true,
                        Err(e) => b.errors.push(e),
                    }
                } else if self.old.is_empty() {
                    b.state = State::NotPublished
                }
                b.observed = v
            }
            Err(e) => b.errors.push(e),
        }
    }
    fn finish(&self, ctx: &Context, w: &mut Work, keep: bool) {
        for part in &self.parts[self.moved..] {
            if keep {
                w.report.retained.push(part.path.clone());
                continue;
            }
            let result = (|| {
                let f = &ctx.folder;
                f.check()?;
                let p = part.actual(f);
                let s = stat(&p)?.ok_or(Problem::Changed)?;
                if s.id != part.stamp.id {
                    return Err(Problem::Changed);
                }
                ctx.fresh(&part.path, s.id)?;
                if matches!(
                    part.role,
                    Role::PreviousBackup | Role::PreviousIdentification
                ) {
                    let i = usize::from(part.role == Role::PreviousIdentification);
                    if self.moved <= i {
                        exact(&official(f, i), Some(&s))?
                    }
                    if s != part.stamp {
                        return Err(Problem::Changed);
                    }
                } else if s.links != 1 {
                    return Err(Problem::Changed);
                }
                fs::remove_file(p)?;
                Ok(())
            })();
            if let Err(e) = result {
                w.report.cleanup.push((part.path.clone(), e));
                w.report.retained.push(part.path.clone())
            }
        }
    }
}
fn copy(input: &mut File, out: &mut File, src: &Version, w: &mut Work) -> Result<()> {
    let mut sink = MeasuredFile::new(out);
    let mut buf = [0; 65536];
    loop {
        w.step(Stage::Backup, sink.count, src.length)?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if n as u64 > src.length - sink.count {
            return Err(Problem::Changed);
        }
        sink.write_all(&buf[..n])?;
    }
    if sink.count != src.length
        || sink.hash.finalize()[..] != src.digest
        || Stamp::read(input)? != src.stamp
    {
        return Err(Problem::Changed);
    }
    Ok(())
}
// An explicit Save As to an auxiliary name must not bypass the
// transaction that owns that backup, even after a restart.
fn auxiliary(f: &Folder) -> Result<()> {
    if f.target
        .extension()
        .is_some_and(|x| os::same(x, OsStr::new("bak")))
    {
        let main = f.target.with_extension("");
        if stat(&log(&main))?.is_some() || stat(&suffix(&f.target, ".bineditor-id.tmp"))?.is_some()
        {
            return Err(Problem::Protected);
        }
    }
    Ok(())
}

impl Session {
    pub(super) fn available(
        &self,
        ctx: &Context,
        p: &Path,
        id: Option<FileIdentity>,
    ) -> Result<()> {
        if self.blocked(p, ctx.folder.id, id) {
            return Err(Problem::Frozen);
        }
        ctx.clear(p, id)
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn transaction(
        &mut self,
        ctx: &Context,
        previous: Option<File>,
        length: u64,
        backup: bool,
        w: &mut Work,
        generate: impl FnOnce(&mut Candidate, &mut Work) -> Result<Version>,
        check: impl Fn() -> Result<()>,
    ) -> Result<()> {
        let f = &ctx.folder;
        let path = log(&f.native);
        let name = f
            .native
            .file_name()
            .unwrap()
            .as_encoded_bytes()
            .to_ascii_lowercase();
        if name.ends_with(b".bineditor-id.tmp")
            || name.ends_with(b".bineditor-job.tmp")
            || name.starts_with(b".bineditor-") && name.ends_with(b".tmp")
        {
            return Err(Problem::Protected);
        }
        auxiliary(f)?;
        self.available(ctx, &path, None)?;
        if stat(&log(&f.target))?.is_some() {
            return Err(Problem::RecoveryRequired(path));
        }
        let mut rotation = Rotation::default();
        let mut sizes = vec![length, LIMIT];
        if backup {
            w.report.backup = Some(Backup {
                path: suffix(&f.native, ".bak"),
                identification: suffix(&f.native, ".bak.bineditor-id.tmp"),
                state: State::NotPublished,
                observed: None,
                identified: false,
                errors: vec![],
            });
            rotation.inspect(self, ctx, w)?;
            sizes.extend([ctx.old.as_ref().unwrap().length, 32]);
        }
        f.space(&sizes)?;
        w.step(Stage::Create, 0, 0)?;
        ctx.check()?;
        w.report.journal = Some(path);
        let mut j = Journal::begin(ctx)?;
        let mut candidate = None;
        let result = (|| {
            ctx.fresh(&j.path, j.stamp.id)?;
            for role in recovery::ROLES {
                let name = j.name(role);
                self.available(ctx, &name, None)?;
                exact(&f.path.join(name.file_name().unwrap()), None)?;
            }
            j.check(f)?;
            let c = candidate.insert(self.create(ctx, w, j.name(Role::Output))?);
            j.register(Role::Output, &Stamp::read(c.file.as_ref().unwrap())?, None)?;
            j.check(f)?;
            let v = generate(c, w)?;
            j.register(Role::Output, &v.stamp, Some(v.digest))?;
            if backup {
                rotation.prepare(ctx, &mut j, w)?
            }
            let validate = |w: &mut Work, ready: bool| -> Result<()> {
                if scan(&f.target, Stage::Target, w)? != ctx.old {
                    return Err(Problem::Changed);
                }
                if let Some((s, prior)) = &ctx.readonly
                    && scan(s.path(), Stage::Source, w)? != *prior
                {
                    return Err(Problem::Changed);
                }
                if ready {
                    w.step(Stage::Ready, v.length, v.length)?
                }
                ctx.check()?;
                c.check(ctx, &v)?;
                j.check(f)?;
                ctx.fresh(&j.path, j.stamp.id)?;
                auxiliary(f)?;
                check()
            };
            validate(w, true)?;
            if backup {
                rotation.check(ctx, &j)?;
                w.ticket.commit()?;
                rotation.publish(ctx, &j, w)?;
                validate(w, false)?;
                rotation.check(ctx, &j)?;
            }
            self.publish(ctx, c, v, previous, &mut j, w)?;
            if w.report.state == State::Success {
                w.step(Stage::Published, length, length)?;
                let final_check = (|| {
                    f.check()?;
                    exact(
                        &f.target,
                        w.report.observed.target.as_ref().map(|v| &v.stamp),
                    )?;
                    if backup {
                        rotation.check_official(ctx)?
                    }
                    Ok(())
                })();
                if let Err(e) = final_check {
                    w.report.state = State::PublishedWithIssue;
                    return Err(e);
                }
            }
            Ok(())
        })();
        let success = w.report.state == State::Success;
        let keep = !success
            && (rotation.attempted
                || matches!(
                    w.report.state,
                    State::OriginalDisplaced | State::PublishedWithIssue | State::Unknown
                ));
        if !success && rotation.attempted {
            let b = w.report.backup.as_mut().unwrap();
            let verified = b.state == State::Success;
            rotation.reconcile(f, b);
            if verified && b.identified && rotation.check(ctx, &j).is_ok() {
                b.state = State::Success
            }
        }
        if let Some(mut c) = candidate {
            if keep && w.report.state == State::NotPublished {
                w.report.retained.push(c.name);
                w.report.retained.extend(c.rescue);
            } else {
                c.finish(ctx, w)
            }
        }
        rotation.finish(ctx, w, keep);
        j.finish(ctx, w, keep);
        if success && !w.report.cleanup.is_empty() {
            w.report.state = State::SuccessWithWarning
        }
        result
    }
    pub(super) fn raw(
        &mut self,
        ctx: &Context,
        src: &Path,
        v: &Version,
        w: &mut Work,
        check: impl Fn() -> Result<()>,
    ) -> Result<()> {
        self.transaction(
            ctx,
            None,
            v.length,
            false,
            w,
            |c, w| {
                let mut input = open(src, false, true)?;
                if Stamp::read(&input)? != v.stamp {
                    return Err(Problem::Changed);
                }
                let out = c.file.as_mut().unwrap();
                copy(&mut input, out, v, w)?;
                out.flush()?;
                out.sync_all()?;
                os::close(c.file.take().unwrap())?;
                let new = scan(&c.path, Stage::Integrity, w)?.ok_or(Problem::Changed)?;
                if new.length != v.length || new.digest != v.digest {
                    return Err(Problem::Changed);
                }
                w.report.accepted = v.length;
                w.report.digest = Some(v.digest);
                Ok(new)
            },
            check,
        )
    }
}

#[cfg(test)]
thread_local! {static FAIL_SYNC:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
#[test]
fn backup_sync_failure_stops_before_publication() {
    use crate::{History, OpenOptions, test_support::Temp};
    let t = Temp::new();
    let p = t.write("app.bin", b"A");
    for byte in *b"BC" {
        let mut d = Document::open(&p, OpenOptions::default()).unwrap();
        let id = d.id();
        History::default()
            .overwrite(&mut d, id, 0, 0, byte, 0)
            .unwrap();
        let write = || {
            let plan = d
                .output_request(Scope::Whole, output::Target::Binary(None))
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            Session::default().write(
                &d,
                Request::new(
                    plan,
                    Intent::Save,
                    Options {
                        backup: true,
                        verify: false,
                    },
                ),
                &Reservations::default(),
                &mut (),
            )
        };
        FAIL_SYNC.set(true);
        let r = write();
        eprintln!(
            "injected sync: {:?} {:?} native={:?}",
            r.stage, r.problem, r.os_success
        );
        assert!(
            !FAIL_SYNC.get() && matches!(r.problem, Some(Problem::Io(_))) && r.os_success.is_none()
        );
        assert_eq!(fs::read(&p).unwrap(), [byte - 1]);
        assert_eq!(
            fs::read(t.path("app.bin.bak")).ok(),
            (byte == b'C').then(|| vec![b'A'])
        );
        assert_eq!(write().state, State::Success);
        assert_eq!(fs::read(t.path("app.bin.bak")).unwrap(), [byte - 1]);
    }
    assert!(capacity(&[1, 1, 1], 4096, 2).is_err());
    assert!(capacity(&[u64::MAX, 1], 1, u64::MAX).is_err());
}
