//! A minimal OSM PBF writer: plain (not dense) nodes, ways and relations in
//! uncompressed blobs, enough for the toolchain's reader.

/// An OSM element's tags.
pub type Tags = Vec<(String, String)>;

#[derive(Clone, Debug)]
pub struct Node {
    pub id: i64,
    /// Longitude and latitude, degrees.
    pub at: [f64; 2],
    pub tags: Tags,
}

#[derive(Clone, Debug)]
pub struct Way {
    pub id: i64,
    pub refs: Vec<i64>,
    pub tags: Tags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Node,
    Way,
    Relation,
}

#[derive(Clone, Debug)]
pub struct Relation {
    pub id: i64,
    pub members: Vec<(Kind, i64, String)>,
    pub tags: Tags,
}

#[derive(Default)]
struct Buf(Vec<u8>);

impl Buf {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn key(&mut self, field: u32, wire: u32) {
        self.varint(((field << 3) | wire) as u64);
    }
    fn uint(&mut self, field: u32, v: u64) {
        self.key(field, 0);
        self.varint(v);
    }
    fn sint(&mut self, field: u32, v: i64) {
        self.uint(field, zigzag(v));
    }
    fn bytes(&mut self, field: u32, b: &[u8]) {
        self.key(field, 2);
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    fn packed(&mut self, field: u32, values: impl IntoIterator<Item = u64>) {
        let mut inner = Buf::default();
        for v in values {
            inner.varint(v);
        }
        if !inner.0.is_empty() {
            self.bytes(field, &inner.0);
        }
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// Strings of a block, index 0 empty as the format wants.
struct Table {
    strings: Vec<String>,
    index: std::collections::HashMap<String, u64>,
}

impl Table {
    fn new() -> Self {
        Table { strings: vec![String::new()], index: [(String::new(), 0)].into() }
    }
    fn id(&mut self, s: &str) -> u64 {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.strings.len() as u64;
        self.strings.push(s.to_owned());
        self.index.insert(s.to_owned(), i);
        i
    }
}

fn blob(kind: &str, data: &[u8], out: &mut Vec<u8>) {
    let mut b = Buf::default();
    b.bytes(1, data);
    b.uint(2, data.len() as u64);
    let mut h = Buf::default();
    h.bytes(1, kind.as_bytes());
    h.uint(3, b.0.len() as u64);
    out.extend_from_slice(&(h.0.len() as u32).to_be_bytes());
    out.extend_from_slice(&h.0);
    out.extend_from_slice(&b.0);
}

/// One block holding one group, built by `group` into its fields.
fn block(group: impl FnOnce(&mut Table, &mut Buf)) -> Vec<u8> {
    let mut t = Table::new();
    let mut g = Buf::default();
    group(&mut t, &mut g);
    let mut st = Buf::default();
    for s in &t.strings {
        st.bytes(1, s.as_bytes());
    }
    let mut b = Buf::default();
    b.bytes(1, &st.0);
    b.bytes(2, &g.0);
    b.0
}

fn tags(t: &mut Table, b: &mut Buf, tags: &Tags) {
    let keys: Vec<u64> = tags.iter().map(|(k, _)| t.id(k)).collect();
    let vals: Vec<u64> = tags.iter().map(|(_, v)| t.id(v)).collect();
    b.packed(2, keys);
    b.packed(3, vals);
}

/// A PBF file: a header, then nodes sorted by id, ways and relations, each
/// kind in blocks of its own.
pub fn write(nodes: &[Node], ways: &[Way], relations: &[Relation]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut header = Buf::default();
    header.bytes(4, b"OsmSchema-V0.6");
    header.bytes(16, b"annaiki-itest");
    blob("OSMHeader", &header.0, &mut out);

    let mut nodes = nodes.to_vec();
    nodes.sort_by_key(|n| n.id);
    for chunk in nodes.chunks(4000) {
        let data = block(|t, g| {
            for n in chunk {
                let mut b = Buf::default();
                b.sint(1, n.id);
                tags(t, &mut b, &n.tags);
                b.sint(8, (n.at[1] * 1e7).round() as i64);
                b.sint(9, (n.at[0] * 1e7).round() as i64);
                g.bytes(1, &b.0);
            }
        });
        blob("OSMData", &data, &mut out);
    }
    let mut ways = ways.to_vec();
    ways.sort_by_key(|w| w.id);
    for chunk in ways.chunks(4000) {
        let data = block(|t, g| {
            for w in chunk {
                let mut b = Buf::default();
                b.uint(1, w.id as u64);
                tags(t, &mut b, &w.tags);
                let mut last = 0;
                b.packed(
                    8,
                    w.refs.iter().map(|&r| {
                        let d = r - last;
                        last = r;
                        zigzag(d)
                    }),
                );
                g.bytes(3, &b.0);
            }
        });
        blob("OSMData", &data, &mut out);
    }
    if !relations.is_empty() {
        let data = block(|t, g| {
            for r in relations {
                let mut b = Buf::default();
                b.uint(1, r.id as u64);
                tags(t, &mut b, &r.tags);
                let roles: Vec<u64> = r.members.iter().map(|m| t.id(&m.2)).collect();
                b.packed(8, roles);
                let mut last = 0;
                b.packed(
                    9,
                    r.members.iter().map(|m| {
                        let d = m.1 - last;
                        last = m.1;
                        zigzag(d)
                    }),
                );
                b.packed(10, r.members.iter().map(|m| m.0 as u64));
                g.bytes(4, &b.0);
            }
        });
        blob("OSMData", &data, &mut out);
    }
    out
}
