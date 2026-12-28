//! Two devices share one project through storage the user owns (spec §75,
//! §76; exit tests §150, §152, §153, §154).

use std::{path::Path, sync::Arc, time::Duration};

use chrono::Utc;
use octopus_cloud::{
    Cloud, CloudError, Etag, Fence, FolderStore, Job, JobResult, ObjectStore, Put, Queued,
    StoreError, new_id,
};
use octopus_contracts::{EventId, EventKind, GoalContract, MemoryCategory, RunId, TaskId};
use octopus_core::{
    Journal,
    memory::{MemoryStore, NewMemory},
    versions::{Options, checkpoint, vcs_dir},
};
use octopus_vcs::{CheckpointKind, Strategy, Vcs};

struct Device {
    repo: std::path::PathBuf,
    state: std::path::PathBuf,
    vcs: Vcs,
    cloud: Cloud,
}

impl Device {
    async fn save(&self, what: &str) -> octopus_vcs::ObjectId {
        checkpoint(
            &self.vcs,
            &self.repo,
            &self.state,
            Options::new(CheckpointKind::User, what),
        )
        .await
        .expect("checkpoint")
        .id
    }
}

fn device(
    root: &Path,
    name: &str,
    store: &Arc<dyn ObjectStore>,
    identity: Option<(&str, &str)>,
) -> Device {
    let repo = root.join(name).join("repo");
    let state = root.join(name).join("state");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::create_dir_all(&state).expect("state");
    let vcs = match identity {
        None => Vcs::init(&vcs_dir(&state)).expect("init"),
        Some((id, key)) => Vcs::join(&vcs_dir(&state), id, key).expect("join"),
    };
    let cloud = Cloud::new(Arc::clone(store), &vcs, name).expect("cloud");
    Device {
        repo,
        state,
        vcs,
        cloud,
    }
}

async fn record_task(state: &Path, objective: &str) -> TaskId {
    let j = Journal::open(&state.join("octopus.db"))
        .await
        .expect("journal");
    let (task, run) = (TaskId::new(), RunId::new());
    j.begin_run(run, task, "scripted", Utc::now())
        .await
        .expect("run");
    j.append(&octopus_contracts::Event {
        id: EventId::new(),
        task_id: task,
        run_id: run,
        seq: 1,
        at: Utc::now(),
        kind: EventKind::TaskCreated {
            goal: GoalContract::from_objective(objective, vec![]),
        },
    })
    .await
    .expect("append");
    j.close().await;
    task
}

async fn task_known(state: &Path, task: TaskId) -> bool {
    let j = Journal::open(&state.join("octopus.db"))
        .await
        .expect("journal");
    let s = j.task_state(task).await.expect("state");
    j.close().await;
    s.is_some()
}

