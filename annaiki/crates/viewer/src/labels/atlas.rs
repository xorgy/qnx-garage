//! Working-set SDF residency. Glyph slots/metrics stay those of the archive.
//!
//! Appending needs only the missing texels. When the shelves fill, repack the
//! current frame's complete set, including panel glyphs. If that set cannot fit,
//! use the original atlas. Neither path drops a glyph or waits for the queue.
use super::GlyphRect;
use crate::{
    gpu::{Gpu, MappedBuffer},
    render::FRAMES_IN_FLIGHT,
    target::{Image, range},
};
use annaiki_format::font::{FontHeader, GlyphInfo};
use ash::vk;

const SIDE: u32 = 2048;
const STAGING_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy)]
struct Entry {
    xy: [u32; 2],
    generation: u64,
}
#[derive(Clone, Copy)]
struct Copy {
    source: [u16; 4],
    dest: [u32; 2],
}

struct Layout {
    source: [u32; 2],
    extent: [u32; 2],
    full: bool,
    full_upload: bool,
    entries: Vec<Option<Entry>>,
    needed: Vec<usize>,
    seen: Vec<bool>,
    copies: Vec<Copy>,
    cursor: [u32; 2],
    row: u32,
    generation: u64,
}
impl Layout {
    fn new(source: [u32; 2], infos: &[GlyphInfo]) -> Self {
        let full = u64::from(source[0]) * u64::from(source[1]) <= u64::from(SIDE) * u64::from(SIDE);
        let mut layout = Self {
            source,
            extent: if full { source } else { [SIDE; 2] },
            full,
            full_upload: full,
            entries: vec![None; infos.len()],
            needed: Vec::new(),
            seen: vec![false; infos.len()],
            copies: Vec::new(),
            cursor: [0; 2],
            row: 0,
            generation: 0,
        };
        if full {
            layout.use_source(infos);
        }
        layout
    }
    fn use_source(&mut self, infos: &[GlyphInfo]) {
        self.full = true;
        self.full_upload = true;
        self.extent = self.source;
        self.copies.clear();
        self.generation += 1;
        for (entry, info) in self.entries.iter_mut().zip(infos) {
            *entry = Some(Entry { xy: [info.rect[0] as u32, info.rect[1] as u32], generation: self.generation });
        }
    }
    fn insert(&mut self, slot: usize, info: &GlyphInfo) -> bool {
        let [_, _, w, h] = info.rect;
        let xy = if w == 0 || h == 0 {
            [0; 2]
        } else {
            let (w, h) = (u32::from(w) + 2, u32::from(h) + 2);
            if w > self.extent[0] || h > self.extent[1] {
                return false;
            }
            if self.cursor[0] + w > self.extent[0] {
                self.cursor[0] = 0;
                self.cursor[1] += self.row;
                self.row = 0;
            }
            if self.cursor[1] + h > self.extent[1] {
                return false;
            }
            let dest = self.cursor;
            self.cursor[0] += w;
            self.row = self.row.max(h);
            self.copies.push(Copy { source: info.rect, dest });
            [dest[0] + 1, dest[1] + 1]
        };
        self.generation += 1;
        self.entries[slot] = Some(Entry { xy, generation: self.generation });
        true
    }
    fn frame(&mut self, infos: &[GlyphInfo], slots: impl Iterator<Item = usize>) {
        for &slot in &self.needed {
            self.seen[slot] = false;
        }
        self.needed.clear();
        for slot in slots {
            if !self.seen[slot] {
                self.seen[slot] = true;
                self.needed.push(slot);
            }
        }
        if self.full || self.needed.iter().all(|&s| self.entries[s].is_some()) {
            return;
        }
        // Taller rectangles first limits shelf waste, especially for signs.
        self.needed.sort_unstable_by_key(|&s| std::cmp::Reverse((infos[s].rect[3], infos[s].rect[2])));
        for i in 0..self.needed.len() {
            let slot = self.needed[i];
            if self.entries[slot].is_none() && !self.insert(slot, &infos[slot]) {
                // All currently needed glyphs are pinned before this repack.
                self.entries.fill(None);
                self.copies.clear();
                self.cursor = [0; 2];
                self.row = 0;
                for j in 0..self.needed.len() {
                    let slot = self.needed[j];
                    if !self.insert(slot, &infos[slot]) {
                        self.use_source(infos);
                        return;
                    }
                }
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "atlas/gpu_test.rs"]
mod gpu_test;

struct Texture {
    image: Image,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    extent: [u32; 2],
    initialized: bool,
}
impl Texture {
    fn new(gpu: &Gpu, extent: [u32; 2], set_layout: vk::DescriptorSetLayout, sampler: vk::Sampler) -> Self {
        let image = Image::new(
            gpu,
            vk::Format::R8_UNORM,
            vk::Extent2D { width: extent[0], height: extent[1] },
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        );
        unsafe {
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 1 }];
            let pool =
                gpu.device.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None).unwrap();
            let set = gpu
                .device
                .allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set_layout]))
                .unwrap()[0];
            let info = [vk::DescriptorImageInfo::default()
                .sampler(sampler)
                .image_view(image.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            gpu.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                    .image_info(&info)],
                &[],
            );
            Self { image, pool, set, extent, initialized: false }
        }
    }
    fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_descriptor_pool(self.pool, None);
        }
        self.image.destroy(device);
    }
}

