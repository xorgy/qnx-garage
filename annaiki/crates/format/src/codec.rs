//! Storage transform for tile payloads.
//!
//! GPU-ready geometry is nearly incompressible as is: quantized coordinates
//! look random byte by byte. Before compression, each point stream and index
//! array is delta coded (wrapping, so exactly reversible, breaks included)
//! and split into byte planes, which turns neighbouring points into runs of
//! small low bytes and near-constant high bytes. Decoding undoes this in the
//! loader's scratch buffer, which stays in cache, before the one copy into
//! GPU memory, so the layout the GPU reads is unchanged.

use crate::tile::TileView;

/// Apply the transform to a payload in place. `scratch` is reused.
pub fn encode(payload: &mut [u8], scratch: &mut Vec<u8>) {
    for (offset, len, stride) in regions(payload) {
        let r = &mut payload[offset..offset + len];
        delta(r, stride, true);
        shuffle(r, scratch);
    }
}

/// Undo [`encode`] in place.
pub fn decode(payload: &mut [u8], scratch: &mut Vec<u8>) {
    for (offset, len, stride) in regions(payload) {
        let r = &mut payload[offset..offset + len];
        unshuffle(r, scratch);
        delta(r, stride, false);
    }
}

/// Byte ranges to transform and their element stride in u16s: 2 for point
/// streams (x and y are separate channels), 1 for index arrays.
fn regions(payload: &[u8]) -> Vec<(usize, usize, usize)> {
    // The header and batch table are never transformed, so they parse here.
    let Some(view) = TileView::new(payload) else { return Vec::new() };
    let mut v = Vec::with_capacity(view.batches.len() * 2);
    for b in view.batches {
        v.push((b.points_offset as usize, b.point_count as usize * 4, 2));
        if b.index_count > 0 {
            v.push((b.index_offset as usize, b.index_count as usize * 2, 1));
        }
    }
    v
}

/// Wrapping delta (forward) or prefix sum (inverse) over u16 channels.
fn delta(bytes: &mut [u8], stride: usize, forward: bool) {
    let n = bytes.len() / 2;
    let mut prev = [0u16; 2];
    for i in 0..n {
        let c = i % stride;
        let v = u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]);
        let out = if forward {
            let d = v.wrapping_sub(prev[c]);
            prev[c] = v;
            d
        } else {
            let s = v.wrapping_add(prev[c]);
            prev[c] = s;
            s
        };
        bytes[2 * i..2 * i + 2].copy_from_slice(&out.to_le_bytes());
    }
}

/// Low bytes first, then high bytes.
fn shuffle(bytes: &mut [u8], scratch: &mut Vec<u8>) {
    let n = bytes.len() / 2;
    scratch.clear();
    scratch.extend(bytes.iter().step_by(2));
    scratch.extend(bytes.iter().skip(1).step_by(2));
    bytes[..2 * n].copy_from_slice(&scratch[..2 * n]);
}

fn unshuffle(bytes: &mut [u8], scratch: &mut Vec<u8>) {
    let n = bytes.len() / 2;
    scratch.clear();
    scratch.extend_from_slice(&bytes[..2 * n]);
    let (lo, hi) = scratch.split_at(n);
    for i in 0..n {
        bytes[2 * i] = lo[i];
        bytes[2 * i + 1] = hi[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::{BREAK, Batch, KIND_FILL, MAGIC, TileHeader};

    #[test]
    fn roundtrip() {
        let points: Vec<[i16; 2]> = vec![[10, 20], [12, 25], [BREAK, BREAK], [-300, 9000], [-298, 9001]];
        let indices: Vec<u16> = vec![0, 1, 3, 4, 3, 1];
        let tables = (size_of::<TileHeader>() + size_of::<Batch>()) as u32;
        let points_offset = tables;
        let index_offset = points_offset + 32;
        let size = index_offset + 16;
        let header = TileHeader { magic: MAGIC, batch_count: 1, size, gpu_size: size, labels_offset: size, ..Default::default() };
        let batch = Batch {
            kind: KIND_FILL,
            points_offset,
            point_count: points.len() as u32,
            index_offset,
            index_count: indices.len() as u32,
            ..Default::default()
        };
        let mut payload = vec![0u8; size as usize];
        payload[..32].copy_from_slice(bytemuck::bytes_of(&header));
        payload[32..64].copy_from_slice(bytemuck::bytes_of(&batch));
        payload[points_offset as usize..][..20].copy_from_slice(bytemuck::cast_slice(&points));
        payload[index_offset as usize..][..12].copy_from_slice(bytemuck::cast_slice(&indices));
        let original = payload.clone();
        let mut scratch = Vec::new();
        encode(&mut payload, &mut scratch);
        assert_ne!(payload, original);
        decode(&mut payload, &mut scratch);
        assert_eq!(payload, original);

        // Points said to run past the geometry's end: no tile, and left be.
        let cut = Batch { point_count: 1 << 30, ..batch };
        payload[32..64].copy_from_slice(bytemuck::bytes_of(&cut));
        let corrupt = payload.clone();
        assert!(TileView::new(&payload).is_none());
        decode(&mut payload, &mut scratch);
        assert_eq!(payload, corrupt);
    }
}
