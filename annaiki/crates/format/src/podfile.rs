//! A container of named, aligned POD arrays, read in place from a mapping.
//!
//! Layout: a 16-byte header (`magic`, section count), a table of
//! [`SectionEntry`], then each section's bytes at a 16-byte aligned offset.
//! Readers cast sections straight out of the mapped bytes; nothing is parsed or
//! copied, so opening a file costs a page fault per page actually touched.

use bytemuck::{AnyBitPattern, NoUninit, Pod, Zeroable};
use std::io::{self, Write};

pub const ALIGN: usize = 16;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct SectionEntry {
    /// Section tag, ASCII padded with zeroes.
    pub tag: [u8; 8],
    pub offset: u64,
    pub len: u64,
    pub _pad: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Header {
    magic: [u8; 8],
    count: u32,
    _pad: u32,
}

pub fn tag(name: &str) -> [u8; 8] {
    let mut tag = [0u8; 8];
    tag[..name.len()].copy_from_slice(name.as_bytes());
    tag
}

/// Accumulates sections in memory, then writes them out in one go.
pub struct PodWriter {
    magic: [u8; 8],
    sections: Vec<([u8; 8], Vec<u8>)>,
}

impl PodWriter {
    pub fn new(magic: [u8; 8]) -> Self {
        Self { magic, sections: Vec::new() }
    }

    pub fn add<T: NoUninit>(&mut self, name: &str, data: &[T]) {
        self.sections.push((tag(name), bytemuck::cast_slice(data).to_vec()));
    }

    pub fn add_bytes(&mut self, name: &str, data: Vec<u8>) {
        self.sections.push((tag(name), data));
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let table_end = size_of::<Header>() + self.sections.len() * size_of::<SectionEntry>();
        let mut offset = table_end.next_multiple_of(ALIGN);
        let mut entries = Vec::with_capacity(self.sections.len());
        for (tag, data) in &self.sections {
            entries.push(SectionEntry { tag: *tag, offset: offset as u64, len: data.len() as u64, _pad: 0 });
            offset = (offset + data.len()).next_multiple_of(ALIGN);
        }
        let header = Header { magic: self.magic, count: entries.len() as u32, _pad: 0 };
        out.write_all(bytemuck::bytes_of(&header))?;
        out.write_all(bytemuck::cast_slice(&entries))?;
        let mut pos = table_end;
        for (entry, (_, data)) in entries.iter().zip(&self.sections) {
            pad(out, entry.offset as usize - pos)?;
            out.write_all(data)?;
            pos = entry.offset as usize + data.len();
        }
        pad(out, pos.next_multiple_of(ALIGN) - pos)
    }
}

fn pad(out: &mut impl Write, n: usize) -> io::Result<()> {
    out.write_all(&[0u8; ALIGN][..n])
}

/// Writes a pod file section by section straight to disk, for files too big
/// to assemble in memory. Room for the section table is reserved up front and
/// filled in by [`PodStream::finish`]; sections follow in the order written.
pub struct PodStream {
    file: std::fs::File,
    magic: [u8; 8],
    capacity: usize,
    entries: Vec<SectionEntry>,
    buf: Vec<u8>,
    /// Bytes in the file, not counting those still buffered.
    flushed: u64,
    /// The section being written: its tag and where it starts.
    open: Option<([u8; 8], u64)>,
}

const STREAM_BUFFER: usize = 8 << 20;

impl PodStream {
    /// Create the file, with room for up to `capacity` sections.
    pub fn create(path: &std::path::Path, magic: [u8; 8], capacity: usize) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        let reserved = (size_of::<Header>() + capacity * size_of::<SectionEntry>()).next_multiple_of(ALIGN);
        let mut s = Self {
            file,
            magic,
            capacity,
            entries: Vec::new(),
            buf: Vec::with_capacity(STREAM_BUFFER),
            flushed: 0,
            open: None,
        };
        s.buf.resize(reserved, 0);
        Ok(s)
    }

    /// Bytes written so far.
    pub fn position(&self) -> u64 {
        self.flushed + self.buf.len() as u64
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.write_all(&self.buf)?;
        self.flushed += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    /// Start a section, aligned; returns its offset in the file.
    pub fn begin(&mut self, name: &str) -> io::Result<u64> {
        assert!(self.open.is_none(), "section {name} begun inside another");
        assert!(self.entries.len() < self.capacity, "too many sections");
        let at = self.position().next_multiple_of(ALIGN as u64);
        self.write(&[0u8; ALIGN][..(at - self.position()) as usize])?;
        self.open = Some((tag(name), at));
        Ok(at)
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.buf.len() + bytes.len() > STREAM_BUFFER {
            self.flush()?;
        }
        if bytes.len() >= STREAM_BUFFER {
            self.file.write_all(bytes)?;
            self.flushed += bytes.len() as u64;
        } else {
            self.buf.extend_from_slice(bytes);
        }
        Ok(())
    }

    pub fn end(&mut self) -> io::Result<()> {
        let (tag, offset) = self.open.take().expect("no section begun");
        self.entries.push(SectionEntry { tag, offset, len: self.position() - offset, _pad: 0 });
        Ok(())
    }

    /// Room for `len` bytes, left zero: to write in place later, through
    /// [`file`](Self::file).
    pub fn reserve(&mut self, len: u64) -> io::Result<()> {
        use std::io::{Seek, SeekFrom};
        self.flush()?;
        self.flushed += len;
        self.file.set_len(self.flushed)?;
        self.file.seek(SeekFrom::Start(self.flushed))?;
        Ok(())
    }

    /// A whole section at once.
    pub fn add<T: NoUninit>(&mut self, name: &str, data: &[T]) -> io::Result<()> {
        self.begin(name)?;
        self.write(bytemuck::cast_slice(data))?;
        self.end()
    }

    /// A section copied from a file, such as one staged while another
    /// section was being streamed.
    pub fn add_file(&mut self, name: &str, path: &std::path::Path) -> io::Result<()> {
        self.begin(name)?;
        self.flush()?;
        let mut from = std::fs::File::open(path)?;
        self.flushed += io::copy(&mut from, &mut self.file)?;
        self.end()
    }

    /// The file, everything written so far in it: for writing in place
    /// what a section was given room for.
    pub fn file(&mut self) -> io::Result<&std::fs::File> {
        self.flush()?;
        Ok(&self.file)
    }

    /// Read back bytes already written at `offset`.
    pub fn read_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        if offset + out.len() as u64 > self.flushed {
            self.flush()?;
        }
        self.file.read_exact_at(out, offset)
    }

    /// Write the header and section table.
    pub fn finish(mut self) -> io::Result<()> {
        assert!(self.open.is_none(), "unfinished section");
        let end = self.position().next_multiple_of(ALIGN as u64);
        self.write(&[0u8; ALIGN][..(end - self.position()) as usize])?;
        self.flush()?;
        use std::os::unix::fs::FileExt;
        let header = Header { magic: self.magic, count: self.entries.len() as u32, _pad: 0 };
        self.file.write_all_at(bytemuck::bytes_of(&header), 0)?;
        self.file.write_all_at(bytemuck::cast_slice(&self.entries), size_of::<Header>() as u64)?;
        self.file.sync_data()
    }
}

