//! Download goals, receipts and link previews. Two loopback "lines" with
//! fixed speeds stand in for Ethernet (line A) and the phone (line B).
mod common;
use common::*;
use lc::download::{Ctx, JobRecord, Manager};
use lc::net::NetPath;
use lc::protocol::{Action, Goal, Job, Status};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MB: usize = 1 << 20;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-goal-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Lines A and B limited to the given megabytes per second.
fn lines(a: f64, b: f64) -> Vec<NetPath> {
    let p = loop_paths();
    p[0].rt.limiter.set_mbps(a * 8.0);
    p[1].rt.limiter.set_mbps(b * 8.0);
    p
}

fn manager(paths: &[NetPath], records: Vec<JobRecord>) -> (Arc<Manager>, Arc<TestRouter>) {
    let router = Arc::new(TestRouter(Mutex::new(paths.to_vec())));
    let mgr = Manager::new(
        Ctx {
            router: router.clone(),
            max_active: 3,
            conns_per_path: 3,
            max_jobs: 20,
        },
        records,
        Arc::new(tokio::sync::Notify::new()),
    );
    (mgr, router)
}

async fn wait(mgr: &Arc<Manager>, id: &str, secs: u64, pred: impl Fn(&Job) -> bool) -> Job {
    let start = Instant::now();
    loop {
        mgr.tick();
        let j = mgr.jobs().into_iter().find(|j| j.id == id).unwrap();
        if pred(&j) {
            return j;
        }
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out: {j:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn finished(mgr: &Arc<Manager>, id: &str) -> Job {
    let j = wait(mgr, id, 60, |j| {
        !matches!(j.status, Status::Downloading | Status::Queued)
    })
    .await;
    assert_eq!(j.status, Status::Completed, "{:?}", j.error);
    j
}

fn phone(p: &[NetPath]) -> u64 {
    p[1].rt.rx.load(Relaxed)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ethernet_only_never_touches_the_phone() {
    let f = Fixture::start(12 * MB, Behavior::default()).await;
    let p = lines(4.0, 4.0);
    // Even when Windows would start on the phone.
    let (mgr, router) = manager(&[p[1].clone(), p[0].clone()], vec![]);
    let dir = tmpdir("ethernet");
    let id = mgr
        .add_with(
            &f.url("/file.bin"),
            dir.to_str().unwrap(),
            Goal::Ethernet,
            None,
        )
        .unwrap();
    wait(&mgr, &id, 20, |j| j.done > 2.0 * MB as f64).await;
    // Ethernet drops: the download waits instead of moving to the phone.
    router.0.lock().unwrap().truncate(1);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let stalled = mgr.jobs()[0].done;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(mgr.jobs()[0].done, stalled);
    assert_eq!(mgr.jobs()[0].status, Status::Downloading);
    router.0.lock().unwrap().push(p[0].clone());
    let j = finished(&mgr, &id).await;
    assert_eq!(
        sha(&std::fs::read(dir.join("file.bin")).unwrap()),
        sha(&f.data(0))
    );
    assert_eq!(phone(&p), 0, "not one byte on the phone");
    let r = j.receipt.unwrap();
    assert_eq!((r.mobile, r.saved, r.verified), (0.0, None, false));
    assert!(r.wired >= 12.0 * MB as f64);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deadline_uses_less_phone_data_than_fastest_and_is_met() {
    let f = Fixture::start(40 * MB, Behavior::default()).await;
    // Alone, Ethernet needs about 13 s; both lines about 7 s.
    let run = async |goal, within: Option<u64>, name: &str| {
        let p = lines(3.0, 3.0);
        let (mgr, _) = manager(&p, vec![]);
        let dir = tmpdir(name);
        let deadline = within.map(|s| now_ms() + s * 1000);
        let id = mgr
            .add_with(&f.url("/file.bin"), dir.to_str().unwrap(), goal, deadline)
            .unwrap();
        let j = finished(&mgr, &id).await;
        assert_eq!(
            sha(&std::fs::read(dir.join("file.bin")).unwrap()),
            sha(&f.data(0))
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(j.receipt.unwrap().mobile, phone(&p) as f64, "receipt");
        j
    };
    let fast = run(Goal::Fastest, None, "fast").await;
    let due = run(Goal::Deadline, Some(12), "due").await;
    let easy = run(Goal::Deadline, Some(60), "easy").await;
    let mobile = |j: &Job| j.receipt.unwrap().mobile / MB as f64;
    println!(
        "phone MB: fastest {:.1}, deadline {:.1}, easy {:.1}; secs {:.1} / {:.1} / {:.1}",
        mobile(&fast),
        mobile(&due),
        mobile(&easy),
        fast.receipt.unwrap().secs,
        due.receipt.unwrap().secs,
        easy.receipt.unwrap().secs
    );
    assert_eq!(
        (fast.late, due.late, easy.late),
        (None, Some(false), Some(false))
    );
    assert!(mobile(&due) > 1.0, "the phone had to help");
    assert!(mobile(&due) < mobile(&fast) * 0.85, "but not all the way");
    assert_eq!(mobile(&easy), 0.0, "Ethernet alone was enough");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_joins_when_ethernet_slows_down_and_a_missed_deadline_is_flagged() {
    let f = Fixture::start(30 * MB, Behavior::default()).await;
    let p = lines(5.0, 5.0);
    let (mgr, _) = manager(&p, vec![]);
    let dir = tmpdir("slow");
    let id = mgr
        .add_with(
            &f.url("/file.bin"),
            dir.to_str().unwrap(),
            Goal::Deadline,
            Some(now_ms() + 14_000),
        )
        .unwrap();
    wait(&mgr, &id, 20, |j| j.done > 14.0 * MB as f64).await;
    assert_eq!(phone(&p), 0, "on track without the phone");
    p[0].rt.limiter.set_mbps(8.0);
    wait(&mgr, &id, 10, |_| phone(&p) > MB as u64).await;
    assert_eq!(finished(&mgr, &id).await.late, Some(false));

    // Not reachable even with both lines.
    let p = lines(2.0, 2.0);
    let (mgr, _) = manager(&p, vec![]);
    let id = mgr
        .add_with(
            &f.url("/other.bin"),
            dir.to_str().unwrap(),
            Goal::Deadline,
            Some(now_ms() + 5_000),
        )
        .unwrap();
    let j = wait(&mgr, &id, 30, |j| {
        j.late == Some(true) || j.status == Status::Completed
    })
    .await;
    assert_eq!(j.status, Status::Downloading, "said so while running");
    assert!(phone(&p) > 0, "still tries its best");
    assert_eq!(finished(&mgr, &id).await.late, Some(true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receipt_adds_up_across_pause_and_engine_restart() {
    use base64::Engine as _;
    let f = Fixture::start(16 * MB, Behavior::default()).await;
    let digest = hex::decode(sha(&f.data(0))).unwrap();
    f.behavior.lock().unwrap().digest =
        Some(base64::engine::general_purpose::STANDARD.encode(digest));
    let p = lines(3.0, 3.0);
    let (mgr, _) = manager(&p, vec![]);
    let dir = tmpdir("receipt");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    let j = wait(&mgr, &id, 20, |_| phone(&p) > 2 * MB as u64).await;
    assert!(j.receipt.is_none(), "only when finished");
    mgr.control(&id, Action::Pause).unwrap();
    wait(&mgr, &id, 10, |j| j.status == Status::Paused).await;
    mgr.shutdown().await;
    // Through the saved form, like a real restart.
    let saved = serde_json::to_string(&mgr.records()).unwrap();
    let records: Vec<JobRecord> = serde_json::from_str(&saved).unwrap();
    let before = records[0].usage.clone();
    assert_eq!(before.mobile, phone(&p));
    assert!(before.secs > 0.5);
    tokio::time::sleep(Duration::from_secs(1)).await;

    let p2 = lines(3.0, 3.0);
    p2[0].rt.set_measured(8.0); // Ethernet alone: 1 MB/s, about 17 s
    let (mgr, _) = manager(&p2, records);
    mgr.control(&id, Action::Resume).unwrap();
    let r = finished(&mgr, &id).await.receipt.unwrap();
    assert_eq!(r.mobile, (before.mobile + phone(&p2)) as f64);
    assert!(r.secs > before.secs && r.secs < 15.0, "{}", r.secs);
    assert!(r.verified, "the server's digest matched");
    let expected = 16.0 * MB as f64 * 8.0 / 1e6 / 8.0 - r.secs;
    assert!((r.saved.unwrap() - expected).abs() < 0.1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preview_reports_the_size_without_downloading() {
    let size = 5 * MB;
    let f = Fixture::start(size, Behavior::default()).await;
    let p = lines(0.0, 0.0);
    let (mgr, _) = manager(&[p[1].clone(), p[0].clone()], vec![]);
    let want = Some(size as u64);
    assert_eq!(
        mgr.preview(&f.url("/file.bin"), false).await,
        Ok((want, true))
    );
    assert_eq!(
        mgr.preview(&f.url("/redirect"), false).await,
        Ok((want, true))
    );
    assert_eq!(phone(&p), 0, "asks over Ethernet when there is one");
    assert!(
        f.per_peer
            .lock()
            .unwrap()
            .keys()
            .all(|k| k.to_string() == "127.0.0.1")
    );
    assert!(mgr.jobs().is_empty());
    f.behavior.lock().unwrap().no_ranges = true;
    assert_eq!(
        mgr.preview(&f.url("/file.bin"), false).await,
        Ok((want, false))
    );
    f.behavior.lock().unwrap().reject_peer = Some("127.0.0.1".parse().unwrap());
    let e = mgr
        .preview(&f.url("/secret-name.bin"), false)
        .await
        .unwrap_err();
    assert!(e.contains("403") && !e.contains("secret-name"), "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preview_for_ethernet_only_never_asks_over_the_phone() {
    let f = Fixture::start(MB, Behavior::default()).await;
    let mut p = lines(0.0, 0.0);
    let (mgr, router) = manager(&p[1..], vec![]);
    let e = mgr.preview(&f.url("/file.bin"), true).await.unwrap_err();
    assert!(e.contains("Ethernet"), "{e}");
    assert_eq!(f.requests.load(Relaxed), 0);
    // Wi-Fi may be a phone's hotspot.
    p[0].wifi = true;
    *router.0.lock().unwrap() = vec![p[0].clone()];
    assert!(mgr.preview(&f.url("/file.bin"), true).await.is_err());
    assert_eq!(f.requests.load(Relaxed), 0);
    // For the other goals the phone may answer when nothing else is left.
    *router.0.lock().unwrap() = vec![p[1].clone()];
    assert!(mgr.preview(&f.url("/file.bin"), false).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deadline_moves_on_when_ethernet_does_not_answer() {
    let eth = Some("127.0.0.1".parse().unwrap());
    for (name, behavior) in [
        // Takes the request and stays silent. Without validators, the final
        // check of the file must not insist on Ethernet either.
        (
            "silent",
            Behavior {
                silent_peer: eth,
                no_validators: true,
                ..Default::default()
            },
        ),
        // Sends the headers and then nothing.
        (
            "stuck",
            Behavior {
                stuck_peer: eth,
                ..Default::default()
            },
        ),
    ] {
        on_time_despite(name, behavior).await;
    }
}

async fn on_time_despite(name: &str, behavior: Behavior) {
    let f = Fixture::start(3 * MB, behavior).await;
    let p = lines(0.0, 0.0);
    let (mgr, _) = manager(&p, vec![]);
    let dir = tmpdir(name);
    let url = f.url("/file.bin");
    let id = mgr
        .add_with(
            &url,
            dir.to_str().unwrap(),
            Goal::Deadline,
            Some(now_ms() + 20_000),
        )
        .unwrap();
    let j = finished(&mgr, &id).await;
    assert_eq!(j.late, Some(false));
    assert!(j.receipt.unwrap().secs < 15.0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_download_is_flagged_before_its_deadline() {
    let f = Fixture::start(20 * MB, Behavior::default()).await;
    let p = lines(4.0, 4.0);
    let (mgr, router) = manager(&p[..1], vec![]);
    let dir = tmpdir("stall");
    let id = mgr
        .add_with(
            &f.url("/file.bin"),
            dir.to_str().unwrap(),
            Goal::Deadline,
            Some(now_ms() + 3_600_000),
        )
        .unwrap();
    let j = wait(&mgr, &id, 20, |j| j.done > 4.0 * MB as f64).await;
    assert_eq!(j.late, Some(false));
    router.0.lock().unwrap().clear();
    wait(&mgr, &id, 12, |j| j.late == Some(true)).await;
    router.0.lock().unwrap().push(p[0].clone());
    wait(&mgr, &id, 12, |j| j.late == Some(false)).await;
    assert_eq!(finished(&mgr, &id).await.late, Some(false));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receipts_admit_what_they_cannot_know() {
    let f = Fixture::start(MB, Behavior::default()).await;
    let dir = tmpdir("unsure");
    let run = async |paths: Vec<NetPath>, records| {
        let (mgr, _) = manager(&paths, records);
        let id = mgr.add(&f.url("/a.bin"), dir.to_str().unwrap()).unwrap();
        (finished(&mgr, &id).await.receipt.unwrap(), mgr)
    };
    let mut p = lines(0.0, 0.0);
    let (r, mgr) = run(vec![p[0].clone()], vec![]).await;
    assert!(!r.unsure);
    // Windows chose the route: a VPN or LAN path could still be the phone.
    assert!(run(vec![NetPath::system()], vec![]).await.0.unsure);
    p[0].wifi = true;
    assert!(run(vec![p[0].clone()], vec![]).await.0.unsure);
    // A job finished by 0.1 has no counts, so it gets no receipt.
    let mut old = serde_json::to_value(mgr.records()).unwrap();
    old[0].as_object_mut().unwrap().remove("usage");
    let (mgr, _) = manager(&p, serde_json::from_value(old).unwrap());
    assert_eq!(mgr.jobs()[0].status, Status::Completed);
    assert!(mgr.jobs()[0].receipt.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_single_connection_is_flagged_too() {
    let f = Fixture::start(
        2 * MB,
        Behavior {
            no_ranges: true,
            stall_after: Some(MB),
            ..Default::default()
        },
    )
    .await;
    let (mgr, _) = manager(&lines(0.0, 0.0), vec![]);
    let dir = tmpdir("single");
    let id = mgr
        .add_with(
            &f.url("/file.bin"),
            dir.to_str().unwrap(),
            Goal::Deadline,
            Some(now_ms() + 3_600_000),
        )
        .unwrap();
    let j = wait(&mgr, &id, 12, |j| j.late == Some(true)).await;
    assert_eq!(j.status, Status::Downloading);
    mgr.shutdown().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wifi_that_turns_out_to_be_a_phone_is_counted_as_one() {
    let f = Fixture::start(
        6 * MB,
        Behavior {
            no_ranges: true, // one connection, one line
            ..Default::default()
        },
    )
    .await;
    let mut p = lines(3.0, 3.0);
    let (mgr, router) = manager(&p[..1], vec![]);
    let dir = tmpdir("turn");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 20, |j| j.done > MB as f64).await;
    // The user marks this line as a phone.
    p[0].rt.turn();
    p[0].role = Some(lc::protocol::Role::Mobile);
    p[0].epoch = p[0].rt.epoch();
    *router.0.lock().unwrap() = vec![p[0].clone()];
    let r = finished(&mgr, &id).await.receipt.unwrap();
    assert!(r.mobile >= 6.0 * MB as f64, "{}", r.mobile);
    assert!(r.wired > 0.0, "what came before stays as it was");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_split_download_drops_a_line_the_moment_it_changes() {
    let f = Fixture::start(20 * MB, Behavior::default()).await;
    let mut p = lines(3.0, 3.0);
    p[1].role = Some(lc::protocol::Role::Wired);
    p[1].wifi = true;
    let (mgr, router) = manager(&p, vec![]);
    let dir = tmpdir("split");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 20, |_| phone(&p) > MB as u64).await;
    // It is a phone, but the list of lines still shows the old description.
    p[1].rt.turn();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let at_change = phone(&p);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(phone(&p) - at_change < 200_000, "not used while unclear");
    // Now the new description is out.
    p[1].role = Some(lc::protocol::Role::Mobile);
    p[1].wifi = false;
    p[1].epoch = p[1].rt.epoch();
    *router.0.lock().unwrap() = p.clone();
    let j = finished(&mgr, &id).await;
    let r = j.receipt.unwrap();
    assert!(r.mobile > MB as f64, "counted as a phone from here on");
    assert!(r.unsure, "and what came before as unknown");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_only_line_changes_and_the_download_still_finishes() {
    let f = Fixture::start(8 * MB, Behavior::default()).await;
    let mut p = lines(3.0, 3.0);
    let (mgr, router) = manager(&p[..1], vec![]);
    let dir = tmpdir("only");
    let id = mgr.add(&f.url("/file.bin"), dir.to_str().unwrap()).unwrap();
    wait(&mgr, &id, 20, |j| j.done > 2.0 * MB as f64).await;
    p[0].rt.turn();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    p[0].epoch = p[0].rt.epoch();
    p[0].role = Some(lc::protocol::Role::Mobile);
    *router.0.lock().unwrap() = vec![p[0].clone()];
    let r = finished(&mgr, &id).await.receipt.unwrap();
    assert_eq!(
        sha(&std::fs::read(dir.join("file.bin")).unwrap()),
        sha(&f.data(0))
    );
    let total = r.wired + r.mobile;
    assert!(r.mobile > MB as f64 && total < 10.0 * MB as f64, "resumed");
    std::fs::remove_dir_all(dir).unwrap();
}
