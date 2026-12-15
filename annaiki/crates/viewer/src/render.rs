//! Recording a frame.
//!
//! Two passes over the layers. Opaque fill interiors go front to back with
//! depth writes, so each covered pixel is shaded once whatever the overlap.
//! Then, back to front with depth testing but no writes: fill outlines (the
//! antialiased edge of each fill), casings and strokes, blended. Layer order
//! is carried in depth, so a later opaque fill hides an earlier stroke even
//! though the stroke is recorded after it.
//!
//! Geometry is pulled straight from the tile payloads by device address;
//! nothing is bound per tile but push constants.

use crate::camera::Camera;
use crate::gpu::{Gpu, MappedBuffer};
use crate::style::{self, Layer, Look};
use crate::tiles::TileStore;
use annaiki_format::class::{FillClass, LineClass};
use annaiki_format::tile::{BREAK, Batch, EXTENT, KIND_FILL, KIND_LINE, LEAD_LEFT, LEAD_RIGHT, LEVELS, TileId};
use ash::vk;
use bytemuck::{Pod, Zeroable};

pub const FRAMES_IN_FLIGHT: usize = 2;
pub const DEPTH_FORMAT: vk::Format = vk::Format::D16_UNORM;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Push {
    points: u64,
    frame: u64,
    origin: [f32; 2],
    scale: f32,
    depth: f32,
    color: [f32; 4],
    half_width: f32,
    /// Points in the stream, so a segment knows whether it ends one.
    count: u32,
    /// `CAPS_CASING` or `CAPS_STROKE`: what this draws of a road, which
    /// decides which of its ends are cut square.
    caps: u32,
    /// For a ramp's lead, the road's half width, map px, negative where the
    /// ramp is on its left; else 0.
    lead: f32,
    /// Map px per metre.
    per_meter: f32,
    /// What's drawn outside this box (map px from the view centre: min x,
    /// min y, max x, max y) is discarded: `NO_CLIP` but for a stand-in.
    clip: [f32; 4],
    _pad: f32,
}

const NO_CLIP: [f32; 4] = [-1e30, -1e30, 1e30, 1e30];

const CAPS_CASING: u32 = 1;
const CAPS_STROKE: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameData {
    view_proj: [f32; 16],
    viewport: [f32; 2],
    centre_w: f32,
    _pad: f32,
}

const FRAME_STRIDE: u64 = 256;

/// How a route line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteStyle {
    /// The trip under way.
    Ahead,
    /// The trip under way, behind one proposed.
    Faded,
    /// A trip a place's card proposes.
    Proposed,
    /// A greener way offered, under the trip where they're the same.
    Alternative,
}

/// A stretch of route line: byte offset, point count, origin tile, and how
/// the line it's of is drawn.
type Chunk = (u64, u32, [u32; 2], RouteStyle);

/// The route ahead, as line streams in the tile format: each chunk's points
/// relative to a zoom-14 tile near them, so they fit in 16 bits.
pub struct RouteLine {
    buffer: MappedBuffer,
    /// Each frame slot's chunks.
    chunks: Vec<Vec<Chunk>>,
}

/// Points a frame slot holds.
const ROUTE_POINTS: u64 = 1 << 20;
const ROUTE_ZOOM: u32 = 14;

impl RouteLine {
    pub fn new(gpu: &Gpu) -> Self {
        let buffer = gpu.mapped_buffer(ROUTE_POINTS * 4 * FRAMES_IN_FLIGHT as u64, vk::BufferUsageFlags::STORAGE_BUFFER);
        RouteLine { buffer, chunks: vec![Vec::new(); FRAMES_IN_FLIGHT] }
    }

