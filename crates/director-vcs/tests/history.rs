//! The version store end to end on real folders, with no Git anywhere.

use std::{path::Path, time::Duration};

use director_tools::Workspace;
use director_vcs::{Checkpoint, CheckpointKind, MergeOutcome, Strategy, Vcs, VcsError};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
    ws: Workspace,
    vcs: Vcs,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path().join("app");
    std::fs::create_dir_all(&root).expect("mkdir");
    let vcs = Vcs::init(&tmp.path().join("state/vcs")).expect("init");
    let ws = Workspace::new(&root).expect("ws");
    Fixture {
        root,
        ws,
        vcs,
        _tmp: tmp,
    }
}

fn cp(f: &Fixture, what: &str) -> director_vcs::ObjectId {
    f.vcs
        .checkpoint(&f.ws, Checkpoint::new(CheckpointKind::User, what))
        .expect("checkpoint")
        .id
}

#[test]
fn checkpoints_are_incremental_immutable_and_match_the_evidence_digest() {
    let f = fixture();
    assert!(matches!(
        Vcs::open(&f.root.join("nowhere")),
        Err(VcsError::NotInitialized)
    ));
    write(&f.root, "src/main.py", "print('hi')\n");
    write(&f.root, "README.md", "# app\n");
    write(&f.root, ".gitignore", "build/\n");
    write(&f.root, "build/out.bin", "ignored");
    let first = f
        .vcs
        .checkpoint(&f.ws, Checkpoint::new(CheckpointKind::User, "start"))
        .expect("first");
    assert!(first.created);
    let v1 = f.vcs.version(&first.id).expect("v1");
    assert_eq!(v1.kind, CheckpointKind::Baseline);
    assert!(v1.parents.is_empty());
    assert_eq!(v1.files, 3, "ignored build output is not versioned");
    // The version's digest is the one evidence is bound to.
    assert_eq!(v1.content_digest, director_tools::digest(&f.ws).root);

    // Nothing changed: no new version.
    let again = f
        .vcs
        .checkpoint(&f.ws, Checkpoint::new(CheckpointKind::User, "same"))
        .expect("again");
    assert!(!again.created);
    assert_eq!(again.id, first.id);

    let objects_before = f.vcs.store().list().expect("list").len();
    write(&f.root, "src/main.py", "print('hello')\n");
    let second = cp(&f, "edit");
    let v2 = f.vcs.version(&second).expect("v2");
    assert_eq!(v2.parents, vec![first.id]);
    // One blob, the src tree, the root tree and the version: README and
    // .gitignore were not stored again.
    assert_eq!(
        f.vcs.store().list().expect("list").len(),
        objects_before + 4
    );
    let c = f
        .vcs
        .diff(&f.ws, Some(&first.id.to_hex()), Some("HEAD"))
        .expect("diff");
    assert_eq!(c.modified, ["src/main.py"]);
    let d = f
        .vcs
        .file_diff(&f.ws, Some("HEAD~1"), Some("HEAD"), "src/main.py")
        .expect("file diff");
    assert!(
        d.contains("-print('hi')") && d.contains("+print('hello')"),
        "{d}"
    );
    assert_eq!(
        f.vcs.file_at("HEAD~1", "src/main.py").expect("preview"),
        b"print('hi')\n"
    );
    // Short ids resolve; the version object itself is untouched.
    assert_eq!(
        f.vcs.resolve(&first.id.to_hex()[..10]).expect("prefix"),
        first.id
    );
    assert_eq!(f.vcs.version(&first.id).expect("v1 again"), v1);
}

