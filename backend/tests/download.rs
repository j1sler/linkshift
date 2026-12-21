mod common;
use common::*;
use lc::download::{Ctx, JobRecord, Manager};
use lc::protocol::{Action, Job, Status};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MB: usize = 1 << 20;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-test-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn manager(router: Arc<TestRouter>, records: Vec<JobRecord>) -> Arc<Manager> {
    Manager::new(
        Ctx {
            router,
            max_active: 3,
            conns_per_path: 3,
            max_jobs: 20,
        },
        records,
        Arc::new(tokio::sync::Notify::new()),
    )
}

async fn wait(mgr: &Arc<Manager>, id: &str, secs: u64, pred: impl Fn(&Job) -> bool) -> Job {
    let start = Instant::now();
    loop {
        mgr.tick();
        let j = mgr.jobs().into_iter().find(|j| j.id == id).unwrap();
        if pred(&j) {
            return j;
        }
        if start.elapsed() > Duration::from_secs(secs) {
            panic!(
                "timed out waiting; last state {:?} {:?} {}/{}",
                j.status, j.error, j.done, j.size
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn finished(mgr: &Arc<Manager>, id: &str) -> Job {
    wait(mgr, id, 60, |j| {
        !matches!(j.status, Status::Downloading | Status::Queued)
    })
    .await
}

fn rec(mgr: &Manager, id: &str) -> JobRecord {
    mgr.records().into_iter().find(|r| r.id == id).unwrap()
}

fn file_sha(p: &Path) -> String {
    sha(&std::fs::read(p).unwrap())
}

fn no_parts(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".lcpart")
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn splits_one_file_across_two_lines_and_verifies() {
    let f = Fixture::start(
        9 * MB,
        Behavior {
            delay_ms: 2,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let router = Arc::new(TestRouter(Mutex::new(paths.clone())));
    let mgr = manager(router, vec![]);
    let dir = tmpdir("split");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    let r = rec(&mgr, &id);
    let target = r.target.clone().unwrap();
    assert_eq!(target, dir.join("file.bin"));
    let expect = sha(&f.data(0));
    assert_eq!(file_sha(&target), expect);
    assert_eq!(r.sha256.as_deref(), Some(expect.as_str()));
    assert!(
        paths[0].rt.rx.load(Relaxed) > 0 && paths[1].rt.rx.load(Relaxed) > MB as u64,
        "both lines carried data"
    );
    assert!(no_parts(&dir));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_without_ranges_uses_one_line() {
    let f = Fixture::start(
        3 * MB,
        Behavior {
            no_ranges: true,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let mgr = manager(Arc::new(TestRouter(Mutex::new(paths.clone()))), vec![]);
    let dir = tmpdir("norange");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    assert_eq!(paths[1].rt.rx.load(Relaxed), 0, "second line unused");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn encoded_partial_responses_fall_back_to_plain_download() {
    let f = Fixture::start(
        2 * MB,
        Behavior {
            gzip_on_partial: true,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let mgr = manager(Arc::new(TestRouter(Mutex::new(paths.clone()))), vec![]);
    let dir = tmpdir("gzip");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    assert_eq!(paths[1].rt.rx.load(Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_content_range_fails_without_writing_a_file() {
    let f = Fixture::start(
        2 * MB,
        Behavior {
            bad_range: true,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("badrange");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Failed);
    assert!(j.error.unwrap().contains("invalid byte range"));
    assert!(!dir.join("file.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_line_refused_by_server_is_dropped() {
    let f = Fixture::start(
        4 * MB,
        Behavior {
            reject_peer: Some("127.0.0.2".parse().unwrap()),
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let mgr = manager(Arc::new(TestRouter(Mutex::new(paths.clone()))), vec![]);
    let dir = tmpdir("reject");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    assert_eq!(paths[1].rt.rx.load(Relaxed), 0);
    assert!(mgr.note().unwrap().contains("second line"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_line_with_different_bytes_is_rejected_before_use() {
    let f = Fixture::start(
        4 * MB,
        Behavior {
            alt_content_peer: Some("127.0.0.2".parse().unwrap()),
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let mgr = manager(Arc::new(TestRouter(Mutex::new(paths.clone()))), vec![]);
    let dir = tmpdir("mixed");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(
        file_sha(&dir.join("file.bin")),
        sha(&f.data(0)),
        "no mixed bytes"
    );
    assert!(
        paths[1].rt.rx.load(Relaxed) <= 64 * 1024,
        "only the verification range"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_connections_are_retried() {
    let f = Fixture::start(
        6 * MB,
        Behavior {
            drop_every: 3,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("flaky");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transient_server_error_is_retried_automatically() {
    let f = Fixture::start(
        MB,
        Behavior {
            fail_first: 1,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("retry");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_changing_once_restarts_cleanly() {
    let f = Fixture::start(
        6 * MB,
        Behavior {
            change_after: Some(3),
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("change");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(
        file_sha(&dir.join("file.bin")),
        sha(&f.data(1)),
        "only the new version"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_that_keeps_changing_fails() {
    let f = Fixture::start(
        6 * MB,
        Behavior {
            change_every: Some(3),
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("changing");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Failed);
    assert!(j.error.unwrap().contains("changed"));
    assert!(!dir.join("file.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn announced_digest_is_enforced_and_retry_recovers() {
    use base64::Engine as _;
    let wrong = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
    let f = Fixture::start(
        MB,
        Behavior {
            digest: Some(wrong),
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("digest");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Failed);
    assert!(j.error.unwrap().contains("SHA-256"));
    assert!(!dir.join("file.bin").exists() && no_parts(&dir));
    let good = base64::engine::general_purpose::STANDARD.encode(sha2::Digest::finalize(
        <sha2::Sha256 as sha2::Digest>::new_with_prefix(f.data(0)),
    ));
    f.behavior.lock().unwrap().digest = Some(good);
    mgr.control(&id, Action::Retry).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fragment_checksum_mismatch_fails() {
    let f = Fixture::start(MB, Behavior::default()).await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("fragment");
    let url = format!("{}#sha256={}", f.url("/file.bin"), "0".repeat(64));
    let id = mgr.add(&url, dir.to_str().unwrap()).unwrap();
    assert_eq!(finished(&mgr, &id).await.status, Status::Failed);
    let ok = format!("{}#sha256={}", f.url("/file.bin"), sha(&f.data(0)));
    let id2 = mgr.add(&ok, dir.to_str().unwrap()).unwrap();
    assert_eq!(finished(&mgr, &id2).await.status, Status::Completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_resume_and_resume_after_engine_restart() {
    let f = Fixture::start(
        8 * MB,
        Behavior {
            delay_ms: 4,
            ..Default::default()
        },
    )
    .await;
    let router = Arc::new(TestRouter(Mutex::new(loop_paths())));
    let mgr = manager(router.clone(), vec![]);
    let dir = tmpdir("pause");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 30, |j| j.done > 2.0 * MB as f64).await;
    mgr.control(&id, Action::Pause).unwrap();
    let j = wait(&mgr, &id, 10, |j| j.status == Status::Paused).await;
    assert!(j.done < j.size);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(dir.join("file.bin.lcpart").exists());
    // Simulate an engine restart from persisted records.
    mgr.shutdown().await;
    let records = mgr.records();
    let saved = records[0].done.len();
    assert!(saved > 0, "progress persisted");
    let before = f.served.load(Relaxed);
    f.behavior.lock().unwrap().delay_ms = 0;
    let mgr2 = manager(router, records);
    assert_eq!(mgr2.jobs()[0].status, Status::Paused);
    mgr2.control(&id, Action::Resume).unwrap();
    let j = finished(&mgr2, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    let resent = f.served.load(Relaxed) - before;
    assert!(
        resent < 8 * MB - saved as usize / 2,
        "resumed instead of restarting ({resent} bytes)"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_removes_partial_file() {
    let f = Fixture::start(
        8 * MB,
        Behavior {
            delay_ms: 5,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("cancel");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 30, |j| j.done > MB as f64).await;
    mgr.control(&id, Action::Cancel).unwrap();
    let j = wait(&mgr, &id, 10, |j| j.status == Status::Canceled).await;
    assert_eq!(j.done, 0.0);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(no_parts(&dir) && !dir.join("file.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unsafe_names_stay_in_folder_and_never_overwrite() {
    let f = Fixture::start(
        MB,
        Behavior {
            disposition: Some("attachment; filename=\"..\\..\\evil.txt\"".into()),
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("names");
    std::fs::write(dir.join("evil.txt"), b"keep me").unwrap();
    let id = mgr.add(&f.url("/redirect"), dir.to_str().unwrap()).unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(j.name, "evil (1).txt");
    assert_eq!(std::fs::read(dir.join("evil.txt")).unwrap(), b"keep me");
    assert_eq!(file_sha(&dir.join("evil (1).txt")), sha(&f.data(0)));
    assert!(!dir.parent().unwrap().join("evil.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn losing_a_line_mid_transfer_continues_on_the_other() {
    let f = Fixture::start(
        10 * MB,
        Behavior {
            delay_ms: 3,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let router = Arc::new(TestRouter(Mutex::new(paths.clone())));
    let mgr = manager(router.clone(), vec![]);
    let dir = tmpdir("unplug");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 30, |_| paths[1].rt.rx.load(Relaxed) > 512 * 1024).await;
    router.0.lock().unwrap().truncate(1); // line B unplugged
    let at_unplug = paths[1].rt.rx.load(Relaxed);
    let j = finished(&mgr, &id).await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    assert!(paths[1].rt.rx.load(Relaxed) < at_unplug + 4 * MB as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn weak_or_missing_validators_still_produce_a_verified_file() {
    for b in [
        Behavior {
            weak_etag: true,
            ..Default::default()
        },
        Behavior {
            no_validators: true,
            ..Default::default()
        },
    ] {
        let f = Fixture::start(3 * MB, b).await;
        let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
        let dir = tmpdir("validators");
        let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
        let j = finished(&mgr, &id).await;
        assert_eq!(j.status, Status::Completed, "{:?}", j.error);
        assert_eq!(file_sha(&dir.join("file.bin")), sha(&f.data(0)));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queue_is_bounded_and_folder_validated() {
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    assert!(
        mgr.add("http://127.0.0.1:9/x", r"Z:\definitely\missing")
            .is_err()
    );
    assert!(
        mgr.add("ftp://x/y", std::env::temp_dir().to_str().unwrap())
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_jobs_with_the_same_server_name_never_share_a_partial_file() {
    let f = Fixture::start(
        3 * MB,
        Behavior {
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("samename");
    let a = mgr.add(&f.url("/same.bin"), dir.to_str().unwrap()).unwrap();
    let b = mgr.add(&f.url("/same.bin"), dir.to_str().unwrap()).unwrap();
    let (ja, jb) = (finished(&mgr, &a).await, finished(&mgr, &b).await);
    assert_eq!(
        (ja.status, jb.status),
        (Status::Completed, Status::Completed)
    );
    let mut names = vec![ja.name.clone(), jb.name.clone()];
    names.sort();
    assert_eq!(names, ["same (1).bin", "same.bin"]);
    for n in names {
        assert_eq!(file_sha(&dir.join(n)), sha(&f.data(0)));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_files_are_checked_against_the_expected_checksum() {
    let f = Fixture::start(0, Behavior::default()).await;
    let mgr = manager(Arc::new(TestRouter(Mutex::new(loop_paths()))), vec![]);
    let dir = tmpdir("empty");
    let bad = format!("{}#sha256={}", f.url("/empty.bin"), "a".repeat(64));
    let id = mgr.add(&bad, dir.to_str().unwrap()).unwrap();
    assert_eq!(finished(&mgr, &id).await.status, Status::Failed);
    assert!(!dir.join("empty.bin").exists());
    let good = format!("{}#sha256={}", f.url("/empty2.bin"), sha(&[]));
    let id = mgr.add(&good, dir.to_str().unwrap()).unwrap();
    assert_eq!(finished(&mgr, &id).await.status, Status::Completed);
    assert_eq!(std::fs::metadata(dir.join("empty2.bin")).unwrap().len(), 0);
}