pub(super) struct Atlas {
    layout: Layout,
    texture: Texture,
    set_layout: vk::DescriptorSetLayout,
    sampler: vk::Sampler,
    rects: MappedBuffer,
    versions: [Vec<u64>; FRAMES_IN_FLIGHT],
    stride: usize,
    staging: [MappedBuffer; FRAMES_IN_FLIGHT],
    bulk: [Option<MappedBuffer>; FRAMES_IN_FLIGHT],
    retired: [Vec<Texture>; FRAMES_IN_FLIGHT],
    regions: Vec<vk::BufferImageCopy>,
}
impl Atlas {
    pub(super) fn new(gpu: &Gpu, font: FontHeader, infos: &[GlyphInfo], set_layout: vk::DescriptorSetLayout, sampler: vk::Sampler) -> Self {
        let layout = Layout::new([font.width.max(1), font.height.max(1)], infos);
        // Each slot has its own rect table: CPU writes never race old draws.
        let stride = (infos.len().max(1) * size_of::<GlyphRect>()).next_multiple_of(16);
        Self {
            texture: Texture::new(gpu, layout.extent, set_layout, sampler),
            layout,
            set_layout,
            sampler,
            rects: gpu.mapped_buffer((stride * FRAMES_IN_FLIGHT) as u64, vk::BufferUsageFlags::STORAGE_BUFFER),
            versions: std::array::from_fn(|_| vec![0; infos.len()]),
            stride,
            staging: std::array::from_fn(|_| gpu.mapped_buffer(STAGING_BYTES, vk::BufferUsageFlags::TRANSFER_SRC)),
            bulk: std::array::from_fn(|_| None),
            retired: std::array::from_fn(|_| Vec::new()),
            regions: Vec::new(),
        }
    }
    pub(super) fn upload(&mut self, slot: usize, infos: &[GlyphInfo], glyphs: impl Iterator<Item = usize>) {
        self.layout.frame(infos, glyphs);
        for &glyph in &self.layout.needed {
            let entry = self.layout.entries[glyph].unwrap();
            if self.versions[slot][glyph] == entry.generation {
                continue;
            }
            let info = &infos[glyph];
            let rect = GlyphRect {
                xy: entry.xy[0] | entry.xy[1] << 16,
                wh: u32::from(info.rect[2]) | u32::from(info.rect[3]) << 16,
                offset: u32::from(info.offset[0] as u16) | u32::from(info.offset[1] as u16) << 16,
            };
            // upload is called only after this frame slot's fence completes.
            unsafe {
                self.rects.ptr.add(slot * self.stride + glyph * size_of::<GlyphRect>()).cast::<GlyphRect>().write(rect);
            }
            self.versions[slot][glyph] = entry.generation;
        }
    }
    pub(super) fn set(&self) -> vk::DescriptorSet {
        self.texture.set
    }
    pub(super) fn rects(&self, slot: usize) -> u64 {
        self.rects.address + (slot * self.stride) as u64
    }
    pub(super) fn size(&self) -> [f32; 2] {
        self.layout.extent.map(|v| v as f32)
    }

