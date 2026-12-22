mod common;
use common::*;
use lc::speedtest::{DEFAULT_URL, Plan, run};
use std::sync::atomic::Ordering::Relaxed;
use url::Url;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn speed_test_measures_each_line_and_both_in_abccba_order() {
    // Throttled fixture so a single line cannot saturate loopback.
    let f = Fixture::start(
        4 << 20,
        Behavior {
            delay_ms: 2,
            ..Default::default()
        },
    )
    .await;
    let paths = loop_paths();
    let plan = Plan {
        url: Url::parse(&f.url("/blob")).unwrap(),
        secs: 1.2,
        warmup: 0.2,
        streams: 2,
        cap: 50_000_000,
    };
    let (wired, mobile, both, failed) = run(plan, paths.clone(), |_| true).await.unwrap();
    assert!(wired > 0.0 && mobile > 0.0, "{wired} {mobile}");
    assert_eq!(failed, None);
    assert!(
        both > wired.max(mobile),
        "both lines beat one: {both} vs {wired}/{mobile}"
    );
    // Two phases per configuration: each line was used in four of six phases.
    assert!(paths[0].rt.rx.load(Relaxed) > 0 && paths[1].rt.rx.load(Relaxed) > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speed_test_refuses_when_a_vpn_owns_the_route() {
    let f = Fixture::start(1 << 20, Behavior::default()).await;
    let plan = Plan {
        url: Url::parse(&f.url("/blob")).unwrap(),
        secs: 1.0,
        warmup: 0.1,
        streams: 1,
        cap: 1_000_000,
    };
    let e = run(plan, loop_paths(), |_| false).await.unwrap_err();
    assert!(e.contains("VPN"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speed_test_says_when_the_server_refuses() {
    let f = Fixture::start(
        1 << 20,
        Behavior {
            fail_first: usize::MAX,
            ..Default::default()
        },
    )
    .await;
    let plan = Plan {
        url: Url::parse(&f.url("/blob")).unwrap(),
        secs: 0.6,
        warmup: 0.1,
        streams: 1,
        cap: 1_000_000,
    };
    let e = run(plan, loop_paths(), |_| true).await.unwrap_err();
    assert!(e.contains("HTTP 500"), "{e}");
    // The public server refuses 100 MB and more.
    let bytes = Url::parse(DEFAULT_URL).unwrap();
    let bytes = bytes
        .query_pairs()
        .next()
        .unwrap()
        .1
        .parse::<u64>()
        .unwrap();
    assert!(bytes < 100_000_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speed_test_names_the_line_that_was_refused() {
    let f = Fixture::start(
        1 << 20,
        Behavior {
            reject_peer: Some("127.0.0.2".parse().unwrap()),
            ..Default::default()
        },
    )
    .await;
    let plan = Plan {
        url: Url::parse(&f.url("/blob")).unwrap(),
        secs: 0.6,
        warmup: 0.1,
        streams: 1,
        // Far less than Ethernet moves here during the warm-up.
        cap: 20_000_000,
    };
    let (wired, mobile, _, failed) = run(plan, loop_paths(), |_| true).await.unwrap();
    assert!(wired > 0.0 && mobile == 0.0);
    let failed = failed.unwrap();
    assert!(
        failed.contains("the phone") && failed.contains("HTTP 403"),
        "{failed}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_line_that_reaches_its_data_cap_early_is_not_counted_as_slow() {
    let f = Fixture::start(4 << 20, Behavior::default()).await;
    let plan = |cap| Plan {
        url: Url::parse(&f.url("/blob")).unwrap(),
        secs: 2.0,
        warmup: 0.2,
        streams: 2,
        cap,
    };
    // Ethernet at 80 Mbps would reach its 10 MB halfway, the phone never.
    let lines = || {
        let p = loop_paths();
        p[0].rt.limiter.set_mbps(80.0);
        p[1].rt.limiter.set_mbps(4.0);
        p
    };
    let (wired, _, both, _) = run(plan(1_000_000), lines(), |_| true).await.unwrap();
    assert!(both > wired * 0.8, "{both} vs {wired}");
    // A cap that is reached during the warm-up still gives a result.
    let p = lines();
    p[1].rt.limiter.set_mbps(80.0); // 0.5 MB in about 0.05 s
    let (_, phone, _, note) = run(plan(500_000), p, |_| true).await.unwrap();
    assert!(phone > 20.0 && note.is_none(), "{phone} {note:?}");
    // Wi-Fi may be a phone's hotspot: it gets the small cap.
    let p = lines();
    p[0].rt.wifi.store(true, Relaxed);
    let _ = run(plan(1_000_000), p.clone(), |_| true).await;
    let used = p[0].rt.rx.load(Relaxed);
    assert!(used < 4 * 1_600_000, "{used}");
}