    /// Set a frame slot's lines: Web Mercator points, `0..1`, each drawn as
    /// its style says.
    pub fn set(&mut self, slot: usize, lines: &[(&[[f64; 2]], RouteStyle)]) {
        let n = (1u64 << ROUTE_ZOOM) as f64;
        let base = slot as u64 * ROUTE_POINTS;
        let mut out: Vec<u32> = Vec::new();
        let chunks = &mut self.chunks[slot];
        chunks.clear();
        let pack = |x: i32, y: i32| (x as i16 as u16 as u32) | ((y as i16 as u16 as u32) << 16);
        // A chunk reaches a few tiles from its origin before i16 runs out.
        const REACH: f64 = 3.5;
        let local = |t: [f64; 2], o: [u32; 2]| pack(((t[0] - o[0] as f64) * EXTENT as f64).round() as i32, ((t[1] - o[1] as f64) * EXTENT as f64).round() as i32);
        'lines: for &(points, style) in lines {
            let mut origin: Option<[u32; 2]> = None;
            let mut start = out.len();
            let mut prev: Option<[f64; 2]> = None;
            let mut emitted: Option<[f64; 2]> = None;
            for &p in points {
                // Long stretches in steps, so no chunk outreaches its origin.
                let steps = prev.map_or(1, |q: [f64; 2]| (((p[0] - q[0]).abs().max((p[1] - q[1]).abs()) * n / 2.0).ceil() as usize).max(1));
                for k in 1..=steps {
                    let q = match prev {
                        Some(q) => [q[0] + (p[0] - q[0]) * k as f64 / steps as f64, q[1] + (p[1] - q[1]) * k as f64 / steps as f64],
                        None => p,
                    };
                    let t = [q[0] * n, q[1] * n];
                    let fits = origin.is_some_and(|o| (t[0] - o[0] as f64).abs() < REACH && (t[1] - o[1] as f64).abs() < REACH);
                    if !fits {
                        if let Some(o) = origin {
                            out.push(pack(BREAK as i32, 0));
                            chunks.push(((base + start as u64) * 4, (out.len() - start) as u32, o, style));
                        }
                        let o = [t[0].floor().max(0.0) as u32, t[1].floor().max(0.0) as u32];
                        origin = Some(o);
                        start = out.len();
                        out.push(pack(BREAK as i32, 0));
                        // Joined to the chunk before: begin where it ended.
                        if let Some(e) = emitted {
                            out.push(local(e, o));
                        }
                    }
                    out.push(local(t, origin.unwrap()));
                    emitted = Some(t);
                    if out.len() as u64 + 4 >= ROUTE_POINTS {
                        break 'lines;
                    }
                }
                prev = Some(p);
            }
            if let Some(o) = origin {
                out.push(pack(BREAK as i32, 0));
                chunks.push(((base + start as u64) * 4, (out.len() - start) as u32, o, style));
            }
        }
        // SAFETY: this slot's previous frame has finished with it.
        unsafe { std::ptr::copy_nonoverlapping(out.as_ptr() as *const u8, self.buffer.ptr.add(base as usize * 4), out.len() * 4) };
    }

    pub fn destroy(&self, d: &ash::Device) {
        self.buffer.destroy(d);
    }
}

/// Segments a draw of the quad index buffer covers: their four corners each
/// fit a u16 index. Longer streams draw in pieces, each offset to its start.
const QUAD_SEGMENTS: u32 = (1 << 14) - 1;

/// Draw `segments` quads (see `line.vert`) with the quad index buffer bound,
/// or with the strip index buffer, strips of `stride` 2 (see `edge.vert`).
unsafe fn draw_quads(d: &ash::Device, cmd: vk::CommandBuffer, segments: u32, stride: i32) {
    let mut first = 0;
    while first < segments {
        let n = (segments - first).min(QUAD_SEGMENTS);
        unsafe { d.cmd_draw_indexed(cmd, 6 * n, 1, 0, stride * first as i32, 0) };
        first += n;
    }
}

