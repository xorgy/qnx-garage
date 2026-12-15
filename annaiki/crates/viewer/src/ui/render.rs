//! The interface on the GPU: one pipeline drawing boxes, shadows, arcs
//! and glyphs in the order they were painted, over the map and its labels.
//! The glyph atlas lives on the GPU too; what a frame added to it is copied
//! up before the frame's drawing starts.

use super::font::Atlas;
use crate::gpu::{Gpu, MappedBuffer};
use crate::render::FRAMES_IN_FLIGHT;
use crate::target::{Image, range};
use ash::vk;
use bytemuck::{Pod, Zeroable};

pub const KIND_BOX: u32 = 0;
pub const KIND_GLYPH: u32 = 1;
pub const KIND_SHADOW: u32 = 2;
pub const KIND_ARC: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct UiInstance {
    pub rect: [f32; 4],
    pub aux: [f32; 4],
    pub clip: [f32; 4],
    pub color: u32,
    pub border_color: u32,
    pub radius: f32,
    pub border: f32,
    pub kind: u32,
    pub _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Push {
    instances: u64,
    viewport: [f32; 2],
    atlas_size: [f32; 2],
}

const MAX_INSTANCES: usize = 16384;

pub struct UiRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    sampler: vk::Sampler,
    atlas: Image,
    atlas_size: u32,
    /// The atlas has been laid out for sampling at least once.
    ready: bool,
    staging: MappedBuffer,
    instances: MappedBuffer,
    counts: [u32; FRAMES_IN_FLIGHT],
    /// Rows to copy up before this slot's frame draws.
    upload: [Option<(u32, u32)>; FRAMES_IN_FLIGHT],
}

impl UiRenderer {
    pub fn new(gpu: &Gpu, atlas_size: u32, color_format: vk::Format) -> Self {
        let d = &gpu.device;
        let atlas = Image::new(
            gpu,
            vk::Format::R8_UNORM,
            vk::Extent2D { width: atlas_size, height: atlas_size },
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        );
        let staging = gpu.mapped_buffer(FRAMES_IN_FLIGHT as u64 * (atlas_size * atlas_size) as u64, vk::BufferUsageFlags::TRANSFER_SRC);
        let instances = gpu.mapped_buffer((FRAMES_IN_FLIGHT * MAX_INSTANCES * size_of::<UiInstance>()) as u64, vk::BufferUsageFlags::STORAGE_BUFFER);
        let sampler = unsafe {
            d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
            .unwrap()
        };
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let set_layout = unsafe { d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None).unwrap() };
        let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 1 }];
        let pool = unsafe { d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None).unwrap() };
        let set = unsafe { d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set_layout])).unwrap()[0] };
        let image_info = [vk::DescriptorImageInfo::default().sampler(sampler).image_view(atlas.view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        unsafe {
            d.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default().dst_set(set).dst_binding(0).descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&image_info)],
                &[],
            )
        };
        let push = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT).size(size_of::<Push>() as u32)];
        let layout = unsafe {
            d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&[set_layout]).push_constant_ranges(&push), None).unwrap()
        };
        let pipeline = crate::labels::overlay_pipeline(
            d,
            layout,
            include_bytes!(concat!(env!("OUT_DIR"), "/ui.vert.spv")),
            include_bytes!(concat!(env!("OUT_DIR"), "/ui.frag.spv")),
            color_format,
        );
        UiRenderer { layout, pipeline, set_layout, pool, set, sampler, atlas, atlas_size, ready: false, staging, instances, counts: [0; FRAMES_IN_FLIGHT], upload: [None; FRAMES_IN_FLIGHT] }
    }

    /// Take this frame's instances, and what the atlas gained.
    pub fn set(&mut self, slot: usize, instances: &[UiInstance], atlas: &mut Atlas) {
        let n = instances.len().min(MAX_INSTANCES);
        unsafe {
            let dst = self.instances.ptr.add(slot * MAX_INSTANCES * size_of::<UiInstance>());
            std::ptr::copy_nonoverlapping(bytemuck::cast_slice::<_, u8>(&instances[..n]).as_ptr(), dst, n * size_of::<UiInstance>());
        }
        self.counts[slot] = n as u32;
        // The first frame takes the whole atlas, laying it out.
        let rows = if self.ready { atlas.dirty.take() } else { Some((0, self.atlas_size)) };
        atlas.dirty = None;
        if let Some((y0, y1)) = rows {
            let w = self.atlas_size as usize;
            let base = slot * w * w;
            unsafe {
                std::ptr::copy_nonoverlapping(atlas.pixels[y0 as usize * w..y1 as usize * w].as_ptr(), self.staging.ptr.add(base + y0 as usize * w), (y1 - y0) as usize * w);
            }
            self.upload[slot] = Some(match self.upload[slot] {
                None => (y0, y1),
                Some((a, b)) => (a.min(y0), b.max(y1)),
            });
        }
    }

    /// Copy what the atlas gained up, before the frame's rendering begins.
    pub fn prepare(&mut self, d: &ash::Device, cmd: vk::CommandBuffer, slot: usize) {
        let Some((y0, y1)) = self.upload[slot].take() else { return };
        let w = self.atlas_size;
        let old = if self.ready { vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL } else { vk::ImageLayout::UNDEFINED };
        let barrier = |old, new, src_stage, src, dst_stage, dst| {
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(src_stage)
                .src_access_mask(src)
                .dst_stage_mask(dst_stage)
                .dst_access_mask(dst)
                .old_layout(old)
                .new_layout(new)
                .image(self.atlas.image)
                .subresource_range(range(vk::ImageAspectFlags::COLOR))
        };
        unsafe {
            // After earlier frames' sampling, before this one's.
            d.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[barrier(
                    old,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::PipelineStageFlags2::FRAGMENT_SHADER,
                    vk::AccessFlags2::NONE,
                    vk::PipelineStageFlags2::COPY,
                    vk::AccessFlags2::TRANSFER_WRITE,
                )]),
            );
            d.cmd_copy_buffer_to_image(
                cmd,
                self.staging.buffer,
                self.atlas.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::BufferImageCopy::default()
                    .buffer_offset((slot as u64 * (w * w) as u64) + (y0 * w) as u64)
                    .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                    .image_offset(vk::Offset3D { x: 0, y: y0 as i32, z: 0 })
                    .image_extent(vk::Extent3D { width: w, height: y1 - y0, depth: 1 })],
            );
            d.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[barrier(
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::PipelineStageFlags2::COPY,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::PipelineStageFlags2::FRAGMENT_SHADER,
                    vk::AccessFlags2::SHADER_SAMPLED_READ,
                )]),
            );
        }
        self.ready = true;
    }

    pub fn record(&self, d: &ash::Device, cmd: vk::CommandBuffer, slot: usize, viewport: [f32; 2]) {
        let n = self.counts[slot];
        if n == 0 || !self.ready {
            return;
        }
        let push = Push {
            instances: self.instances.address + (slot * MAX_INSTANCES * size_of::<UiInstance>()) as u64,
            viewport,
            atlas_size: [self.atlas_size as f32; 2],
        };
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.set], &[]);
            d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT, 0, bytemuck::bytes_of(&push));
            d.cmd_draw(cmd, 6 * n, 1, 0, 0);
        }
    }

    pub fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_sampler(self.sampler, None);
        }
        self.atlas.destroy(d);
        self.staging.destroy(d);
        self.instances.destroy(d);
    }
}
