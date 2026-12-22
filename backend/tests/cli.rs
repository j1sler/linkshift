mod common;
use common::*;
use lc::cli::{Config, GetOptions, GetOutcome, compare_with, get_with, render};
use std::path::PathBuf;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

const MB: usize = 1 << 20;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn saved(store: &std::path::Path) -> Vec<lc::download::JobRecord> {
    std::fs::read(store.join("jobs.json"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn get_downloads_over_two_lines_and_verifies_the_checksum() {
    let f = Fixture::start(
        6 * MB,
        Behavior {
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let (dir, store) = (tmp("get-dir"), tmp("get-store"));
    let url = format!("{}#sha256={}", f.url("/file.bin"), sha(&f.data(0)));
    let opts = GetOptions {
        url,
        dir: dir.clone(),
        conns: 3,
    };
    let out = get_with(
        Arc::new(TestRouter(Mutex::new(paths.clone()))),
        &opts,
        &store,
        CancellationToken::new(),
        |_| {},
    )
    .await;
    let GetOutcome::Completed {
        file, size, sha256, ..
    } = out
    else {
        panic!("not completed")
    };
    assert_eq!(file, dir.join("file.bin"));
    assert_eq!(size as usize, 6 * MB);
    assert_eq!(sha256, sha(&f.data(0)));
    assert!(paths[0].rt.rx.load(Relaxed) > 0 && paths[1].rt.rx.load(Relaxed) > 0);
    assert!(saved(&store).is_empty(), "finished jobs leave the store");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mobile_cap_stops_that_line_and_the_other_finishes() {
    let f = Fixture::start(
        8 * MB,
        Behavior {
            delay_ms: 2,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let cap = MB as u64;
    paths[1].rt.cap.store(cap, Relaxed);
    let (dir, store) = (tmp("cap-dir"), tmp("cap-store"));
    let opts = GetOptions {
        url: f.url("/file.bin"),
        dir: dir.clone(),
        conns: 3,
    };
    let out = get_with(
        Arc::new(TestRouter(Mutex::new(paths.clone()))),
        &opts,
        &store,
        CancellationToken::new(),
        |_| {},
    )
    .await;
    assert!(matches!(out, GetOutcome::Completed { .. }));
    assert_eq!(
        sha(&std::fs::read(dir.join("file.bin")).unwrap()),
        sha(&f.data(0))
    );
    let used = paths[1].rt.rx.load(Relaxed);
    // At most one network frame per connection past the cap.
    assert!(
        used <= cap + 3 * 256 * 1024,
        "capped line used {used} bytes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupted_get_resumes_where_it_stopped() {
    let f = Fixture::start(
        8 * MB,
        Behavior {
            delay_ms: 4,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let (dir, store) = (tmp("resume-dir"), tmp("resume-store"));
    let opts = GetOptions {
        url: f.url("/file.bin"),
        dir: dir.clone(),
        conns: 3,
    };
    let stop = CancellationToken::new();
    let s2 = stop.clone();
    let out = get_with(
        Arc::new(TestRouter(Mutex::new(paths.clone()))),
        &opts,
        &store,
        stop,
        move |j| {
            if j.done > 3.0 * MB as f64 {
                s2.cancel(); // Ctrl+C
            }
        },
    )
    .await;
    assert!(matches!(out, GetOutcome::Interrupted));
    let kept = saved(&store);
    assert_eq!(kept.len(), 1);
    let progress = kept[0].done.len();
    assert!(progress > 2 * MB as u64, "progress saved ({progress})");
    assert!(dir.join("file.bin.lcpart").exists());
    f.behavior.lock().unwrap().delay_ms = 0;
    let before = f.served.load(SeqCst);
    let out = get_with(
        Arc::new(TestRouter(Mutex::new(paths))),
        &opts,
        &store,
        CancellationToken::new(),
        |_| {},
    )
    .await;
    assert!(matches!(out, GetOutcome::Completed { .. }));
    assert_eq!(
        sha(&std::fs::read(dir.join("file.bin")).unwrap()),
        sha(&f.data(0))
    );
    let resent = f.served.load(SeqCst) - before;
    assert!(
        resent < 8 * MB - progress as usize / 2,
        "resumed, resent {resent} bytes"
    );
    assert!(saved(&store).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn compare_runs_abccba_and_reports_without_leaking_details() {
    let f = Fixture::start(
        3 * MB,
        Behavior {
            delay_ms: 1,
            ..Default::default()
        },
    )
    .await;
    let mut paths = loop_paths();
    // Like Wi-Fi in a real scan: it has already met its network.
    paths[1].rt.turn();
    paths[1].epoch = paths[1].rt.epoch();
    let scratch = tmp("compare");
    let mut seen = vec![];
    let rows = compare_with(
        &paths[0],
        &paths[1],
        &f.url("/secret-name.bin?token=abc"),
        1,
        2,
        &scratch,
        &|_| None,
        |_, _, c| seen.push(c),
    )
    .await;
    assert_eq!(
        seen,
        [
            Config::Wired,
            Config::Mobile,
            Config::Both,
            Config::Both,
            Config::Mobile,
            Config::Wired
        ]
    );
    assert!(
        rows.iter().all(|r| r.ok),
        "{:?}",
        rows.iter().map(|r| &r.error).collect::<Vec<_>>()
    );
    assert!(
        rows.iter()
            .all(|r| r.sha256.as_deref() == Some(sha(&f.data(0)).as_str()))
    );
    assert_eq!(
        rows[0].mobile_payload, 0,
        "wired-only run used only the wired line"
    );
    assert_eq!(
        rows[1].wired_payload, 0,
        "mobile-only run used only the mobile line"
    );
    assert!(rows[2].wired_payload > 0 && rows[2].mobile_payload > 0);
    let report = render(&rows, None, 2, (2026, 12, 21));
    assert!(report.contains("identical on every run"));
    assert!(report.contains("faster single line"));
    for leak in [
        "127.0.0",
        "secret-name",
        "token",
        "http",
        &f.addr.port().to_string(),
    ] {
        assert!(!report.contains(leak), "report leaks {leak}:\n{report}");
    }
    assert!(
        std::fs::read_dir(&scratch).unwrap().next().is_none(),
        "files removed"
    );
}