#[test]
fn changes_from_anyone_are_seen_and_restore_never_loses_work() {
    let f = fixture();
    write(&f.root, "a.txt", "one\n");
    write(&f.root, "docs/b.txt", "bee\n");
    let base = cp(&f, "base");

    // An editor saving through a temporary file, a shell command, a user
    // deleting a file: all show up, whoever made them.
    write(&f.root, "a.tmp", "two\n");
    std::fs::rename(f.root.join("a.tmp"), f.root.join("a.txt")).expect("editor save");
    write(&f.root, "new.txt", "from a shell\n");
    std::fs::remove_file(f.root.join("docs/b.txt")).expect("user delete");
    let s = f.vcs.status(&f.ws).expect("status");
    assert_eq!(
        (
            s.added.as_slice(),
            s.modified.as_slice(),
            s.removed.as_slice()
        ),
        (
            &["new.txt".to_owned()][..],
            &["a.txt".to_owned()][..],
            &["docs/b.txt".to_owned()][..]
        )
    );

    // The deleted file can be found and brought back on its own.
    let gone = f.vcs.deleted_files(&f.ws, 50).expect("deleted");
    assert_eq!(gone, vec![("docs/b.txt".to_owned(), base)]);
    let (recovery, restored) = f
        .vcs
        .restore(&f.ws, &base.to_hex(), &["docs/b.txt".into()], None)
        .expect("restore file");
    assert_eq!(read(&f.root, "docs/b.txt"), "bee\n");
    assert_eq!(read(&f.root, "a.txt"), "two\n", "other files untouched");
    // The unsaved state was kept first, and restoring made a new version.
    let rec = f.vcs.version(&recovery.expect("recovery")).expect("rec");
    assert_eq!(rec.kind, CheckpointKind::Recovery);
    let rv = f.vcs.version(&restored.id).expect("restored");
    assert_eq!(rv.kind, CheckpointKind::Restore);
    assert_eq!(rv.restored_from, Some(base));

    // Restore everything: the shell's file goes, history stays.
    write(&f.root, ".gitignore", "*.log\n");
    write(&f.root, "debug.log", "ignored, never touched");
    f.vcs
        .restore(&f.ws, &base.to_hex(), &[], None)
        .expect("restore all");
    assert!(!f.root.join("new.txt").exists());
    assert!(!f.root.join(".gitignore").exists());
    assert_eq!(read(&f.root, "a.txt"), "one\n");
    assert_eq!(read(&f.root, "debug.log"), "ignored, never touched");
    let history = f
        .vcs
        .history(f.vcs.head().expect("head").expect("some"), 100)
        .expect("log");
    assert!(
        history.len() >= 4,
        "no history was dropped: {}",
        history.len()
    );
    assert!(matches!(
        f.vcs.restore(&f.ws, "HEAD", &["nope.txt".into()], None),
        Err(VcsError::Unknown(_))
    ));
}

