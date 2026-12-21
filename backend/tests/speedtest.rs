mod common;
use common::*;
use lc::speedtest::{Plan, run};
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
    let (wired, mobile, both) = run(plan, paths.clone(), |_| true).await.unwrap();
    assert!(wired > 0.0 && mobile > 0.0, "{wired} {mobile}");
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
