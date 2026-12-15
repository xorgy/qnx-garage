//! Real data from `ANNAIKI_DATA` or `~/Downloads/osm-proc`. Tests using it
//! pass when it's missing.

use std::path::PathBuf;

pub struct Real {
    pub akt: PathBuf,
    pub akr: PathBuf,
    pub aks: PathBuf,
}

pub fn dir() -> PathBuf {
    std::env::var_os("ANNAIKI_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads/osm-proc"))
}

/// `<name>.akt`, `.akr` and `.aks`, if all three exist.
pub fn data(name: &str) -> Option<Real> {
    let d = dir();
    let r = Real { akt: d.join(format!("{name}.akt")), akr: d.join(format!("{name}.akr")), aks: d.join(format!("{name}.aks")) };
    if r.akt.exists() && r.akr.exists() && r.aks.exists() {
        Some(r)
    } else {
        eprintln!("skipped: no {name}.akt/.akr/.aks in {}", d.display());
        None
    }
}

impl Real {
    pub fn nav(&self) -> annaiki::nav::Nav {
        annaiki::nav::Nav::open(&self.akr).expect("open routing file")
    }
}
