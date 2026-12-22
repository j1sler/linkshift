//! "Check my lines": explains in plain words why combining does or does not
//! work. Runs only on request. Public addresses are compared in memory and
//! never put in a finding, saved or logged.
use crate::protocol::{Finding, Role};

/// Why a known line cannot be used, or that it can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    Usable,
    Unplugged,
    Disabled,
    OverBudget,
    NoAddress,
}

pub struct LineFact {
    pub name: String,
    pub role: Role,
    pub state: LineState,
    pub backup: bool,
    /// Public address seen through this line; None when it did not answer.
    pub address: Option<String>,
}

pub struct Facts {
    pub lines: Vec<LineFact>,
    pub boost: bool,
    /// Windows sends internet traffic over one of the lines, not over a VPN
    /// or another virtual adapter.
    pub owns_route: bool,
}

fn finding(ok: bool, title: impl Into<String>, detail: impl Into<String>) -> Finding {
    Finding {
        ok,
        title: title.into(),
        detail: detail.into(),
    }
}

fn names(lines: &[&LineFact]) -> String {
    let n: Vec<&str> = lines.iter().map(|l| l.name.as_str()).collect();
    match n.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => n.concat(),
    }
}

/// Problems first, in the order they should be fixed.
pub fn explain(f: &Facts) -> Vec<Finding> {
    let mut out = vec![];
    let usable: Vec<&LineFact> = f
        .lines
        .iter()
        .filter(|l| l.state == LineState::Usable)
        .collect();
    let any_up = f
        .lines
        .iter()
        .any(|l| !matches!(l.state, LineState::Unplugged | LineState::NoAddress));
    if !f.owns_route && any_up {
        out.push(finding(
            false,
            "A VPN or virtual adapter controls your traffic",
            "LinkShift leaves that traffic alone, so nothing is combined. Disconnect the VPN to use both lines.",
        ));
    }
    if usable.len() < 2 {
        out.push(match usable.first() {
            Some(l) => finding(
                false,
                format!("Only {} can be used", l.name),
                "Combining needs two lines with their own internet access.",
            ),
            None => finding(
                false,
                "No line can be used",
                "Connect Ethernet, or a phone with USB tethering, and enable it here.",
            ),
        });
    }
    for l in &f.lines {
        let (title, detail) = match l.state {
            LineState::Usable => continue,
            LineState::Unplugged if l.role == Role::Mobile => (
                format!("{} is not connected", l.name),
                "Plug the phone in by USB, unlock it, trust this computer and turn on its hotspot or USB tethering.",
            ),
            LineState::Unplugged => (
                format!("{} is not connected", l.name),
                "Check the cable and the router.",
            ),
            LineState::Disabled => (
                format!("{} is turned off here", l.name),
                "Turn it on under Connections.",
            ),
            LineState::OverBudget => (
                format!("{} has used up its data budget", l.name),
                "Raise or clear the budget, or wait until it resets.",
            ),
            LineState::NoAddress => (
                format!("{} has no network address", l.name),
                "Windows is still connecting, or the line does not hand out an address.",
            ),
        };
        out.push(finding(false, title, detail));
    }
    if usable.len() < 2 && !f.lines.iter().any(|l| l.role == Role::Mobile) {
        out.push(finding(
            false,
            "No phone found",
            "Plug one in by USB, unlock it, trust this computer and turn on its hotspot or USB tethering.",
        ));
    }
    for l in usable.iter().filter(|l| l.address.is_none()) {
        out.push(finding(
            false,
            format!("{} did not reach the internet", l.name),
            "It is connected, but a test request got no answer. Check its signal, its data plan or the router.",
        ));
    }
    for (i, a) in usable.iter().enumerate() {
        let twins: Vec<&LineFact> = usable[i + 1..]
            .iter()
            .copied()
            .filter(|b| a.address.is_some() && a.address == b.address)
            .collect();
        if !twins.is_empty() {
            let mut group = vec![*a];
            group.extend(twins);
            out.push(finding(
                false,
                format!("{} appear to share one internet connection", names(&group)),
                "They reach the internet from the same public address, so combining them adds little or nothing. If the phone is on your home Wi-Fi, turn its Wi-Fi off so it uses mobile data. Two lines from one provider can also look like this.",
            ));
            break;
        }
    }
    if usable.len() >= 2 && !f.boost {
        out.push(finding(
            false,
            "Boost is off",
            "Downloads use one line until you press Start boost.",
        ));
    }
    let backups: Vec<&LineFact> = usable.iter().copied().filter(|l| l.backup).collect();
    if !backups.is_empty() && backups.len() < usable.len() {
        out.push(finding(
            false,
            format!("{} waits as a backup", names(&backups)),
            "It is used only when no other line works. Turn off Backup only to combine it with the others.",
        ));
    }
    if out.is_empty() {
        out.push(finding(
            true,
            format!("{} are ready to combine", names(&usable)),
            "They work and reach the internet separately. Downloads added in LinkShift can use both. In other apps, a single connection always stays on one line.",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, role: Role, state: LineState, ip: Option<&str>) -> LineFact {
        LineFact {
            name: name.into(),
            role,
            state,
            backup: false,
            address: ip.map(Into::into),
        }
    }
    fn eth(ip: Option<&str>) -> LineFact {
        line("Ethernet", Role::Wired, LineState::Usable, ip)
    }
    fn phone(ip: Option<&str>) -> LineFact {
        line("iPhone", Role::Mobile, LineState::Usable, ip)
    }
    fn titles(lines: Vec<LineFact>, boost: bool, owns_route: bool) -> Vec<String> {
        let found = explain(&Facts {
            lines,
            boost,
            owns_route,
        });
        assert!(!found.is_empty());
        for f in &found {
            assert!(!f.title.contains("203.0.113") && !f.detail.contains("203.0.113"));
            assert_eq!(f.ok, f.title.contains("ready"));
        }
        found.into_iter().map(|f| f.title).collect()
    }
    const A: Option<&str> = Some("203.0.113.1");
    const B: Option<&str> = Some("203.0.113.2");

    #[test]
    fn explains_each_reason() {
        assert_eq!(
            titles(vec![eth(A), phone(B)], true, true),
            ["Ethernet and iPhone are ready to combine"]
        );
        assert_eq!(
            titles(vec![eth(A), phone(A)], true, true),
            ["Ethernet and iPhone appear to share one internet connection"]
        );
        assert_eq!(
            titles(vec![eth(A), phone(B)], false, true),
            ["Boost is off"]
        );
        assert_eq!(
            titles(vec![eth(A), phone(None)], true, true),
            ["iPhone did not reach the internet"]
        );
        // Two silent lines are not "the same address".
        assert_eq!(
            titles(vec![eth(None), phone(None)], true, true),
            [
                "Ethernet did not reach the internet",
                "iPhone did not reach the internet"
            ]
        );
        assert_eq!(
            titles(vec![eth(A), phone(B)], true, false),
            ["A VPN or virtual adapter controls your traffic"]
        );
        assert_eq!(
            titles(vec![eth(A)], true, true),
            ["Only Ethernet can be used", "No phone found"]
        );
        let off = line("iPhone", Role::Mobile, LineState::Unplugged, None);
        assert_eq!(
            titles(vec![eth(A), off], true, true),
            ["Only Ethernet can be used", "iPhone is not connected"]
        );
        let spent = line("iPhone", Role::Mobile, LineState::OverBudget, None);
        assert_eq!(
            titles(vec![eth(A), spent], true, true)[1],
            "iPhone has used up its data budget"
        );
        assert_eq!(
            titles(vec![], false, false),
            ["No line can be used", "No phone found"]
        );
        let mut backup = phone(B);
        backup.backup = true;
        assert_eq!(
            titles(vec![eth(A), backup], true, true),
            ["iPhone waits as a backup"]
        );
    }
}