#[tokio::test]
async fn work_continues_on_another_device_and_comes_back() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));

    // Laptop: a project with files, a conversation and a memory.
    let laptop = device(tmp.path(), "laptop", &store, None);
    std::fs::write(laptop.repo.join("main.rs"), "fn main() {}\n").expect("write");
    std::fs::write(laptop.repo.join("notes.md"), "one\ntwo\nthree\n").expect("write");
    let local_task = record_task(&laptop.state, "start locally").await;
    let mem = MemoryStore::open(&laptop.state.join("memory.db"))
        .await
        .expect("memory");
    mem.add(NewMemory::from_user(
        MemoryCategory::Preference,
        "Use tabs in Makefiles",
    ))
    .await
    .expect("add");
    mem.close().await;
    let v1 = laptop.save("before leaving").await;

    let plan = laptop
        .cloud
        .plan_push(&laptop.vcs, &v1)
        .await
        .expect("plan");
    assert!(plan.objects_missing > 0 && plan.versions_missing == 1);
    let pushed = laptop
        .cloud
        .push(&laptop.vcs, &v1, &[], None)
        .await
        .expect("push");
    assert_eq!(pushed.head_seq, 1);
    // Storage holds only ciphertext.
    for key in store.list("").await.expect("list") {
        let (bytes, _) = store.get(&key).await.expect("get").expect("value");
        assert!(!bytes.windows(9).any(|w| w == b"fn main()"), "{key}");
        assert!(!bytes.windows(4).any(|w| w == b"tabs"), "{key}");
    }
    // A second push of the same version sends nothing.
    let again = laptop
        .cloud
        .push(&laptop.vcs, &v1, &[], None)
        .await
        .expect("again");
    assert!(again.up_to_date && again.uploaded == 0);

    // The laptop goes away; remote compute joins with the project identity.
    let (id, key) = laptop.vcs.identity().expect("identity");
    let remote = device(tmp.path(), "remote", &store, Some((&id, &key)));
    let first = remote
        .cloud
        .catch_up(&remote.vcs, &remote.repo, &remote.state, Strategy::Manual)
        .await
        .expect("remote catch up");
    assert!(first.started);
    assert_eq!(
        std::fs::read_to_string(remote.repo.join("main.rs")).expect("read"),
        "fn main() {}\n"
    );
    assert!(task_known(&remote.state, local_task).await);
    let rm = MemoryStore::open(&remote.state.join("memory.db"))
        .await
        .expect("remote memory");
    assert_eq!(rm.search("Makefiles", 5).await.expect("search").len(), 1);
    rm.close().await;

    // Remote work: a file change, a new conversation, a cloud version.
    std::fs::write(remote.repo.join("notes.md"), "one\nTWO\nthree\n").expect("write");
    let remote_task = record_task(&remote.state, "continued from phone").await;
    let v2 = remote.save("remote work").await;
    remote
        .cloud
        .push(&remote.vcs, &v2, &[], None)
        .await
        .expect("remote push");

    // Meanwhile the laptop has a compatible local change that was never
    // pushed: it cannot overwrite the cloud head.
    std::fs::write(laptop.repo.join("main.rs"), "fn main() { run() }\n").expect("write");
    let local_v = laptop.save("offline edit").await;
    assert!(matches!(
        laptop.cloud.push(&laptop.vcs, &local_v, &[], None).await,
        Err(CloudError::Behind { .. })
    ));

    // Catch Up into the original folder: both sides' work is there.
    let back = laptop
        .cloud
        .catch_up(&laptop.vcs, &laptop.repo, &laptop.state, Strategy::Manual)
        .await
        .expect("catch up");
    assert!(!back.up_to_date && back.fetched > 0);
    assert_eq!(back.state.events_added, 1, "{back:?}");
    assert_eq!(
        std::fs::read_to_string(laptop.repo.join("notes.md")).expect("read"),
        "one\nTWO\nthree\n"
    );
    assert_eq!(
        std::fs::read_to_string(laptop.repo.join("main.rs")).expect("read"),
        "fn main() { run() }\n"
    );
    assert!(task_known(&laptop.state, local_task).await);
    assert!(task_known(&laptop.state, remote_task).await);

    // Now the laptop is ahead of the cloud and may push again.
    let merged = laptop.vcs.head().expect("head").expect("some");
    laptop
        .cloud
        .push(&laptop.vcs, &merged, &[], None)
        .await
        .expect("push after catch up");
    let caught = remote
        .cloud
        .catch_up(&remote.vcs, &remote.repo, &remote.state, Strategy::Manual)
        .await
        .expect("remote catches up");
    assert!(!caught.up_to_date);
    assert_eq!(
        std::fs::read_to_string(remote.repo.join("main.rs")).expect("read"),
        "fn main() { run() }\n"
    );
}

