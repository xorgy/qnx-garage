//! Run explicitly on a Vulkan device, including with synchronization validation.
use super::*;
use crate::labels::{GlyphInstance, PASS_FILLS, Push, overlay_pipeline_options};

#[test]
#[ignore = "requires a Vulkan GPU"]
fn repack_and_fallback_with_frames_in_flight() {
    let gpu = Gpu::new(false);
    eprintln!("atlas synchronization test: {}", gpu.name);
    let d = &gpu.device;
    let extent = vk::Extent2D { width: 64, height: 64 };
    let mut pixels = vec![0; 4096 * 2048];
    let infos: Vec<_> = [255, 128, 0]
        .into_iter()
        .enumerate()
        .map(|(i, value)| {
            let x = 10 + i * 10;
            for y in 10..12 {
                pixels[y * 4096 + x..y * 4096 + x + 2].fill(value);
            }
            GlyphInfo { rect: [x as u16, 10, 2, 2], ..Default::default() }
        })
        .collect();
    unsafe {
        let sampler = d
            .create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
            .unwrap();
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let set_layout = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None).unwrap();
        let mut atlas = Atlas::new(&gpu, FontHeader { width: 4096, height: 2048, ..Default::default() }, &infos, set_layout, sampler);
        // One glyph fits; a second forces repacking, and a pair forces fallback.
        atlas.layout.extent = [4, 4];
        let stages = vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT;
        let push = [vk::PushConstantRange::default().stage_flags(stages).size(size_of::<Push>() as u32)];
        let layout = d
            .create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&[set_layout]).push_constant_ranges(&push), None)
            .unwrap();
        let pipeline = overlay_pipeline_options(
            d,
            layout,
            include_bytes!(concat!(env!("OUT_DIR"), "/text.vert.spv")),
            include_bytes!(concat!(env!("OUT_DIR"), "/text.frag.spv")),
            vk::Format::B8G8R8A8_UNORM,
            vk::PrimitiveTopology::TRIANGLE_STRIP,
            Some(PASS_FILLS),
        );
        let colors: Vec<_> = (0..FRAMES_IN_FLIGHT)
            .map(|_| {
                Image::new(
                    &gpu,
                    vk::Format::B8G8R8A8_UNORM,
                    extent,
                    vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
                    vk::ImageAspectFlags::COLOR,
                )
            })
            .collect();
        let depths: Vec<_> = (0..FRAMES_IN_FLIGHT).map(|_| Image::depth(&gpu, extent)).collect();
        let instances: Vec<_> = (0..FRAMES_IN_FLIGHT)
            .map(|_| gpu.mapped_buffer(size_of::<GlyphInstance>() as u64, vk::BufferUsageFlags::STORAGE_BUFFER))
            .collect();
        let readbacks: Vec<_> = (0..FRAMES_IN_FLIGHT).map(|_| gpu.mapped_buffer(64 * 64 * 4, vk::BufferUsageFlags::TRANSFER_DST)).collect();
        let pool = d
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(gpu.queue_family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .unwrap();
        let cmds = d
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(FRAMES_IN_FLIGHT as u32),
            )
            .unwrap();
        let fences: Vec<_> = (0..FRAMES_IN_FLIGHT)
            .map(|_| d.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None).unwrap())
            .collect();
        let mut expected = [None; FRAMES_IN_FLIGHT];
        let check = |slot: usize, value: u8| {
            let bytes = std::slice::from_raw_parts(readbacks[slot].ptr, 64 * 64 * 4);
            for &channel in &bytes[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 3] {
                assert!(channel.abs_diff(value) <= 2, "slot {slot}: expected {value}, got {channel}");
            }
        };
        for (frame, (needed, glyph, value)) in
            [(vec![0], 0, 255), (vec![1], 1, 208), (vec![0, 1], 0, 255), (vec![2], 2, 0), (vec![1], 1, 208)].into_iter().enumerate()
        {
            let slot = frame % FRAMES_IN_FLIGHT;
            d.wait_for_fences(&[fences[slot]], true, u64::MAX).unwrap();
            if let Some(value) = expected[slot] {
                check(slot, value);
            }
            d.reset_fences(&[fences[slot]]).unwrap();
            d.reset_command_buffer(cmds[slot], vk::CommandBufferResetFlags::empty()).unwrap();
            atlas.upload(slot, &infos, needed.into_iter());
            instances[slot].ptr.cast::<GlyphInstance>().write(GlyphInstance {
                pos: [16.0, 16.0],
                dir: [1.0, 0.0],
                scale: 16.0,
                glyph,
                fill: u32::MAX,
                halo: 0,
            });
            let cmd = cmds[slot];
            d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
            atlas.prepare(&gpu, cmd, slot, &pixels);
            let images = [
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .image(colors[slot].image)
                    .subresource_range(range(vk::ImageAspectFlags::COLOR)),
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
                    .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                    .image(depths[slot].image)
                    .subresource_range(range(vk::ImageAspectFlags::DEPTH)),
            ];
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&images));
            let colors_info = [vk::RenderingAttachmentInfo::default()
                .image_view(colors[slot].view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [0.0; 4] } })];
            let depth_info = vk::RenderingAttachmentInfo::default()
                .image_view(depths[slot].view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::DONT_CARE)
                .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } });
            d.cmd_begin_rendering(
                cmd,
                &vk::RenderingInfo::default()
                    .render_area(vk::Rect2D { extent, ..Default::default() })
                    .layer_count(1)
                    .color_attachments(&colors_info)
                    .depth_attachment(&depth_info),
            );
            d.cmd_set_viewport(cmd, 0, &[vk::Viewport { width: 64.0, height: 64.0, max_depth: 1.0, ..Default::default() }]);
            d.cmd_set_scissor(cmd, 0, &[vk::Rect2D { extent, ..Default::default() }]);
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, layout, 0, &[atlas.set()], &[]);
            d.cmd_push_constants(
                cmd,
                layout,
                stages,
                0,
                bytemuck::bytes_of(&Push {
                    instances: instances[slot].address,
                    rects: atlas.rects(slot),
                    viewport: [64.0; 2],
                    atlas_size: atlas.size(),
                    spread: 5.0,
                    shield_spread: 5.0,
                }),
            );
            d.cmd_draw(cmd, 4, 1, 0, 0);
            d.cmd_end_rendering(cmd);
            let to_copy = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .image(colors[slot].image)
                .subresource_range(range(vk::ImageAspectFlags::COLOR));
            d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&[to_copy]));
            d.cmd_copy_image_to_buffer(
                cmd,
                colors[slot].image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                readbacks[slot].buffer,
                &[region(0, [0, 0], [64, 64])],
            );
            d.end_command_buffer(cmd).unwrap();
            d.queue_submit2(
                gpu.queue,
                &[vk::SubmitInfo2::default().command_buffer_infos(&[vk::CommandBufferSubmitInfo::default().command_buffer(cmd)])],
                fences[slot],
            )
            .unwrap();
            expected[slot] = Some(value);
        }
        d.queue_wait_idle(gpu.queue).unwrap();
        for (slot, value) in expected.into_iter().enumerate() {
            if let Some(value) = value {
                check(slot, value);
            }
        }
        assert!(atlas.layout.full);
        for image in colors.iter().chain(&depths) {
            image.destroy(d);
        }
        for buffer in instances.iter().chain(&readbacks) {
            buffer.destroy(d);
        }
        for fence in fences {
            d.destroy_fence(fence, None);
        }
        d.destroy_command_pool(pool, None);
        d.destroy_pipeline(pipeline, None);
        d.destroy_pipeline_layout(layout, None);
        atlas.destroy(d);
        d.destroy_sampler(sampler, None);
        d.destroy_descriptor_set_layout(set_layout, None);
    }
}
