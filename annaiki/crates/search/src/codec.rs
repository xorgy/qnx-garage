//! Bytes for shards and postings: LEB128 varints, zigzag for signed ones,
//! and length-prefixed strings.

#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn u(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    pub fn i(&mut self, v: i64) {
        self.u(((v << 1) ^ (v >> 63)) as u64);
    }

    pub fn str(&mut self, s: &str) {
        self.u(s.len() as u64);
        self.buf.extend_from_slice(s.as_bytes());
    }

    /// Ascending values, as gaps.
    pub fn ascending(&mut self, values: &[u32]) {
        self.u(values.len() as u64);
        let mut prev = 0u32;
        for &v in values {
            self.u((v - prev) as u64);
            prev = v;
        }
    }
}

pub struct Reader<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, at: 0 }
    }

    pub fn u(&mut self) -> u64 {
        let mut v = 0u64;
        let mut shift = 0;
        while let Some(&b) = self.bytes.get(self.at) {
            self.at += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                break;
            }
            shift += 7;
        }
        v
    }

    pub fn u32(&mut self) -> u32 {
        self.u() as u32
    }

    pub fn i(&mut self) -> i64 {
        let v = self.u();
        (v >> 1) as i64 ^ -((v & 1) as i64)
    }

    pub fn str(&mut self) -> &'a str {
        let n = self.u() as usize;
        let end = (self.at + n).min(self.bytes.len());
        let s = std::str::from_utf8(&self.bytes[self.at..end]).unwrap_or("");
        self.at = end;
        s
    }

    pub fn ascending(&mut self) -> Vec<u32> {
        let n = self.u() as usize;
        let mut out = Vec::with_capacity(n.min(1 << 20));
        let mut prev = 0u32;
        for _ in 0..n {
            prev += self.u32();
            out.push(prev);
        }
        out
    }

    pub fn done(&self) -> bool {
        self.at >= self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut w = Writer::default();
        w.u(0);
        w.u(300);
        w.u(u64::MAX);
        w.i(-5);
        w.i(i64::MIN);
        w.str("Grand River Ave");
        w.ascending(&[3, 9, 9, 400_000]);
        let mut r = Reader::new(&w.buf);
        assert_eq!(r.u(), 0);
        assert_eq!(r.u(), 300);
        assert_eq!(r.u(), u64::MAX);
        assert_eq!(r.i(), -5);
        assert_eq!(r.i(), i64::MIN);
        assert_eq!(r.str(), "Grand River Ave");
        assert_eq!(r.ascending(), vec![3, 9, 9, 400_000]);
        assert!(r.done());
    }
}