#[tokio::test]
async fn conflicting_lines_are_kept_not_overwritten() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    std::fs::write(a.repo.join("x.txt"), "base\n").expect("write");
    let v = a.save("base").await;
    a.cloud.push(&a.vcs, &v, &[], None).await.expect("push");
    let (id, key) = a.vcs.identity().expect("identity");
    let b = device(tmp.path(), "b", &store, Some((&id, &key)));
    b.cloud
        .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
        .await
        .expect("join");

    std::fs::write(b.repo.join("x.txt"), "theirs\n").expect("write");
    let vb = b.save("b").await;
    b.cloud.push(&b.vcs, &vb, &[], None).await.expect("push b");
    // Unsaved local edit on the same line.
    std::fs::write(a.repo.join("x.txt"), "ours\n").expect("write");
    let out = a
        .cloud
        .catch_up(&a.vcs, &a.repo, &a.state, Strategy::Manual)
        .await
        .expect("catch up");
    let text = std::fs::read_to_string(a.repo.join("x.txt")).expect("read");
    assert!(text.contains("ours") && text.contains("theirs"), "{text}");
    assert!(out.outcome.is_some());
    // The local edit is also kept as a recovery version.
    let versions = a.vcs.all_versions().expect("versions");
    assert!(versions.iter().any(|id| {
        a.vcs
            .version(id)
            .is_ok_and(|v| v.description.contains("before Catch Up"))
    }));
}

#[tokio::test]
async fn interrupted_download_resumes_without_a_broken_version() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    for i in 0..20 {
        std::fs::write(a.repo.join(format!("f{i}.txt")), format!("file {i}\n")).expect("write");
    }
    let v = a.save("many files").await;
    a.cloud.push(&a.vcs, &v, &[], None).await.expect("push");

    // Hide one object, as if the transfer dropped half way.
    let objects = store
        .list(&format!("p/{}/o/", a.cloud.project()))
        .await
        .expect("list");
    let victim = objects
        .iter()
        .find(|k| !k.ends_with(&v.to_hex()))
        .expect("an object")
        .clone();
    let (saved, _) = store.get(&victim).await.expect("get").expect("value");
    store.delete(&victim).await.expect("delete");

    let (id, key) = a.vcs.identity().expect("identity");
    let b = device(tmp.path(), "b", &store, Some((&id, &key)));
    let err = b
        .cloud
        .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
        .await
        .expect_err("incomplete");
    assert!(matches!(err, CloudError::MissingRemote(_)), "{err}");
    assert!(!b.vcs.knows_version(&v).expect("knows"));
    assert!(b.vcs.head().expect("head").is_none());

    // A tampered object is refused, not stored.
    let mut bad = saved.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    store
        .put(&victim, bad, octopus_cloud::Put::Any)
        .await
        .expect("put bad");
    assert!(
        b.cloud
            .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
            .await
            .is_err()
    );
    assert!(b.vcs.head().expect("head").is_none());

    // Restored: the retry fetches only what is still missing.
    store
        .put(&victim, saved, octopus_cloud::Put::Any)
        .await
        .expect("restore");
    let done = b
        .cloud
        .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
        .await
        .expect("resumed");
    assert!(done.started);
    assert!(
        done.fetched < objects.len(),
        "{} of {}",
        done.fetched,
        objects.len()
    );
    assert_eq!(b.vcs.head().expect("head"), Some(v));
    assert_eq!(
        std::fs::read_to_string(b.repo.join("f7.txt")).expect("read"),
        "file 7\n"
    );
}

/// Storage whose connection drops after a number of writes.
struct Dropping {
    inner: Arc<dyn ObjectStore>,
    left: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl ObjectStore for Dropping {
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Etag)>, StoreError> {
        self.inner.get(key).await
    }
    async fn put(&self, key: &str, body: Vec<u8>, cond: Put) -> Result<Etag, StoreError> {
        use std::sync::atomic::Ordering::SeqCst;
        let more = self
            .left
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok();
        if !more {
            return Err(StoreError::Io("connection lost".into()));
        }
        self.inner.put(key, body, cond).await
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        self.inner.list(prefix).await
    }
    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.inner.delete(key).await
    }
    fn describe(&self) -> String {
        self.inner.describe()
    }
}

