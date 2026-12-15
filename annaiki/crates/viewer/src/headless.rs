//! Rendering without a window: a frame drawn into an image and read back.
//! Also what the window's loop draws with: the GPU timer, a frame's
//! commands, the tile store, the panels.

use crate::app::App;
use crate::camera::Camera;
use crate::gpu::{Gpu, MappedBuffer};
use crate::labels::LabelRenderer;
use crate::render::{self, FRAMES_IN_FLIGHT, Renderer, RouteLine, RouteStyle};
use crate::style::Look;
use crate::target::{Image, range};
use crate::tiles::TileStore;
use crate::ui::render::UiRenderer;
use ash::vk;
use std::path::Path;
use std::sync::Arc;

/// Arena for resident tiles. Tile payloads are a few hundred KB at most, so
/// this holds several screens' worth.
pub const ARENA_BYTES: u64 = 96 << 20;
pub const TILE_BUDGET: u64 = 64 << 20;

/// GPU timestamps around each frame's work.
pub struct Timer {
    pub pool: vk::QueryPool,
    period_ns: f64,
    /// Calibration of GPU timestamps against the pacer's clock, where the
    /// device offers it: the function, the host domain, and the last pair
    /// of readings (GPU tick, host ns) with when it was taken.
    calibrated: Option<(ash::khr::calibrated_timestamps::Device, vk::TimeDomainKHR)>,
    pair: Option<(u64, u64, u64)>,
    /// The presentation id of each slot's frame.
    pub ids: [u64; FRAMES_IN_FLIGHT],
}

/// Now on a host time domain's clock, nanoseconds.
fn domain_now(domain: vk::TimeDomainKHR) -> u64 {
    #[cfg(not(target_os = "qnx"))]
    let raw = libc::CLOCK_MONOTONIC_RAW;
    // QNX has no unadjusted clock, nor offers its time domain.
    #[cfg(target_os = "qnx")]
    let raw = libc::CLOCK_MONOTONIC;
    let clock = if domain == vk::TimeDomainKHR::CLOCK_MONOTONIC_RAW { raw } else { libc::CLOCK_MONOTONIC };
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(clock, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

impl Timer {
    pub fn new(gpu: &Gpu) -> Self {
        let props = unsafe { gpu.instance.get_physical_device_properties(gpu.physical) };
        let pool = unsafe {
            gpu.device
                .create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(2 * FRAMES_IN_FLIGHT as u32),
                    None,
                )
                .unwrap()
        };
        let calibrated = gpu.host_domain.map(|d| (ash::khr::calibrated_timestamps::Device::new(&gpu.instance, &gpu.device), d));
        Timer { pool, period_ns: props.limits.timestamp_period as f64, calibrated, pair: None, ids: [0; FRAMES_IN_FLIGHT] }
    }

    fn results(&self, d: &ash::Device, slot: usize) -> Option<[u64; 2]> {
        let mut t = [[0u64; 2]; 2];
        unsafe {
            d.get_query_pool_results(
                self.pool,
                2 * slot as u32,
                &mut t,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WITH_AVAILABILITY,
            )
            .ok()?;
        }
        (t[0][1] != 0 && t[1][1] != 0).then_some([t[0][0], t[1][0]])
    }

    /// GPU ms of the slot's last frame, once its fence has signalled.
    pub fn read(&self, d: &ash::Device, slot: usize) -> Option<f64> {
        let t = self.results(d, slot)?;
        Some(t[1].wrapping_sub(t[0]) as f64 * self.period_ns / 1e6)
    }

    /// When the slot's last frame's GPU work was done, on the pacer's clock,
    /// with the frame's presentation id; recalibrating every second or so.
    pub fn ready(&mut self, d: &ash::Device, slot: usize) -> Option<(u64, u64)> {
        let (f, domain) = self.calibrated.as_ref()?;
        let now = annaiki_pacer::present::monotonic_ns();
        if self.pair.is_none_or(|p| now > p.2 + 1_000_000_000) {
            let infos = [vk::CalibratedTimestampInfoKHR::default().time_domain(vk::TimeDomainKHR::DEVICE), vk::CalibratedTimestampInfoKHR::default().time_domain(*domain)];
            let (ts, _) = unsafe { f.get_calibrated_timestamps(&infos) }.ok()?;
            // The host domain's reading, moved onto the pacer's clock.
            let host = ts[1] as i128 + now as i128 - domain_now(*domain) as i128;
            self.pair = Some((ts[0], host.max(0) as u64, now));
        }
        let (tick, host, _) = self.pair?;
        let end = self.results(d, slot)?[1];
        let at = host as f64 + (end as i64).wrapping_sub(tick as i64) as f64 * self.period_ns;
        (at > 0.0).then_some((self.ids[slot], at as u64))
    }
}

/// Everything needed to draw a frame into a colour image.
pub struct Frame<'a> {
    pub color: vk::Image,
    pub color_view: vk::ImageView,
    pub depth: vk::Image,
    pub depth_view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub final_layout: vk::ImageLayout,
    pub tiles: &'a render::DrawSet,
    pub look: Look,
}