pub struct Renderer {
    layout: vk::PipelineLayout,
    fill: vk::Pipeline,
    line: vk::Pipeline,
    /// Fill edges as strips (see `edge.vert`).
    edge: vk::Pipeline,
    /// Two triangles over each quad's four corners, for `QUAD_SEGMENTS`.
    quads: MappedBuffer,
    /// The same over consecutive points' pairs of vertices, for strips.
    strips: MappedBuffer,
    frame_data: MappedBuffer,
    layers: Vec<Layer>,
    pub draws: u32,
}

fn shader(device: &ash::Device, spv: &[u8]) -> vk::ShaderModule {
    let words: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None).unwrap() }
}

impl Renderer {
    pub fn new(gpu: &Gpu, color_format: vk::Format) -> Self {
        let d = &gpu.device;
        let range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .size(size_of::<Push>() as u32)];
        let layout = unsafe {
            d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap()
        };
        let modules = [
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/fill.vert.spv"))),
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/fill.frag.spv"))),
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/line.vert.spv"))),
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/line.frag.spv"))),
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/edge.vert.spv"))),
            shader(d, include_bytes!(concat!(env!("OUT_DIR"), "/edge.frag.spv"))),
        ];
        let make = |vs: vk::ShaderModule, fs: vk::ShaderModule, opaque: bool| {
            let stages = [
                vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(vs).name(c"main"),
                vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(fs).name(c"main"),
            ];
            let vertex = vk::PipelineVertexInputStateCreateInfo::default();
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
            let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .cull_mode(vk::CullModeFlags::NONE)
                .line_width(1.0);
            let multisample =
                vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
            let depth = vk::PipelineDepthStencilStateCreateInfo::default()
                .depth_test_enable(true)
                .depth_write_enable(opaque)
                .depth_compare_op(if opaque { vk::CompareOp::LESS } else { vk::CompareOp::LESS_OR_EQUAL });
            let attachment = [if opaque {
                vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)
            } else {
                // Premultiplied alpha.
                vk::PipelineColorBlendAttachmentState::default()
                    .blend_enable(true)
                    .src_color_blend_factor(vk::BlendFactor::ONE)
                    .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .color_blend_op(vk::BlendOp::ADD)
                    .src_alpha_blend_factor(vk::BlendFactor::ONE)
                    .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                    .alpha_blend_op(vk::BlendOp::ADD)
                    .color_write_mask(vk::ColorComponentFlags::RGBA)
            }];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachment);
            let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
            let formats = [color_format];
            let mut rendering = vk::PipelineRenderingCreateInfo::default()
                .color_attachment_formats(&formats)
                .depth_attachment_format(DEPTH_FORMAT);
            let info = vk::GraphicsPipelineCreateInfo::default()
                .stages(&stages)
                .vertex_input_state(&vertex)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&multisample)
                .depth_stencil_state(&depth)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic)
                .layout(layout)
                .push_next(&mut rendering);
            unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None).unwrap()[0] }
        };
        let fill = make(modules[0], modules[1], true);
        let line = make(modules[2], modules[3], false);
        let edge = make(modules[4], modules[5], false);
        for m in modules {
            unsafe { d.destroy_shader_module(m, None) };
        }
        let frame_data = gpu.mapped_buffer(FRAME_STRIDE * FRAMES_IN_FLIGHT as u64, vk::BufferUsageFlags::STORAGE_BUFFER);
        let indices = |stride: u16| -> MappedBuffer {
            // A segment's two triangles both begin at its first point's
            // vertices, which so provoke them (see `edge.vert`).
            let v: Vec<u16> = (0..QUAD_SEGMENTS as u16).flat_map(|q| [0, 1, 2, 1, 3, 2].map(|c| stride * q + c)).collect();
            let b = gpu.mapped_buffer(size_of_val(&v[..]) as u64, vk::BufferUsageFlags::INDEX_BUFFER);
            // SAFETY: a fresh mapping of at least this size.
            unsafe { std::ptr::copy_nonoverlapping(v.as_ptr() as *const u8, b.ptr, size_of_val(&v[..])) };
            b
        };
        let (quads, strips) = (indices(4), indices(2));
        Renderer { layout, fill, line, edge, quads, strips, frame_data, layers: style::layers(), draws: 0 }
    }

    /// Record drawing `tiles` from `camera` into the bound rendering.
    /// `slot` picks this frame's per-frame data.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        slot: usize,
        camera: &Camera,
        store: &TileStore,
        arena: vk::Buffer,
        set: &DrawSet,
        route: Option<&RouteLine>,
        look: Look,
    ) {
        let data = FrameData {
            view_proj: camera.view_proj(),
            viewport: [camera.viewport[0] as f32, camera.viewport[1] as f32],
            centre_w: camera.distance() as f32,
            _pad: 0.0,
        };
        let frame_offset = slot as u64 * FRAME_STRIDE;
        // SAFETY: this slot's previous frame has finished (its fence waited).
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytemuck::bytes_of(&data).as_ptr(),
                self.frame_data.ptr.add(frame_offset as usize),
                size_of::<FrameData>(),
            )
        };
        let frame_address = self.frame_data.address + frame_offset;

        const LINE_KEYS: usize = LEVELS as usize * 3 * LineClass::COUNT;
        let line_key = |level: u8, structure: u8, class: LineClass| FillClass::COUNT + (level as usize * 3 + structure as usize) * LineClass::COUNT + class as usize;
        let world = camera.world_px();
        // The tiles drawn, each whole or, standing in, clipped to the tile
        // it stands in for.
        let drawn: Vec<(TileId, [f32; 4])> = set
            .tiles
            .iter()
            .map(|&t| (t, NO_CLIP))
            .chain(set.stand_ins.iter().map(|&(a, hole)| {
                let n = (1u64 << hole.z) as f64;
                let at = |x: u32, y: u32| [((x as f64 / n - camera.center[0]) * world) as f32, ((y as f64 / n - camera.center[1]) * world) as f32];
                let (lo, hi) = (at(hole.x, hole.y), at(hole.x + 1, hole.y + 1));
                (a, [lo[0], lo[1], hi[0], hi[1]])
            }))
            .collect();
        let tiles: Vec<TileId> = drawn.iter().map(|d| d.0).collect();
        let residents: Vec<_> = tiles.iter().map(|t| &store.resident[t]).collect();
        // Batches bucketed by what they are, in tile and batch order, so
        // each layer is a run of them: a fill's class, or a line's level,
        // structure and class (`line_key`).
        let key_of = |b: &Batch| match b.kind {
            KIND_FILL if (b.class as usize) < FillClass::COUNT => Some(b.class as usize),
            KIND_LINE if b.structure < 3 && b.level < LEVELS => LineClass::from_u8(b.class).map(|class| line_key(b.level, b.structure, class)),
            _ => None,
        };
        let mut starts = vec![0usize; FillClass::COUNT + LINE_KEYS + 1];
        for b in residents.iter().flat_map(|r| &r.batches) {
            if let Some(k) = key_of(b) {
                starts[k + 1] += 1;
            }
        }
        for k in 1..starts.len() {
            starts[k] += starts[k - 1];
        }
        let mut order = vec![(0, 0); starts[starts.len() - 1]];
        let mut next = starts.clone();
        for (ti, r) in residents.iter().enumerate() {
            for (bi, b) in r.batches.iter().enumerate() {
                if let Some(k) = key_of(b) {
                    order[next[k]] = (ti, bi);
                    next[k] += 1;
                }
            }
        }
        let bucket = |k: usize| &order[starts[k]..starts[k + 1]];
        let placement: Vec<([f32; 2], f32, f32)> = tiles
            .iter()
            .map(|t| {
                let n = (1u64 << t.z) as f64;
                let origin = [
                    ((t.x as f64 / n - camera.center[0]) * world) as f32,
                    ((t.y as f64 / n - camera.center[1]) * world) as f32,
                ];
                let lat = (std::f64::consts::PI * (1.0 - 2.0 * (t.y as f64 + 0.5) / n)).sinh().atan();
                let meters = 40_075_016.686 * lat.cos() / n;
                (origin, (world / n / EXTENT as f64) as f32, (world / n / meters) as f32)
            })
            .collect();

        // Tiles wholly in front of the camera, with room for what reaches past
        // their edges, whose fill edges can be drawn as strips on the screen
        // (see `edge.vert`); w is linear, so the corners tell.
        let near = 0.01 * camera.distance();
        // Not a stand-in: its clip is drawn in map px (see `line.vert`).
        let in_front: Vec<bool> = drawn
            .iter()
            .map(|&(t, clip)| {
                if clip != NO_CLIP {
                    return false;
                }
                let n = (1u64 << t.z) as f64;
                let m = 0.01;
                let corner = |dx: f64, dy: f64| {
                    let p = [(t.x as f64 + dx) / n - camera.center[0], (t.y as f64 + dy) / n - camera.center[1]];
                    camera.w_at([p[0] * world, p[1] * world])
                };
                [(-m, -m), (1.0 + m, -m), (-m, 1.0 + m), (1.0 + m, 1.0 + m)].iter().all(|&(x, y)| corner(x, y) > near)
            })
            .collect();
        let n = self.layers.len() as f32 + 2.0;
        let depth_of = |i: usize| 1.0 - (i as f32 + 1.0) / n;
        let zoom = camera.zoom;
        let ratio = camera.pixel_ratio as f32;
        let mut draws = 0;
        let stages = vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT;
        unsafe {
            d.cmd_bind_index_buffer(cmd, arena, 0, vk::IndexType::UINT16);
            let push = |p: &Push| d.cmd_push_constants(cmd, self.layout, stages, 0, bytemuck::bytes_of(p));
            let base = |ti: usize, depth: f32, color: style::Rgba, half_width: f32| Push {
                points: 0,
                frame: frame_address,
                origin: placement[ti].0,
                scale: placement[ti].1,
                depth,
                color,
                half_width,
                count: 0,
                caps: 0,
                lead: 0.0,
                per_meter: placement[ti].2,
                clip: drawn[ti].1,
                _pad: 0.0,
            };

            // Opaque interiors, front to back.
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.fill);
            for (li, layer) in self.layers.iter().enumerate().rev() {
                let Layer::Fill(class) = *layer else { continue };
                // Tiles carry what their whole zoom range shows; draw only
                // what this zoom does.
                if zoom < class.min_zoom() as f64 || bucket(class as usize).is_empty() {
                    continue;
                }
                let color = look.fill_color_at(class, zoom);
                for &(ti, bi) in bucket(class as usize) {
                    let r = residents[ti];
                    let b = &r.batches[bi];
                    let mut p = base(ti, depth_of(li), color, 0.0);
                    p.points = store.arena_address + r.offset + b.points_offset as u64;
                    push(&p);
                    d.cmd_draw_indexed(cmd, b.index_count, 1, ((r.offset + b.index_offset as u64) / 2) as u32, 0, 0);
                    draws += 1;
                }
            }

            // Edges and strokes, back to front.
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.line);
            d.cmd_bind_index_buffer(cmd, self.quads.buffer, 0, vk::IndexType::UINT16);
            for (li, layer) in self.layers.iter().enumerate() {
                let shown = match *layer {
                    Layer::Fill(c) | Layer::FillOutline(c) => c.min_zoom(),
                    Layer::LineCasing(_, _, c) | Layer::Line(_, _, c) => c.min_zoom(),
                };
                let batched = match *layer {
                    Layer::Fill(_) => false,
                    Layer::FillOutline(c) => !bucket(c as usize).is_empty(),
                    Layer::LineCasing(level, s, c) | Layer::Line(level, s, c) => !bucket(line_key(level, s, c)).is_empty(),
                };
                if zoom < shown as f64 || !batched {
                    continue;
                }
                // Road ends meeting another level are cut square, as the tile
                // marks them: casings always, strokes against a tunnel. A
                // stroke otherwise keeps its round cap, lapping over the
                // road it meets so no seam shows.
                let caps = match *layer {
                    Layer::LineCasing(..) => CAPS_CASING,
                    Layer::Line(..) => CAPS_STROKE,
                    _ => 0,
                };
                // A ramp's lead is placed by its road's width.
                let road = match *layer {
                    Layer::LineCasing(_, _, class) | Layer::Line(_, _, class) => look.line_style(class).half_width(zoom) as f32 * ratio,
                    _ => 0.0,
                };
                let (bucket, color, half_width) = match *layer {
                    Layer::Fill(_) => continue,
                    Layer::FillOutline(class) => {
                        let color = look.outline_color_at(class, zoom);
                        // Negative: a screen pixel wide, centred on the edge.
                        (bucket(class as usize), color, -0.5)
                    }
                    Layer::LineCasing(level, s, class) => {
                        let st = look.line_style(class);
                        let color = style::premultiply(look.structure_color(st.casing.unwrap(), s), style::fade_in(class.min_zoom(), zoom));
                        (bucket(line_key(level, s, class)), color, st.casing_half_width(zoom) as f32 * ratio)
                    }
                    Layer::Line(level, s, class) => {
                        let st = look.line_style(class);
                        let color = style::premultiply(look.structure_color(st.color, s), style::fade_in(class.min_zoom(), zoom));
                        (bucket(line_key(level, s, class)), color, st.half_width(zoom) as f32 * ratio)
                    }
                };
                // A fill's edges go as strips where their tile is wholly in
                // front of the camera (see `edge.vert`), then the rest as
                // line quads, which leaves the line pipeline bound.
                let edges = matches!(*layer, Layer::FillOutline(_));
                for strips in [true, false] {
                    if strips && !edges {
                        continue;
                    }
                    if edges {
                        let (pipeline, indices) = if strips { (self.edge, &self.strips) } else { (self.line, &self.quads) };
                        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                        d.cmd_bind_index_buffer(cmd, indices.buffer, 0, vk::IndexType::UINT16);
                    }
                    for &(ti, bi) in bucket {
                        let r = residents[ti];
                        let b = &r.batches[bi];
                        if b.point_count < 2 || (edges && in_front[ti] != strips) {
                            continue;
                        }
                        let mut p = base(ti, depth_of(li), color, half_width);
                        p.points = store.arena_address + r.offset + b.points_offset as u64;
                        p.count = b.point_count;
                        p.caps = caps;
                        p.lead = match b.lead {
                            LEAD_RIGHT => road,
                            LEAD_LEFT => -road,
                            _ => 0.0,
                        };
                        push(&p);
                        draw_quads(d, cmd, b.point_count - 1, if strips { 2 } else { 4 });
                        draws += 1;
                    }
                }
            }

            // The route, over every road.
            if let Some(route) = route {
                let n = (1u64 << ROUTE_ZOOM) as f64;
                let depth = depth_of(self.layers.len());
                // What's proposed over the trip it would change, faded.
                for style in [RouteStyle::Faded, RouteStyle::Alternative, RouteStyle::Ahead, RouteStyle::Proposed] {
                let (casing, stroke) = match style {
                    RouteStyle::Faded => look.route_faded(),
                    RouteStyle::Alternative => look.route_greener(),
                    _ => look.route(),
                };
                for (color, half) in [(casing, 5.5f32), (stroke, 3.8)] {
                    for &(offset, count, o, s) in &route.chunks[slot] {
                        if count < 3 || s != style {
                            continue;
                        }
                        let origin = [((o[0] as f64 / n - camera.center[0]) * world) as f32, ((o[1] as f64 / n - camera.center[1]) * world) as f32];
                        push(&Push {
                            points: route.buffer.address + offset,
                            frame: frame_address,
                            origin,
                            scale: (world / n / EXTENT as f64) as f32,
                            depth,
                            color,
                            half_width: -half * ratio,
                            count,
                            caps: 0,
                            lead: 0.0,
                            per_meter: 0.0,
                            clip: NO_CLIP,
                            _pad: 0.0,
                        });
                        draw_quads(d, cmd, count - 1, 4);
                        draws += 1;
                    }
                }
                }
            }
        }
        self.draws = draws;
    }

    pub fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_pipeline(self.fill, None);
            d.destroy_pipeline(self.line, None);
            d.destroy_pipeline(self.edge, None);
            d.destroy_pipeline_layout(self.layout, None);
        }
        self.quads.destroy(d);
        self.strips.destroy(d);
        self.frame_data.destroy(d);
    }
}