#[test]
fn branches_merge_cleanly_or_with_resolvable_conflicts() {
    let f = fixture();
    write(&f.root, "app.py", "a\nb\nc\nd\ne\nf\n");
    write(&f.root, "notes.txt", "notes\n");
    cp(&f, "base");
    f.vcs.create_branch("feature", None).expect("branch");
    assert!(matches!(
        f.vcs.create_branch("feature", None),
        Err(VcsError::BranchExists(_))
    ));
    assert!(matches!(
        f.vcs.create_branch("bad name", None),
        Err(VcsError::BadBranch(_))
    ));

    // main edits the top; feature edits the bottom and adds a file.
    write(&f.root, "app.py", "A\nb\nc\nd\ne\nf\n");
    cp(&f, "main edit");
    f.vcs.switch(&f.ws, "feature", None).expect("switch");
    assert_eq!(read(&f.root, "app.py"), "a\nb\nc\nd\ne\nf\n");
    write(&f.root, "app.py", "a\nb\nc\nd\ne\nF\n");
    write(&f.root, "extra.py", "x = 1\n");
    cp(&f, "feature edit");
    f.vcs.switch(&f.ws, "main", None).expect("back");
    assert!(!f.root.join("extra.py").exists());

    match f
        .vcs
        .merge(&f.ws, "feature", Strategy::Manual, None)
        .expect("merge")
    {
        MergeOutcome::Merged {
            version,
            auto_merged,
        } => {
            assert_eq!(auto_merged, ["app.py"]);
            assert_eq!(f.vcs.version(&version).expect("v").parents.len(), 2);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(read(&f.root, "app.py"), "A\nb\nc\nd\ne\nF\n");
    assert_eq!(read(&f.root, "extra.py"), "x = 1\n");
    assert!(matches!(
        f.vcs
            .merge(&f.ws, "feature", Strategy::Manual, None)
            .expect("again"),
        MergeOutcome::UpToDate
    ));

    // Now both change the same line.
    f.vcs.create_branch("other", None).expect("branch");
    write(&f.root, "notes.txt", "main's notes\n");
    cp(&f, "main notes");
    f.vcs.switch(&f.ws, "other", None).expect("switch");
    write(&f.root, "notes.txt", "other notes\n");
    cp(&f, "other notes");
    f.vcs.switch(&f.ws, "main", None).expect("main");
    let head_before = f.vcs.head().expect("head");
    match f
        .vcs
        .merge(&f.ws, "other", Strategy::Manual, None)
        .expect("merge")
    {
        MergeOutcome::Conflicts { conflicts, .. } => assert_eq!(conflicts, ["notes.txt"]),
        other => panic!("{other:?}"),
    }
    let text = read(&f.root, "notes.txt");
    assert!(
        text.contains("<<<<<<< main") && text.contains(">>>>>>> other"),
        "{text}"
    );
    assert!(matches!(
        f.vcs
            .checkpoint(&f.ws, Checkpoint::new(CheckpointKind::User, "x")),
        Err(VcsError::MergeInProgress)
    ));
    assert!(matches!(
        f.vcs.merge_continue(&f.ws, None),
        Err(VcsError::Unresolved(p)) if p == ["notes.txt"]
    ));
    // Abort puts things back; a second try is resolved by hand.
    f.vcs.merge_abort(&f.ws).expect("abort");
    assert_eq!(read(&f.root, "notes.txt"), "main's notes\n");
    assert_eq!(f.vcs.head().expect("head"), head_before);
    f.vcs
        .merge(&f.ws, "other", Strategy::Manual, None)
        .expect("merge again");
    write(&f.root, "notes.txt", "both notes\n");
    let merged = f.vcs.merge_continue(&f.ws, None).expect("continue");
    let mv = f.vcs.version(&merged).expect("merged");
    assert_eq!(mv.kind, CheckpointKind::Merge);
    assert_eq!(mv.parents.len(), 2);
    assert_eq!(
        f.vcs.file_at("HEAD", "notes.txt").expect("file"),
        b"both notes\n"
    );
}

#[test]
fn strategies_take_one_side_and_fast_forward_moves_the_branch() {
    let f = fixture();
    write(&f.root, "x.txt", "base\n");
    cp(&f, "base");
    f.vcs.create_branch("t", None).expect("branch");
    f.vcs.switch(&f.ws, "t", None).expect("switch");
    write(&f.root, "x.txt", "theirs\n");
    let t = cp(&f, "t");
    f.vcs.switch(&f.ws, "main", None).expect("main");
    assert!(matches!(
        f.vcs.merge(&f.ws, "t", Strategy::Manual, None).expect("ff"),
        MergeOutcome::FastForward { to } if to == t
    ));
    assert_eq!(read(&f.root, "x.txt"), "theirs\n");

    f.vcs.create_branch("u", None).expect("branch");
    write(&f.root, "x.txt", "ours\n");
    cp(&f, "ours");
    f.vcs.switch(&f.ws, "u", None).expect("u");
    write(&f.root, "x.txt", "u\n");
    cp(&f, "u");
    f.vcs.switch(&f.ws, "main", None).expect("main");
    f.vcs.merge(&f.ws, "u", Strategy::Ours, None).expect("ours");
    assert_eq!(read(&f.root, "x.txt"), "ours\n");
}

#[test]
fn labels_pins_gc_verify_and_bundles() {
    let f = fixture();
    write(&f.root, "a.txt", &"content\n".repeat(100));
    let base = cp(&f, "base");
    f.vcs.label("HEAD", "first-release").expect("label");
    assert_eq!(f.vcs.resolve("first-release").expect("by label"), base);

    // An experiment on a branch that is then deleted stays recoverable.
    f.vcs.create_branch("experiment", None).expect("branch");
    f.vcs.switch(&f.ws, "experiment", None).expect("switch");
    write(&f.root, "try.txt", "idea\n");
    let idea = cp(&f, "idea");
    f.vcs.switch(&f.ws, "main", None).expect("main");
    f.vcs.delete_branch("experiment").expect("delete");
    let orphans = f.vcs.unreachable().expect("unreachable");
    assert_eq!(
        orphans.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [idea]
    );

    // Within the retention period nothing goes.
    let r = f.vcs.gc(Duration::from_secs(86_400)).expect("gc");
    assert_eq!((r.dropped_versions, r.removed_objects), (0, 0));
    assert!(f.vcs.verify().expect("verify").corrupt.is_empty());

    // A bundle carries everything to a fresh store (another device).
    let bundle = f.root.parent().expect("p").join("history.dvb");
    let n = f.vcs.export(&bundle).expect("export");
    let (copy, m) =
        Vcs::import(&f.root.parent().expect("p").join("other/vcs"), &bundle).expect("import");
    assert_eq!(n, m);
    assert_eq!(copy.head().expect("head"), f.vcs.head().expect("head"));
    assert_eq!(copy.resolve("first-release").expect("label"), base);
    assert_eq!(copy.version(&idea).expect("orphan too").description, "idea");
    // A store with another key refuses it.
    let stranger = Vcs::init(&f.root.parent().expect("p").join("stranger")).expect("init");
    drop(stranger);
    assert!(matches!(
        Vcs::import(&f.root.parent().expect("p").join("stranger"), &bundle),
        Err(VcsError::KeyMismatch)
    ));

    // A version that claims another content's digest is refused on
    // import, so it can never borrow that content's verification.
    let mut forged = f.vcs.version(&idea).expect("idea");
    forged.content_digest = f.vcs.version(&base).expect("base").content_digest;
    let fake = f
        .vcs
        .store()
        .put(
            director_vcs::store::Kind::Version,
            &serde_json::to_vec(&forged).expect("json"),
        )
        .expect("put");
    f.vcs
        .create_branch("forged", Some(&fake.to_hex()))
        .expect("branch");
    let forged_bundle = f.root.parent().expect("p").join("forged.dvb");
    f.vcs.export(&forged_bundle).expect("export");
    let third = f.root.parent().expect("p").join("third/vcs");
    let err = Vcs::import(&third, &forged_bundle);
    assert!(matches!(err, Err(VcsError::Corrupt(_))), "{err:?}");
    // Trying again does not slip it through on the objects left behind.
    let again = Vcs::import(&third, &forged_bundle);
    assert!(matches!(again, Err(VcsError::Corrupt(_))), "{again:?}");
    f.vcs.delete_branch("forged").expect("delete");

    // Tampering is detected.
    let (victim, _) = f.vcs.store().list().expect("list")[0];
    let path = f
        .root
        .parent()
        .expect("p")
        .join("state/vcs/objects")
        .join(&victim.to_hex()[..2])
        .join(&victim.to_hex()[2..]);
    let mut bytes = std::fs::read(&path).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&path, bytes).expect("tamper");
    assert_eq!(f.vcs.verify().expect("verify").corrupt, [victim.to_hex()]);
}

#[cfg(unix)]
#[test]
fn restore_never_writes_through_a_symlink_out_of_the_project() {
    let f = fixture();
    let outside = f.root.parent().expect("p").join("outside");
    std::fs::create_dir_all(&outside).expect("mkdir");
    write(&f.root, "sub/file.txt", "inside\n");
    cp(&f, "base");
    // Someone replaces the folder with a link to elsewhere.
    std::fs::remove_dir_all(f.root.join("sub")).expect("rm");
    std::os::unix::fs::symlink(&outside, f.root.join("sub")).expect("link");
    let r = f.vcs.restore(&f.ws, "HEAD", &["sub/file.txt".into()], None);
    assert!(r.is_err(), "{r:?}");
    assert!(!outside.join("file.txt").exists());
}