#[allow(clippy::too_many_arguments)]
pub fn record(
    gpu: &Gpu,
    renderer: &mut Renderer,
    labels: &mut LabelRenderer,
    timer: &Timer,
    cmd: vk::CommandBuffer,
    slot: usize,
    camera: &Camera,
    store: &TileStore,
    arena: vk::Buffer,
    f: &Frame,
    route: Option<&RouteLine>,
    ui: &mut UiRenderer,
    after: impl FnOnce(vk::CommandBuffer),
) {
    let d = &gpu.device;
    unsafe {
        d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))
            .unwrap();
        labels.prepare(gpu, cmd, slot, store);
        ui.prepare(d, cmd, slot);
        d.cmd_reset_query_pool(cmd, timer.pool, 2 * slot as u32, 2);
        d.cmd_write_timestamp2(cmd, vk::PipelineStageFlags2::TOP_OF_PIPE, timer.pool, 2 * slot as u32);
        let to_attachment = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .image(f.color)
            .subresource_range(range(vk::ImageAspectFlags::COLOR)),
            // The previous frame's depth is discarded; wait for its tests.
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
                .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
                .dst_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .image(f.depth)
                .subresource_range(range(vk::ImageAspectFlags::DEPTH))];
        d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&to_attachment));
        // Sea where the archive draws its land; else land where nothing is.
        let bg = f.look.background(store.archive().meta.flags & annaiki_format::archive::FLAG_LAND != 0);
        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(f.color_view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: bg } })];
        // Depth lives only within the pass: cleared, never stored.
        let depth = vk::RenderingAttachmentInfo::default()
            .image_view(f.depth_view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::DONT_CARE)
            .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } });
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: f.extent };
        d.cmd_begin_rendering(
            cmd,
            &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&color).depth_attachment(&depth),
        );
        d.cmd_set_viewport(
            cmd,
            0,
            &[vk::Viewport {
                x: 0.0,
                y: 0.0,
                width: f.extent.width as f32,
                height: f.extent.height as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            }],
        );
        d.cmd_set_scissor(cmd, 0, &[area]);
        renderer.record(d, cmd, slot, camera, store, arena, f.tiles, route, f.look);
        labels.record(d, cmd, slot, [f.extent.width as f32, f.extent.height as f32]);
        ui.record(d, cmd, slot, [f.extent.width as f32, f.extent.height as f32]);
        d.cmd_end_rendering(cmd);
        let to_final = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
            .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
            .dst_stage_mask(if f.final_layout == vk::ImageLayout::TRANSFER_SRC_OPTIMAL {
                vk::PipelineStageFlags2::COPY
            } else {
                vk::PipelineStageFlags2::NONE
            })
            .dst_access_mask(if f.final_layout == vk::ImageLayout::TRANSFER_SRC_OPTIMAL {
                vk::AccessFlags2::TRANSFER_READ
            } else {
                vk::AccessFlags2::NONE
            })
            .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .new_layout(f.final_layout)
            .image(f.color)
            .subresource_range(range(vk::ImageAspectFlags::COLOR))];
        d.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().image_memory_barriers(&to_final));
        after(cmd);
        d.cmd_write_timestamp2(cmd, vk::PipelineStageFlags2::BOTTOM_OF_PIPE, timer.pool, 2 * slot as u32 + 1);
        d.end_command_buffer(cmd).unwrap();
    }
}

pub fn command_buffers(gpu: &Gpu, n: u32) -> (vk::CommandPool, Vec<vk::CommandBuffer>) {
    unsafe {
        let pool = gpu
            .device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(gpu.queue_family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .unwrap();
        let cmds = gpu
            .device
            .allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(n))
            .unwrap();
        (pool, cmds)
    }
}