/// §153 for uploads, cut at every write: until the last one lands, the
/// cloud still holds the previous version whole, for every device. A push
/// after the cut sends only what is missing.
#[tokio::test]
async fn an_interrupted_upload_publishes_nothing_and_resumes() {
    let mut cuts = 0;
    for cut in 0.. {
        let tmp = tempfile::tempdir().expect("tmp");
        let store: Arc<dyn ObjectStore> =
            Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
        let a = device(tmp.path(), "a", &store, None);
        std::fs::write(a.repo.join("old.txt"), "old\n").expect("write");
        let first = a.save("first").await;
        a.cloud.push(&a.vcs, &first, &[], None).await.expect("push");
        for i in 0..4 {
            std::fs::write(a.repo.join(format!("new{i}.txt")), format!("{i}\n")).expect("write");
        }
        let second = a.save("second").await;
        let before = objects(&store).await;

        let line: Arc<dyn ObjectStore> = Arc::new(Dropping {
            inner: store.clone(),
            left: cut.into(),
        });
        let flaky = Cloud::new(line, &a.vcs, "a").expect("cloud");
        if flaky.push(&a.vcs, &second, &[], None).await.is_ok() {
            // Every write was let through: all cuts were tried.
            break;
        }
        cuts += 1;
        let sent = objects(&store).await - before;

        let (head, _) = a.cloud.head().await.expect("head").expect("a head");
        assert_eq!(head.version, Some(first.to_hex()), "cut at {cut}");
        let (id, key) = a.vcs.identity().expect("identity");
        let b = device(tmp.path(), "b", &store, Some((&id, &key)));
        b.cloud
            .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
            .await
            .expect("the previous version is whole");
        assert_eq!(b.vcs.head().expect("head"), Some(first));
        assert!(!b.repo.join("new0.txt").exists());

        let r = a
            .cloud
            .push(&a.vcs, &second, &[], None)
            .await
            .expect("resumed");
        let total = objects(&store).await - before;
        assert_eq!(r.uploaded, total - sent, "only what was missing, cut {cut}");
        b.cloud
            .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
            .await
            .expect("catch up");
        assert_eq!(
            std::fs::read_to_string(b.repo.join("new3.txt")).expect("read"),
            "3\n"
        );
    }
    assert!(cuts > 5, "only {cuts} cuts");
}