    /// Outside rendering, on the drawing queue, after this slot's fence.
    pub(super) fn prepare(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, pixels: &[u8]) {
        let device = &gpu.device;
        for texture in self.retired[slot].drain(..) {
            texture.destroy(device);
        }
        if let Some(buffer) = self.bulk[slot].take() {
            buffer.destroy(device);
        }
        if self.texture.extent != self.layout.extent {
            let texture = Texture::new(gpu, self.layout.extent, self.set_layout, self.sampler);
            // By this slot's next fence, all older submissions have finished.
            self.retired[slot].push(std::mem::replace(&mut self.texture, texture));
        }
        let bytes = if self.layout.full_upload {
            u64::from(self.layout.source[0]) * u64::from(self.layout.source[1])
        } else {
            self.layout.copies.iter().map(|c| ((u64::from(c.source[2]) + 2) * (u64::from(c.source[3]) + 2)).next_multiple_of(4)).sum()
        };
        if bytes == 0 && self.texture.initialized {
            return;
        }
        self.regions.clear();
        if bytes > STAGING_BYTES {
            self.bulk[slot] = Some(gpu.mapped_buffer(bytes, vk::BufferUsageFlags::TRANSFER_SRC));
        }
        let staging = self.bulk[slot].as_ref().unwrap_or(&self.staging[slot]);
        if self.layout.full_upload {
            let dst = unsafe { std::slice::from_raw_parts_mut(staging.ptr, bytes as usize) };
            dst.fill(0);
            let count = pixels.len().min(dst.len());
            dst[..count].copy_from_slice(&pixels[..count]);
            self.regions.push(region(0, [0, 0], self.layout.source));
        } else {
            let mut offset = 0;
            for copy in &self.layout.copies {
                let size = [u32::from(copy.source[2]) + 2, u32::from(copy.source[3]) + 2];
                let count = size[0] as usize * size[1] as usize;
                let dst = unsafe { std::slice::from_raw_parts_mut(staging.ptr.add(offset), count) };
                copy_glyph(pixels, self.layout.source[0] as usize, copy.source, dst);
                self.regions.push(region(offset as u64, copy.dest, size));
                offset += count.next_multiple_of(4);
            }
        }
        unsafe {
            let to_copy = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(if self.texture.initialized {
                    vk::PipelineStageFlags2::FRAGMENT_SHADER
                } else {
                    vk::PipelineStageFlags2::NONE
                })
                .src_access_mask(if self.texture.initialized { vk::AccessFlags2::SHADER_SAMPLED_READ } else { vk::AccessFlags2::NONE })
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(if self.texture.initialized { vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL } else { vk::ImageLayout::UNDEFINED })
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .image(self.texture.image.image)
                .subresource_range(range(vk::ImageAspectFlags::COLOR));
            device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&[to_copy]));
            if !self.regions.is_empty() {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    staging.buffer,
                    self.texture.image.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &self.regions,
                );
            }
            let to_sample = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .image(self.texture.image.image)
                .subresource_range(range(vk::ImageAspectFlags::COLOR));
            device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&[to_sample]));
        }
        self.layout.full_upload = false;
        self.layout.copies.clear();
        self.texture.initialized = true;
    }
    pub(super) fn destroy(&self, device: &ash::Device) {
        self.texture.destroy(device);
        for textures in &self.retired {
            for texture in textures {
                texture.destroy(device);
            }
        }
        for buffer in self.bulk.iter().flatten() {
            buffer.destroy(device);
        }
        for buffer in &self.staging {
            buffer.destroy(device);
        }
        self.rects.destroy(device);
    }
}
fn region(offset: u64, xy: [u32; 2], wh: [u32; 2]) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .buffer_offset(offset)
        .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
        .image_offset(vk::Offset3D { x: xy[0] as i32, y: xy[1] as i32, z: 0 })
        .image_extent(vk::Extent3D { width: wh[0], height: wh[1], depth: 1 })
}
fn copy_glyph(source: &[u8], stride: usize, rect: [u16; 4], dst: &mut [u8]) {
    let [x, y, w, h] = rect.map(usize::from);
    let pitch = w + 2;
    dst.fill(0); // Keep bilinear filtering away from neighbouring glyphs.
    for row in 0..h {
        let src = (y + row) * stride + x;
        dst[(row + 1) * pitch + 1..(row + 1) * pitch + 1 + w].copy_from_slice(&source[src..src + w]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn glyph(w: u16, h: u16) -> GlyphInfo {
        GlyphInfo { rect: [0, 0, w, h], ..Default::default() }
    }
    #[test]
    fn warm_frames_upload_nothing_and_missing_glyphs_append() {
        let infos = vec![glyph(40, 40); 4];
        let mut atlas = Layout::new([8192, 4096], &infos);
        atlas.frame(&infos, [0, 1, 0].into_iter());
        assert_eq!(atlas.copies.len(), 2);
        let first = atlas.entries[0].unwrap();
        atlas.copies.clear();
        atlas.frame(&infos, [1, 0].into_iter());
        assert!(atlas.copies.is_empty());
        assert_eq!(atlas.entries[0].unwrap().generation, first.generation);
        atlas.frame(&infos, [2, 1].into_iter());
        assert_eq!(atlas.copies.len(), 1);
        assert_eq!(atlas.entries[1].unwrap().xy, [43, 1]);
    }
    #[test]
    fn compaction_pins_the_complete_current_frame() {
        let infos = vec![glyph(60, 60); 4];
        let mut atlas = Layout::new([8192, 4096], &infos);
        atlas.extent = [128, 64];
        atlas.frame(&infos, [0, 1].into_iter());
        let generation = atlas.entries[1].unwrap().generation;
        atlas.copies.clear();
        atlas.frame(&infos, [1, 2].into_iter());
        assert!(!atlas.full);
        assert!(atlas.entries[0].is_none());
        assert!(atlas.entries[1].unwrap().generation > generation);
        assert!(atlas.entries[2].is_some());
        assert_eq!(atlas.copies.len(), 2);
    }
    #[test]
    fn oversized_working_set_falls_back_without_losing_glyphs() {
        let infos = vec![glyph(100, 100); 4];
        let mut atlas = Layout::new([8192, 4096], &infos);
        atlas.extent = [128, 128];
        atlas.frame(&infos, [0, 1].into_iter());
        assert!(atlas.full && atlas.full_upload);
        assert_eq!(atlas.extent, [8192, 4096]);
        assert!(atlas.entries.iter().all(Option::is_some));
    }
    #[test]
    fn copy_keeps_source_texels_and_a_zero_gutter() {
        let mut dst = [255; 16];
        copy_glyph(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 3, [1, 1, 2, 2], &mut dst);
        assert_eq!(dst, [0, 0, 0, 0, 0, 5, 6, 0, 0, 8, 9, 0, 0, 0, 0, 0]);
    }
}