/// The tile archive's store, loading into an arena of its own.
pub fn open_store(gpu: &Gpu, archive: &Path, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> (Arc<MappedBuffer>, TileStore) {
    let arena = Arc::new(gpu.mapped_buffer(
        ARENA_BYTES,
        vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER,
    ));
    eprintln!("GPU: {}; tile arena {} MB, memory {:?}", gpu.name, ARENA_BYTES >> 20, arena.flags);
    let store = TileStore::open(archive, arena.clone(), TILE_BUDGET, 2, wake);
    // What frames read from the archive themselves (labels' glyphs and
    // icons, exits): where it's paged, in memory for good, so no frame waits
    // to read them.
    if store.is_paged() {
        let t0 = std::time::Instant::now();
        store.keep_sections(&["atlas", "glyphs", "font", "icons", "exits"]);
        eprintln!("archive: frames' sections kept in memory in {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    }
    (arena, store)
}

/// A frame rendered and read back.
pub struct Shot {
    /// Pixels, RGBA, rows top to bottom.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Labels placed, and their glyphs.
    pub placed: u32,
    pub glyphs: u32,
    /// Line labels with their CJK set upright.
    pub upright: u32,
    /// Each placed line label's text hash, its anchor (Web Mercator) and where
    /// it was laid on screen (px).
    pub anchors: Vec<(u32, [f64; 2], [f32; 2])>,
    /// Where each placed point label was anchored on screen (px).
    pub points: Vec<[f32; 2]>,
    pub draws: u32,
    /// Tiles drawn.
    pub tiles: usize,
    /// Median GPU and label placement ms over the timed frames.
    pub gpu_ms: f64,
    pub labels_ms: f64,
}

impl Shot {
    /// The pixel at `x`, `y` (px), RGB.
    pub fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }
}

/// A device, a tile archive and an image to draw into, `extent` px.
pub struct Headless {
    pub gpu: Gpu,
    arena: Arc<MappedBuffer>,
    pub store: TileStore,
    renderer: Renderer,
    labels: LabelRenderer,
    timer: Timer,
    route_line: RouteLine,
    color: Image,
    depth: Image,
    readback: MappedBuffer,
    pub extent: vk::Extent2D,
    pool: vk::CommandPool,
    cmds: Vec<vk::CommandBuffer>,
}

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;

/// Whether there's a Vulkan device to render with.
pub fn available() -> bool {
    let Ok(entry) = (unsafe { ash::Entry::load() }) else { return false };
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    let Ok(instance) = (unsafe { entry.create_instance(&info, None) }) else { return false };
    let any = unsafe { instance.enumerate_physical_devices() }.is_ok_and(|d| !d.is_empty());
    unsafe { instance.destroy_instance(None) };
    any
}

impl Headless {
    /// The sign assets panels are drawn from.
    pub fn signs(&self) -> &crate::signs::Signs {
        &self.labels.signs
    }

    pub fn new(archive: &Path, extent: [u32; 2]) -> Self {
        let gpu = Gpu::new(false);
        let (arena, store) = open_store(&gpu, archive, None);
        let renderer = Renderer::new(&gpu, FORMAT);
        let labels = LabelRenderer::new(&gpu, &store, FORMAT);
        let timer = Timer::new(&gpu);
        let extent = vk::Extent2D { width: extent[0], height: extent[1] };
        let color = Image::new(&gpu, FORMAT, extent, vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC, vk::ImageAspectFlags::COLOR);
        let depth = Image::depth(&gpu, extent);
        let bytes = extent.width as u64 * extent.height as u64 * 4;
        let readback = gpu.mapped_buffer(bytes, vk::BufferUsageFlags::TRANSFER_DST);
        let route_line = RouteLine::new(&gpu);
        let (pool, cmds) = command_buffers(&gpu, 1);
        Headless { gpu, arena, store, renderer, labels, timer, route_line, color, depth, readback, extent, pool, cmds }
    }

    /// Draw `app` as it stands: its tiles loaded, its labels placed, its
    /// panels and interface, the route, and the car (`vehicle`, or the one
    /// driving the route). The first frames warm caches,
    /// pipelines and clocks, and the median of the rest is reported. Then,
    /// with `sustain`, that many more frames drawn back to back without
    /// placing labels between them, so a GPU that clocks down when idle
    /// runs at the clock it would under load.
    pub fn render(&mut self, app: &mut App, vehicle: Option<([f64; 2], f64)>, sustain: usize) -> Shot {
        // A still: in the theme chosen, not part way to it.
        app.settle_look();
        app.iface.car = app.car(vehicle);
        let gpu = &self.gpu;
        let store = &mut self.store;
        let labels = &mut self.labels;
        let mut ui_renderer = UiRenderer::new(gpu, app.iface.fonts.atlas.size, FORMAT);
        let camera = app.camera;
        let extent = self.extent;
        let cover = camera.cover(&store.zooms);
        let t = std::time::Instant::now();
        loop {
            store.receive(0);
            if cover.iter().all(|&id| store.resident.contains_key(&id) || store.is_absent(id)) {
                break;
            }
            assert!(t.elapsed().as_secs() < 30, "tiles never loaded");
            store.request(&cover, 0, FRAMES_IN_FLIGHT as u64);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let set = render::draw_set(&cover, store);
            let tiles = &set.tiles;
        let resident: u64 = tiles.iter().map(|t| store.resident[t].size).sum();
        eprintln!(
            "{} tiles covered, {} drawn ({:.1} MB) after {:.1?}; zooms {:?}",
            cover.len(),
            tiles.len(),
            resident as f64 / 1e6,
            t.elapsed(),
            tiles.iter().map(|t| t.z).collect::<std::collections::BTreeSet<_>>()
        );
        let frame = Frame {
            color: self.color.image,
            color_view: self.color.view,
            depth: self.depth.image,
            depth_view: self.depth.view,
            extent,
            final_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            tiles: &set,
            look: app.look(),
        };
        let (cmd, readback, color) = (self.cmds[0], self.readback.buffer, self.color.image);
        let mut gpu_times = Vec::new();
        let mut sustained = Vec::new();
        let mut place_times = Vec::new();
        let mut lines = Vec::new();
        for pass in 0..20 + sustain {
            let cpu = std::time::Instant::now();
            if pass < 20 {
                labels.keep_clear = vehicle_box(&camera, app.car(vehicle)).into_iter().collect();
                labels.guide(app.nav.as_ref().filter(|_| app.following));
                labels.place(&camera, store, &set, 0, app.look());
                let exits = panels(app, labels);
                labels.upload(0);
                let can_follow = app.can_follow(vehicle);
                app.iface.paint(&mut ui_renderer, 0, &camera, app.nav.as_ref(), app.following, can_follow, exits.1, exits.0.as_slice(), &exits.2, 3.0 + pass as f64 * 0.05, 0.05);
                lines = route_lines(app);
                let refs: Vec<(&[[f64; 2]], RouteStyle)> = lines.iter().map(|(l, s)| (l.as_slice(), *s)).collect();
                self.route_line.set(0, &refs);
            }
            let placed = cpu.elapsed();
            let route = (!lines.is_empty()).then_some(&self.route_line);
            record(gpu, &mut self.renderer, labels, &self.timer, cmd, 0, &camera, store, self.arena.buffer, &frame, route, &mut ui_renderer, |cmd| unsafe {
                gpu.device.cmd_copy_image_to_buffer(
                    cmd,
                    color,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    readback,
                    &[vk::BufferImageCopy::default()
                        .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                        .image_extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 })],
                );
            });
            let cpu = cpu.elapsed();
            let submitted = std::time::Instant::now();
            unsafe {
                gpu.device
                    .queue_submit2(
                        gpu.queue,
                        &[vk::SubmitInfo2::default().command_buffer_infos(&[vk::CommandBufferSubmitInfo::default().command_buffer(cmd)])],
                        vk::Fence::null(),
                    )
                    .unwrap();
                gpu.device.queue_wait_idle(gpu.queue).unwrap();
            }
            let wall = submitted.elapsed();
            let gpu_ms = self.timer.read(&gpu.device, 0).unwrap_or(f64::NAN);
            if pass >= 20 {
                sustained.push(gpu_ms);
                continue;
            }
            if pass >= 4 {
                gpu_times.push(gpu_ms);
                place_times.push(placed.as_secs_f64() * 1e3);
            }
            if pass > 0 && pass < 19 {
                continue;
            }
            eprintln!(
                "frame: {} draws, {} labels ({} glyphs) placed in {:.3} ms, total {:.3} ms CPU, {:.3} ms GPU, {:.3} ms submit to idle",
                self.renderer.draws,
                labels.placed,
                labels.count,
                placed.as_secs_f64() * 1e3,
                cpu.as_secs_f64() * 1e3,
                gpu_ms,
                wall.as_secs_f64() * 1e3
            );
        }
        unsafe { gpu.device.device_wait_idle().unwrap() };
        ui_renderer.destroy(&gpu.device);
        gpu_times.sort_by(f64::total_cmp);
        eprintln!("gpu median {:.3} ms over {} frames", gpu_times[gpu_times.len() / 2], gpu_times.len());
        place_times.sort_by(f64::total_cmp);
        eprintln!("labels median {:.3} ms", place_times[place_times.len() / 2]);
        if sustain > 0 {
            // The last half: by then the clock has settled.
            let mut late = sustained[sustain / 2..].to_vec();
            late.sort_by(f64::total_cmp);
            eprintln!("gpu sustained median {:.3} ms, min {:.3} ms over {} frames", late[late.len() / 2], late[0], late.len());
        }
        let bytes = extent.width as usize * extent.height as usize * 4;
        let mut rgba = unsafe { std::slice::from_raw_parts(self.readback.ptr, bytes) }.to_vec();
        for p in rgba.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Shot {
            rgba,
            width: extent.width,
            height: extent.height,
            placed: labels.placed,
            upright: labels.upright,
            glyphs: labels.count,
            anchors: labels.placed_anchors.clone(),
            points: labels.placed_points.clone(),
            draws: self.renderer.draws,
            tiles: tiles.len(),
            gpu_ms: gpu_times[gpu_times.len() / 2],
            labels_ms: place_times[place_times.len() / 2],
        }
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        let d = &self.gpu.device;
        unsafe {
            d.device_wait_idle().unwrap();
            d.destroy_command_pool(self.pool, None);
        }
        self.renderer.destroy(d);
        self.labels.destroy(d);
        self.route_line.destroy(d);
    }
}

/// The exit list and the guidance card into the label pass: the rectangle
/// the list covers, and where the card ends (px from the top, 0 for none).
pub fn panels(app: &mut App, labels: &mut LabelRenderer) -> (Option<[f32; 4]>, f32, Vec<crate::ui::diagram::Placed>) {
    let (glyphs, rects) = app.exit_panel(&labels.signs);
    labels.add_panel(&glyphs, &rects);
    let exits = crate::app::bounds(&rects);
    let (glyphs, rects, diagrams) = app.guidance_panel(&labels.signs);
    labels.add_panel(&glyphs, &rects);
    (exits, rects.iter().map(|r| r.rect[3]).fold(0.0, f32::max), diagrams)
}

/// The route lines to draw: the trip under way, its legs after the one
/// being driven, and a greener way it's offered; over it, faded, the trip
/// a place's card proposes.
pub fn route_lines(app: &App) -> Vec<(Vec<[f64; 2]>, RouteStyle)> {
    let mut out = Vec::new();
    let proposed = app.iface.proposed();
    if let Some(n) = app.nav.as_ref().filter(|n| n.route.is_some()) {
        let style = if proposed.is_some() { RouteStyle::Faded } else { RouteStyle::Ahead };
        out.push((mercator(&n.remaining()), style));
        for l in &n.legs {
            out.push((mercator(&l.route.line.iter().map(|&c| crate::nav::degrees(c)).collect::<Vec<_>>()), style));
        }
        if let Some(crate::advice::Advice::Greener { route, .. }) = n.advice() {
            out.push((mercator(&route.line.iter().map(|&c| crate::nav::degrees(c)).collect::<Vec<_>>()), RouteStyle::Alternative));
        }
    }
    if let Some(line) = proposed {
        out.push((mercator(line), RouteStyle::Proposed));
    }
    out
}

/// Where the vehicle's marker is on screen (px), with room about it.
pub fn vehicle_box(camera: &Camera, vehicle: Option<([f64; 2], f64)>) -> Option<[f32; 4]> {
    let (ll, _) = vehicle?;
    let m = mercator(&[ll])[0];
    let world = camera.world_px();
    let p = camera.project([(m[0] - camera.center[0]) * world, (m[1] - camera.center[1]) * world]);
    let half = 18.0 * camera.pixel_ratio as f32;
    let (x, y) = (p[0] as f32, p[1] as f32);
    (x.is_finite() && y.is_finite()).then_some([x - half, y - half, x + half, y + half])
}

/// Longitude and latitude → Web Mercator, `0..1`.
pub fn mercator(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    points
        .iter()
        .map(|p| {
            let lat = p[1].to_radians();
            [(p[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)]
        })
        .collect()
}
