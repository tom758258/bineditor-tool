use crate::common::Temp;
use bineditor_tool_core::{
    Document, History, OpenOptions,
    output::{Scope, Target},
    safe_output::*,
};
use std::{fs, path::Path};

pub(super) fn edit(p: &Path, b: u8) -> Document {
    let mut d = Document::open(p, OpenOptions::default()).unwrap();
    let id = d.id();
    History::default()
        .overwrite(&mut d, id, 0, 0, b, 0)
        .unwrap();
    d
}
pub(super) fn job(
    d: &Document,
    intent: Intent,
    target: Target,
    backup: bool,
    verify: bool,
) -> Request {
    let scope = if matches!(intent, Intent::Export(_)) {
        Scope::Selection(d.bounds())
    } else {
        Scope::Whole
    };
    Request::new(
        d.output_request(scope, target)
            .unwrap()
            .plan(&mut |_| false)
            .unwrap(),
        intent,
        Options { verify, backup },
    )
}
pub(super) fn save(d: &Document) -> Request {
    job(d, Intent::Save, Target::Binary(None), true, true)
}
pub(super) struct Watch<F>(pub(super) F);
impl<F: FnMut(Progress)> Observer for Watch<F> {
    fn confirm(&mut self, _: Question) -> bool {
        true
    }
    fn progress(&mut self, p: Progress) {
        (self.0)(p)
    }
}
pub(super) fn run(d: &Document, req: Request, watch: impl FnMut(Progress)) -> Report {
    let r = Session::default().write(d, req, &Reservations::default(), &mut Watch(watch));
    eprintln!(
        "main {:?}, backup {:?}, stage {:?}, error {:?}, native {:?}, cleanup {:?}, retained {:?}",
        r.state,
        r.backup.as_ref().map(|x| x.state),
        r.stage,
        r.problem,
        r.os_success,
        r.cleanup,
        r.retained
    );
    r
}
pub(super) fn ok(r: Report) {
    assert_eq!(r.state, State::Success, "{r:?}");
    assert!(r.published && r.cleanup.is_empty() && r.retained.is_empty())
}
pub(super) fn pair(t: &Temp, main: u8, bak: u8) {
    let a = fs::read(t.path("app.bin")).unwrap();
    let b = fs::read(t.path("app.bin.bak")).unwrap();
    eprintln!("main={a:?} backup={b:?}");
    assert_eq!(a, [main]);
    assert_eq!(b, [bak]);
    assert_eq!(fs::read(t.path("other")).unwrap(), b"S");
}
pub(super) fn setup() -> Temp {
    let t = Temp::new();
    t.write("other", b"S");
    let p = t.write("app.bin", b"A");
    let d = edit(&p, b'B');
    ok(run(&d, save(&d), |_| {}));
    pair(&t, b'B', b'A');
    t
}
