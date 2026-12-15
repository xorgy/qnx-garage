//! A map run through the toolchain into a directory of its own, removed
//! on drop.

use crate::map::Map;
use annaiki::nav::Nav;
use annaiki_format::archive::Archive;
use annaiki_route::file::Routing;
use annaiki_search::file::SearchFile;
use annaiki_tilegen::region::Region;
use annaiki_tilegen::{build, ingest, routing, search};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Fixture {
    pub map: Map,
    pub dir: PathBuf,
    pub rosm: PathBuf,
    pub akr: PathBuf,
    pub aks: PathBuf,
    pub akt: Option<PathBuf>,
}

/// Mapped for the program's life.
fn leak_map(path: &Path) -> &'static [u8] {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let map: &'static memmap2::Mmap = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.expect("map")));
    map
}

/// A fresh directory; those of processes no longer running are removed
/// first.
fn scratch() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| {
        for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(pid) = name.strip_prefix("annaiki-itest-")
                && !Path::new("/proc").join(pid).exists()
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    });
    let dir = std::env::temp_dir().join(format!("annaiki-itest-{}", std::process::id())).join(N.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::create_dir_all(&dir).expect("fixture directory");
    dir
}

/// The font, sign drawings and FHWA alphabets a tile build reads, if
/// present.
pub fn tile_assets() -> Option<build::Options> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let fonts = std::env::var("ANNAIKI_FONT").map_or_else(|_| build::default_fonts(), |f| f.split(',').map(PathBuf::from).collect());
    let signvecs = std::env::var_os("ANNAIKI_SIGNVECS").map(PathBuf::from).unwrap_or_else(|| home.join("Downloads/osm-proc/signvecs"));
    let fhwa = std::env::var_os("ANNAIKI_FHWA").map(PathBuf::from).unwrap_or_else(|| home.join("src/roadgeek-fonts"));
    (fonts.iter().all(|f| f.exists()) && signvecs.exists() && fhwa.exists()).then(|| build::Options {
        zooms: vec![2, 4, 6, 8, 10, 12, 14],
        level: 9,
        fonts,
        signvecs,
        fhwa_fonts: fhwa,
        populations: None,
    })
}

impl Fixture {
    /// The map's routing and search files.
    pub fn build(map: &Map) -> Self {
        Self::build_in(map, None)
    }

    /// As [`build`](Self::build), the map cut to `region`.
    pub fn build_in(map: &Map, region: Option<&Region>) -> Self {
        let dir = scratch();
        let pbf = dir.join("map.osm.pbf");
        std::fs::write(&pbf, map.pbf()).expect("write pbf");
        let (rosm, akr, aks) = (dir.join("map.rosm"), dir.join("map.akr"), dir.join("map.aks"));
        ingest::ingest(&pbf, &rosm, region);
        routing::build(&rosm, &akr);
        search::build(&rosm, &akr, &aks, 2);
        Fixture { map: map.clone(), dir, rosm, akr, aks, akt: None }
    }

    /// With a tile archive too; None without [`tile_assets`].
    pub fn build_with_tiles(map: &Map) -> Option<Self> {
        Self::build_with_tiles_in(map, None)
    }

    /// As [`build_with_tiles`](Self::build_with_tiles), the map cut to
    /// `region`.
    pub fn build_with_tiles_in(map: &Map, region: Option<&Region>) -> Option<Self> {
        let opts = tile_assets()?;
        let mut f = Self::build_in(map, region);
        let akt = f.dir.join("map.akt");
        build::build(&f.rosm, &akt, &opts);
        f.akt = Some(akt);
        Some(f)
    }

    pub fn routing(&self) -> &'static Routing<'static> {
        Box::leak(Box::new(Routing::new(leak_map(&self.akr)).expect("routing file")))
    }

    pub fn search(&self) -> &'static SearchFile<'static> {
        Box::leak(Box::new(SearchFile::new(leak_map(&self.aks)).expect("search file")))
    }

    pub fn archive(&self) -> Option<Archive<'static>> {
        Some(Archive::new(leak_map(self.akt.as_ref()?)).expect("tile archive"))
    }

    pub fn nav(&self) -> Nav {
        Nav::open(&self.akr).expect("open routing file")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::env::var_os("ANNAIKI_KEEP_FIXTURES").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