/// The tiles to load for `cover`: its own, most important first, then
/// their ancestors two data zooms coarser, which stand in (see `draw_set`)
/// for any of them not loaded yet, as when the view zooms out or moves on
/// to where it hasn't been. Without them there it would show nothing but
/// the background.
pub fn wanted(cover: &[TileId], zooms: &[u8]) -> Vec<TileId> {
    let mut out = cover.to_vec();
    let mut seen = std::collections::HashSet::new();
    for &t in cover {
        let Some(i) = zooms.iter().position(|&z| z == t.z) else { continue };
        let Some(&z) = zooms.get(i.saturating_sub(2)).filter(|&&z| z < t.z) else { continue };
        let a = t.ancestor(z);
        if seen.insert(a) {
            out.push(a);
        }
    }
    out
}

/// What to draw for a cover.
#[derive(Default)]
pub struct DrawSet {
    /// Its tiles that are resident.
    pub tiles: Vec<TileId>,
    /// For each still loading, its nearest resident ancestor, drawn over
    /// the loading tile's square alone: (ancestor, tile).
    pub stand_ins: Vec<(TileId, TileId)>,
}

pub fn draw_set(cover: &[TileId], store: &TileStore) -> DrawSet {
    let mut set = DrawSet::default();
    for &t in cover {
        if store.is_absent(t) {
            continue;
        }
        if store.resident.contains_key(&t) {
            set.tiles.push(t);
            continue;
        }
        // The next coarser data zoom, not the next zoom.
        let coarser = |id: TileId| store.zooms.iter().rev().copied().find(|&z| z < id.z).map(|z| id.ancestor(z));
        let mut c = coarser(t);
        while let Some(id) = c {
            if store.resident.contains_key(&id) {
                set.stand_ins.push((id, t));
                break;
            }
            c = coarser(id);
        }
    }
    set.tiles.sort_unstable();
    set.stand_ins.sort_unstable();
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view's four z14 tiles, two under one z10 tile and two under
    /// another; and a z2 tile, the archive's coarsest zoom but one.
    /// Each z14 tile is wanted first, then the z10 tiles once each; the z2
    /// tile's stand-in is the coarsest zoom's.
    #[test]
    fn wanted_with_ancestors_to_stand_in() {
        let zooms = [0, 2, 4, 6, 8, 10, 12, 14];
        let cover = [TileId::new(14, 15, 3), TileId::new(14, 0, 2), TileId::new(14, 16, 3), TileId::new(14, 1, 2)];
        let w = wanted(&cover, &zooms);
        assert_eq!(&w[..4], &cover);
        assert_eq!(&w[4..], &[TileId::new(10, 0, 0), TileId::new(10, 1, 0)]);
        assert_eq!(wanted(&[TileId::new(2, 1, 1)], &zooms), [TileId::new(2, 1, 1), TileId::new(0, 0, 0)]);
        assert_eq!(wanted(&[TileId::new(0, 0, 0)], &zooms), [TileId::new(0, 0, 0)]);
    }
}