#[tokio::test]
async fn secrets_stay_home_unless_named() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    std::fs::write(a.repo.join("app.rs"), "x").expect("write");
    std::fs::write(a.repo.join(".env"), "TOKEN=1").expect("write");
    let v = a.save("with env").await;
    let plan = a.cloud.plan_push(&a.vcs, &v).await.expect("plan");
    assert_eq!(plan.secrets, [".env"]);
    match a.cloud.push(&a.vcs, &v, &[], None).await {
        Err(CloudError::Secrets { files, earlier }) => {
            assert_eq!(files, [".env"]);
            assert!(earlier.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert!(a.cloud.head().await.expect("head").is_none());
    a.cloud
        .push(&a.vcs, &v, &[".env".to_owned()], None)
        .await
        .expect("named");
}

#[tokio::test]
async fn jobs_run_once_and_stale_workers_are_fenced() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let phone = device(tmp.path(), "phone", &store, None);
    std::fs::write(phone.repo.join("a.txt"), "a").expect("write");
    let v = phone.save("base").await;
    phone
        .cloud
        .push(&phone.vcs, &v, &[], None)
        .await
        .expect("push");
    let (id, key) = phone.vcs.identity().expect("identity");

    // The phone reconnects and sends the same job twice.
    let job = Job {
        id: new_id().expect("id"),
        objective: "add a test".into(),
        checks: vec![],
        model: None,
        created_by: "phone".into(),
        created_at: Utc::now(),
    };
    assert_eq!(phone.cloud.queue(&job).await.expect("q"), Queued::Created);
    assert_eq!(
        phone.cloud.queue(&job).await.expect("q2"),
        Queued::AlreadyQueued
    );
    let msg = new_id().expect("msg");
    phone
        .cloud
        .message(&job.id, &msg, "use pytest")
        .await
        .expect("m");
    phone
        .cloud
        .message(&job.id, &msg, "use pytest")
        .await
        .expect("m2");
    assert_eq!(
        phone.cloud.job_ids().await.expect("ids"),
        std::slice::from_ref(&job.id)
    );
    assert_eq!(phone.cloud.messages(&job.id).await.expect("msgs").len(), 1);

    // Worker one has the lease; worker two must wait.
    let w1 = device(tmp.path(), "w1", &store, Some((&id, &key)));
    let w2 = device(tmp.path(), "w2", &store, Some((&id, &key)));
    let first = w1
        .cloud
        .acquire(&job.id, "w1")
        .await
        .expect("acquire")
        .expect("lease");
    assert_eq!(first.token, 1);
    assert!(
        w2.cloud
            .acquire(&job.id, "w2")
            .await
            .expect("busy")
            .is_none()
    );

    // Worker one stalls past its lease; worker two takes over. Only this
    // lease is short: how long the steps before take is the computer's.
    let l1 = w1
        .cloud
        .acquire_for(&job.id, "w1", Duration::from_millis(1))
        .await
        .expect("acquire again")
        .expect("short lease");
    assert_eq!(l1.token, 2);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let l2 = w2
        .cloud
        .acquire(&job.id, "w2")
        .await
        .expect("take over")
        .expect("lease");
    assert_eq!(l2.token, 3);

    // Worker one wakes: it can neither renew, publish, nor finish.
    assert!(matches!(
        w1.cloud.renew(&job.id, &l1).await,
        Err(CloudError::Fenced { .. })
    ));
    for d in [&w1, &w2] {
        d.cloud
            .catch_up(&d.vcs, &d.repo, &d.state, Strategy::Manual)
            .await
            .expect("catch up");
    }
    std::fs::write(w1.repo.join("stale.txt"), "late").expect("write");
    let stale = w1.save("stale").await;
    assert!(matches!(
        w1.cloud
            .push(
                &w1.vcs,
                &stale,
                &[],
                Some(Fence {
                    job: &job.id,
                    token: l1.token
                })
            )
            .await,
        Err(CloudError::Fenced { .. })
    ));
    let result = |l: &octopus_cloud::Lease| JobResult {
        holder: l.holder.clone(),
        token: l.token,
        state: "done".into(),
        summary: "added".into(),
        version: None,
        finished_at: Utc::now(),
        cost_usd: Some(0.0),
    };
    assert!(matches!(
        w1.cloud.complete(&job.id, &l1, &result(&l1)).await,
        Err(CloudError::Fenced { .. })
    ));

    // Worker two publishes and finishes, once.
    std::fs::write(w2.repo.join("test.py"), "def test(): pass\n").expect("write");
    let good = w2.save("job work").await;
    w2.cloud
        .push(
            &w2.vcs,
            &good,
            &[],
            Some(Fence {
                job: &job.id,
                token: l2.token,
            }),
        )
        .await
        .expect("publish");
    let l2 = w2.cloud.renew(&job.id, &l2).await.expect("renew");
    w2.cloud
        .complete(&job.id, &l2, &result(&l2))
        .await
        .expect("complete");
    assert!(w2.cloud.complete(&job.id, &l2, &result(&l2)).await.is_err());
    let view = phone.cloud.job(&job.id).await.expect("view").expect("job");
    assert_eq!(view.result.expect("result").holder, "w2");
    // A finished job is not leased again.
    assert!(
        w1.cloud
            .acquire(&job.id, "w1")
            .await
            .expect("done")
            .is_none()
    );
}

#[tokio::test]
async fn an_old_head_served_again_is_noticed() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    let cloud = Cloud::new(Arc::clone(&store), &a.vcs, "a")
        .expect("cloud")
        .remembering(a.state.join("cloud/seen"));
    std::fs::write(a.repo.join("x.txt"), "1").expect("write");
    let v1 = a.save("one").await;
    cloud.push(&a.vcs, &v1, &[], None).await.expect("push 1");
    let head_key = format!("p/{}/head", cloud.project());
    let (old, _) = store.get(&head_key).await.expect("get").expect("head");
    std::fs::write(a.repo.join("x.txt"), "2").expect("write");
    let v2 = a.save("two").await;
    cloud.push(&a.vcs, &v2, &[], None).await.expect("push 2");

    // Storage puts back the head it had before.
    store
        .put(&head_key, old, octopus_cloud::Put::Any)
        .await
        .expect("roll back");
    assert!(matches!(
        cloud.head().await,
        Err(CloudError::Rollback { served: 1, seen: 2 })
    ));
    std::fs::write(a.repo.join("x.txt"), "3").expect("write");
    let v3 = a.save("three").await;
    assert!(matches!(
        cloud.push(&a.vcs, &v3, &[], None).await,
        Err(CloudError::Rollback { .. })
    ));
    // A head that vanished altogether is noticed too.
    store.delete(&head_key).await.expect("delete");
    assert!(matches!(
        cloud.head().await,
        Err(CloudError::Rollback { .. })
    ));
}

