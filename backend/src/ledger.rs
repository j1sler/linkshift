//! Mobile data per day, by what used it. Totals only: no links, file names or
//! addresses. Counted from interface counters while the engine runs.
use crate::adapters::period_key;
use crate::protocol::{AppUse, LedgerView, Period, Usage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Enough for the longest month plus slack around the change of month.
const KEEP_DAYS: usize = 40;
const MAX_APPS: usize = 40;
const MORE_APPS: &str = "More apps";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Day {
    /// Everything received and sent on mobile lines.
    pub total: u64,
    /// LinkShift downloads and tests (payload received).
    pub downloads: u64,
    pub tests: u64,
    /// Applications using the balancing proxy (payload, both directions).
    pub apps: BTreeMap<String, u64>,
}

impl Day {
    fn add(&mut self, d: &Day) {
        self.total += d.total;
        self.downloads += d.downloads;
        self.tests += d.tests;
        for (name, n) in &d.apps {
            let known = self.apps.contains_key(name) || self.apps.len() < MAX_APPS;
            let key = if known { name.as_str() } else { MORE_APPS };
            *self.apps.entry(key.to_string()).or_default() += n;
        }
    }

    fn usage(&self) -> Usage {
        let apps: u64 = self.apps.values().sum();
        let mut list: Vec<AppUse> = self
            .apps
            .iter()
            .map(|(name, n)| AppUse {
                name: name.clone(),
                bytes: *n as f64,
            })
            .collect();
        list.sort_by(|a, b| b.bytes.total_cmp(&a.bytes));
        let known = self.downloads + self.tests + apps;
        Usage {
            // Payload is counted at once, the interface once a second, so the
            // parts can briefly be ahead of the total.
            total: self.total.max(known) as f64,
            downloads: self.downloads as f64,
            tests: self.tests as f64,
            apps: list,
            other: self.total.saturating_sub(known) as f64,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(transparent)]
pub struct Ledger {
    /// Keyed by local date, "2026-12-22".
    days: BTreeMap<String, Day>,
}

impl Ledger {
    pub fn add(&mut self, date: (u16, u16, u16), d: &Day) {
        if *d == Day::default() {
            return;
        }
        self.days
            .entry(period_key(Period::Day, date))
            .or_default()
            .add(d);
        while self.days.len() > KEEP_DAYS {
            self.days.pop_first();
        }
    }

    pub fn view(&self, date: (u16, u16, u16)) -> LedgerView {
        let month = period_key(Period::Month, date);
        let mut sum = Day::default();
        for (_, d) in self.days.iter().filter(|(k, _)| k.starts_with(&month)) {
            sum.add(d);
        }
        LedgerView {
            day: self
                .days
                .get(&period_key(Period::Day, date))
                .map(Day::usage)
                .unwrap_or_default(),
            month: sum.usage(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(total: u64, downloads: u64, tests: u64, apps: &[(&str, u64)]) -> Day {
        Day {
            total,
            downloads,
            tests,
            apps: apps.iter().map(|(n, b)| (n.to_string(), *b)).collect(),
        }
    }

    #[test]
    fn splits_mobile_data_by_cause_per_day_and_month() {
        let mut l = Ledger::default();
        l.add((2026, 11, 30), &day(999, 0, 0, &[]));
        l.add((2026, 12, 1), &day(1000, 600, 0, &[("Steam", 100)]));
        l.add((2026, 12, 2), &day(50, 0, 0, &[]));
        l.add(
            (2026, 12, 2),
            &day(500, 0, 200, &[("Steam", 20), ("Edge", 80)]),
        );
        let v = l.view((2026, 12, 2));
        assert_eq!(
            (v.day.total, v.day.tests, v.day.other),
            (550.0, 200.0, 250.0)
        );
        assert_eq!(v.day.apps[0].name, "Edge", "largest first");
        assert_eq!((v.month.total, v.month.downloads), (1550.0, 600.0));
        assert_eq!(v.month.apps[0].bytes, 120.0);
        let parts = v.month.downloads
            + v.month.tests
            + v.month.other
            + v.month.apps.iter().map(|a| a.bytes).sum::<f64>();
        assert_eq!(parts, v.month.total, "parts add up");
        assert_eq!(l.view((2027, 1, 1)), LedgerView::default());
        // Survives a restart.
        let back: Ledger = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back.view((2026, 12, 2)), v);
    }

    #[test]
    fn stays_bounded_and_never_goes_negative() {
        let mut l = Ledger::default();
        for d in 0..60u16 {
            l.add((2026, 1 + d / 28, 1 + d % 28), &day(1, 0, 0, &[]));
        }
        assert_eq!(l.days.len(), KEEP_DAYS);
        for i in 0..100 {
            l.add((2026, 12, 1), &day(1, 0, 0, &[(&format!("app{i}"), 1)]));
        }
        let u = l.view((2026, 12, 1)).day;
        assert!(u.apps.len() <= MAX_APPS + 1);
        assert_eq!(u.apps.iter().map(|a| a.bytes).sum::<f64>(), 100.0);
        l.add((2026, 12, 3), &day(10, 25, 0, &[]));
        let u = l.view((2026, 12, 3)).day;
        assert_eq!((u.total, u.other), (25.0, 0.0));
    }
}
