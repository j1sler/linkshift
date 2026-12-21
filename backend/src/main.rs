//! linkshift.exe: protocol v1 engine over stdin/stdout (no arguments), or
//! diagnostics (`report`, `bench`). Runs without elevation.
use std::io::{BufRead, Write};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let code = match args.first().map(String::as_str) {
        None => {
            serve(&rt);
            0
        }
        Some("--version") => {
            println!("linkshift {} (protocol v1)", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("report") => {
            rt.block_on(lc::report::report(&args));
            0
        }
        Some("bench") => rt.block_on(lc::report::bench(&args)),
        Some("get") => rt.block_on(lc::cli::get(&args)),
        Some("compare") => rt.block_on(lc::cli::compare(&args)),
        Some("guard-launch") => {
            if let Some(pid) = args.get(1).and_then(|p| p.parse().ok()) {
                lc::sysproxy::launch_guard(pid);
            }
            0
        }
        Some("restore") => {
            lc::sysproxy::restore_cli();
            0
        }
        Some("guard") => {
            if let Some(pid) = args.get(1).and_then(|p| p.parse().ok()) {
                lc::sysproxy::guard(pid);
            }
            0
        }
        _ => {
            eprintln!(
                "usage: linkshift [get <url> [--dir DIR] | compare --url URL --yes | report [--probe] | bench --url URL --dir DIR --lines wired|mobile|both | --version]"
            );
            2
        }
    };
    rt.shutdown_timeout(Duration::from_millis(300));
    std::process::exit(code);
}

fn serve(rt: &tokio::runtime::Runtime) {
    // Stdout carries protocol lines only, written and flushed by one thread so
    // replies and events keep their order.
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    let writer = std::thread::spawn(move || {
        let stdout = std::io::stdout();
        for line in out_rx {
            let mut l = stdout.lock();
            if writeln!(l, "{line}").is_err() || l.flush().is_err() {
                break;
            }
        }
    });
    let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut buf = String::new();
        loop {
            buf.clear();
            match stdin.lock().read_line(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let l = buf.trim();
                    if !l.is_empty() && in_tx.send(l.to_string()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rt.block_on(lc::engine::serve(in_rx, out_tx));
    let _ = writer.join();
}