/// Borrowed view of a pod file's bytes.
pub struct PodReader<'a> {
    bytes: &'a [u8],
    entries: &'a [SectionEntry],
}

impl<'a> PodReader<'a> {
    pub fn new(bytes: &'a [u8], magic: [u8; 8]) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        if bytes.len() < size_of::<Header>() || !(bytes.as_ptr() as usize).is_multiple_of(ALIGN) {
            return Err(bad("pod file too short or misaligned"));
        }
        let header: Header = *bytemuck::from_bytes(&bytes[..size_of::<Header>()]);
        if header.magic != magic {
            return Err(bad("bad magic"));
        }
        let end = size_of::<Header>() + header.count as usize * size_of::<SectionEntry>();
        let entries: &[SectionEntry] = bytemuck::cast_slice(bytes.get(size_of::<Header>()..end).ok_or_else(|| bad("truncated table"))?);
        for e in entries {
            let end = e.offset.checked_add(e.len);
            if !(e.offset as usize).is_multiple_of(ALIGN) || end.is_none_or(|end| end > bytes.len() as u64) {
                return Err(bad("section out of range"));
            }
        }
        Ok(Self { bytes, entries })
    }

    pub fn bytes(&self, name: &str) -> &'a [u8] {
        let t = tag(name);
        self.entries
            .iter()
            .find(|e| e.tag == t)
            .map(|e| &self.bytes[e.offset as usize..(e.offset + e.len) as usize])
            .unwrap_or(&[])
    }

    /// A section as records; an error if it isn't whole records.
    pub fn get<T: AnyBitPattern>(&self, name: &str) -> io::Result<&'a [T]> {
        let bytes = self.bytes(name);
        // An absent section's empty slice needn't be aligned for T.
        if bytes.is_empty() {
            return Ok(&[]);
        }
        bytemuck::try_cast_slice(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("section {name} isn't whole records")))
    }
}