#[tokio::test]
async fn a_different_head_at_the_same_position_is_noticed() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let fork: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("fork")).expect("fork"));
    let a = device(tmp.path(), "a", &store, None);
    let (id, key) = a.vcs.identity().expect("identity");
    let cloud = Cloud::new(Arc::clone(&store), &a.vcs, "a")
        .expect("cloud")
        .remembering(a.state.join("cloud/seen"));
    std::fs::write(a.repo.join("x.txt"), "1").expect("write");
    let v1 = a.save("one").await;
    cloud.push(&a.vcs, &v1, &[], None).await.expect("push");

    // Storage keeps a second history for the same project and shows it
    // to this device at the same position.
    let b = device(tmp.path(), "b", &fork, Some((&id, &key)));
    std::fs::write(b.repo.join("y.txt"), "other").expect("write");
    let vb = b.save("other").await;
    b.cloud
        .push(&b.vcs, &vb, &[], None)
        .await
        .expect("push fork");
    let head_key = format!("p/{id}/head");
    let (forged, _) = fork.get(&head_key).await.expect("get").expect("head");
    store
        .put(&head_key, forged, octopus_cloud::Put::Any)
        .await
        .expect("swap");
    assert!(matches!(
        cloud.head().await,
        Err(CloudError::Rollback { served: 1, seen: 1 })
    ));
}

/// Deleting a secret does not take it out of earlier versions, which are
/// uploaded with the newest one and which every joined device can read.
#[tokio::test]
async fn a_secret_in_an_earlier_version_stays_home() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    std::fs::write(a.repo.join("main.rs"), "1").expect("write");
    let first = a.save("first").await;
    a.cloud.push(&a.vcs, &first, &[], None).await.expect("push");
    std::fs::write(a.repo.join(".env"), "KEY=one").expect("write");
    let held = a.save("holds a secret").await;
    let secret = a.vcs.files(&held).expect("files")[".env"].id;
    std::fs::remove_file(a.repo.join(".env")).expect("remove");
    let clean = a.save("gone again").await;

    let before = store.list("").await.expect("list");
    match a.cloud.push(&a.vcs, &clean, &[], None).await {
        Err(CloudError::Secrets { files, earlier }) => {
            assert!(files.is_empty());
            assert_eq!(earlier, [format!(".env@{}", secret.short())]);
        }
        other => panic!("{other:?}"),
    }
    let plan = a.cloud.plan_push(&a.vcs, &clean).await.expect("plan");
    assert_eq!(plan.secrets_earlier.len(), 1);
    assert_eq!(store.list("").await.expect("list"), before, "nothing went");

    // Without the versions in between, everything but the secret arrives.
    let (one, kept) = a.vcs.squash(Some(first), "now".into()).expect("squash");
    a.cloud.push(&a.vcs, &one, &[], None).await.expect("push");
    let (id, key) = a.vcs.identity().expect("identity");
    let b = device(tmp.path(), "b", &store, Some((&id, &key)));
    b.cloud
        .catch_up(&b.vcs, &b.repo, &b.state, Strategy::Manual)
        .await
        .expect("catch up");
    assert_eq!(b.vcs.head().expect("head"), Some(one));
    assert!(
        b.vcs.store().raw(&secret).is_err(),
        "the secret is not there"
    );
    assert!(
        b.vcs.knows_version(&first).expect("knows"),
        "history before is"
    );
    // Here the versions are still whole.
    assert_eq!(a.vcs.resolve(&kept).expect("branch"), clean);
    assert!(a.vcs.store().raw(&secret).is_ok());
}

