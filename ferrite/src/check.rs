//! Netlist checks that KiCad's DRC cannot do: every pad is either on a net or
//! explicitly declared no-connect, no pad is on two nets, and every
//! no-connect reference exists.

use std::collections::{BTreeMap, BTreeSet};

use crate::design::{validate, Design, PadRef};
use crate::error::{Error, Result};
use crate::parts_bin::PartsBin;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckReport {
    pub parts: usize,
    pub nets: usize,
    pub unassigned: Vec<String>,
    pub errors: Vec<String>,
}

impl CheckReport {
    pub fn ok(&self) -> bool {
        self.unassigned.is_empty() && self.errors.is_empty()
    }
}

/// Validate the netlist and check every pad's disposition.
pub fn check(design: &Design, bin: &PartsBin) -> Result<CheckReport> {
    validate(design, bin)?;
    let mut report = CheckReport {
        parts: design.parts.len(),
        nets: design.nets.len(),
        ..Default::default()
    };

    let pads_by_ref = |reference: &str| -> Result<BTreeSet<String>> {
        let part = design
            .parts
            .iter()
            .find(|p| p.reference == reference)
            .ok_or_else(|| Error::msg(format!("unknown part `{reference}`")))?;
        let bin_part = bin
            .get(&part.bin)
            .ok_or_else(|| Error::msg(format!("unknown bin entry `{}`", part.bin)))?;
        Ok(bin_part
            .footprint
            .find_all("pad")
            .into_iter()
            .filter_map(|p| p.arg_atom(0))
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect())
    };

    // A pad may be named once, on one net.
    let mut assigned: BTreeMap<(String, String), String> = BTreeMap::new();
    for net in &design.nets {
        for raw in &net.pads {
            let pad = PadRef::parse(raw)?;
            let key = (pad.reference.clone(), pad.pad.clone());
            if let Some(previous) = assigned.insert(key, net.name.clone()) {
                if previous != net.name {
                    report.errors.push(format!(
                        "`{raw}` is on two nets: `{previous}` and `{}`",
                        net.name
                    ));
                }
            }
        }
    }

    let mut no_connect: BTreeSet<(String, String)> = BTreeSet::new();
    for raw in &design.no_connect {
        let pad = PadRef::parse(raw)?;
        let pads = pads_by_ref(&pad.reference)?;
        if !pads.contains(&pad.pad) {
            report.errors.push(format!(
                "no-connect `{raw}` does not exist on `{}`",
                pad.reference
            ));
        }
        if assigned.contains_key(&(pad.reference.clone(), pad.pad.clone())) {
            report.errors.push(format!(
                "no-connect `{raw}` is also on net `{}`",
                assigned[&(pad.reference.clone(), pad.pad.clone())]
            ));
        }
        if !no_connect.insert((pad.reference, pad.pad)) {
            report.errors.push(format!("no-connect `{raw}` is listed twice"));
        }
    }

    for part in &design.parts {
        let pads = pads_by_ref(&part.reference)?;
        for pad in pads {
            let key = (part.reference.clone(), pad.clone());
            if assigned.contains_key(&key) || no_connect.contains(&key) {
                continue;
            }
            report
                .unassigned
                .push(format!("{}.{}", part.reference, pad));
        }
    }

    report.unassigned.sort();
    report.errors.sort();
    Ok(report)
}