/// Allowing a file is asked once for each content of it, so later pushes
/// and runtimes, which have nobody to ask, are not stopped by it.
#[tokio::test]
async fn an_allowed_secret_is_asked_about_again_only_when_it_changes() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    std::fs::write(a.repo.join(".env"), "KEY=test").expect("write");
    let v = a.save("with it").await;
    a.cloud
        .push(&a.vcs, &v, &[".env".into()], None)
        .await
        .expect("allowed");
    std::fs::write(a.repo.join("main.rs"), "2").expect("write");
    let v = a.save("more work").await;
    a.cloud
        .push(&a.vcs, &v, &[], None)
        .await
        .expect("no new secret");
    std::fs::write(a.repo.join(".env"), "KEY=live").expect("write");
    let v = a.save("another key").await;
    assert!(matches!(
        a.cloud.push(&a.vcs, &v, &[], None).await,
        Err(CloudError::Secrets { .. })
    ));
}

/// Allowing a harmless file does not allow the key it held in an earlier
/// version, though both have the same name.
#[tokio::test]
async fn allowing_a_file_does_not_allow_what_it_held_before() {
    let tmp = tempfile::tempdir().expect("tmp");
    let store: Arc<dyn ObjectStore> =
        Arc::new(FolderStore::new(tmp.path().join("bucket")).expect("store"));
    let a = device(tmp.path(), "a", &store, None);
    let mut held = Vec::new();
    for key in ["KEY=live-1", "KEY=live-2", "KEY=test"] {
        std::fs::write(a.repo.join(".env"), key).expect("write");
        let v = a.save(key).await;
        held.push((v, a.vcs.files(&v).expect("files")[".env"].id));
    }
    let now = held[2].0;
    let name = |i: usize| format!(".env@{}", held[i].1.short());
    let mut both = [name(0), name(1)];
    both.sort();

    // The name alone, and the name with one of the two, are not enough.
    for allow in [vec![".env".to_owned()], vec![".env".into(), name(0)]] {
        match a.cloud.push(&a.vcs, &now, &allow, None).await {
            Err(CloudError::Secrets { files, earlier }) => {
                assert!(files.is_empty());
                assert!(earlier.contains(&name(1)), "{earlier:?}");
                assert_eq!(earlier.contains(&name(0)), allow.len() == 1);
            }
            other => panic!("{other:?}"),
        }
    }
    // Naming what it held does not allow what it holds.
    match a.cloud.push(&a.vcs, &now, &both, None).await {
        Err(CloudError::Secrets { files, earlier }) => {
            assert_eq!(files, [".env"]);
            assert!(earlier.is_empty());
        }
        other => panic!("{other:?}"),
    }
    let all = [".env".to_owned(), name(0), name(1)];
    a.cloud
        .push(&a.vcs, &now, &all, None)
        .await
        .expect("each was allowed");
}

/// Version objects in the store: what a resumed upload counts. What a
/// phone reads (ADR-042) is written besides them.
async fn objects(store: &Arc<dyn ObjectStore>) -> usize {
    store
        .list("")
        .await
        .expect("list")
        .iter()
        .filter(|k| k.contains("/o/"))
        .count()
}
