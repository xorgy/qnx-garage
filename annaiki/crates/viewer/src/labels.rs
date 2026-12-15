//! Label placement and text drawing.
//!
//! Every frame, labels from the drawn tiles are placed greedily by priority
//! into a screen-space collision grid; whatever fits is emitted as glyph
//! instances. Point labels sit centred on their anchor. Line labels walk
//! their path in screen space from the anchor, one glyph at a time, so a
//! street name bends with its street, reads left to right whichever way the
//! street was drawn, and is dropped where the street turns too sharply.
//!
//! Placement work is bounded by the labels on screen, a few hundred, and
//! touches only CPU-side label tables; the GPU sees one instanced draw.

use crate::camera::{Camera, TileProjection};
use crate::gpu::{Gpu, MappedBuffer};
use crate::render::{DEPTH_FORMAT, DrawSet, FRAMES_IN_FLIGHT};
use crate::tiles::{PATH_CHUNK, TileStore};
use annaiki_format::class::LabelClass;
use annaiki_format::font::{
    FontHeader, GlyphInfo, ICON_BUS, ICON_COUNT, ICON_DOT, ICON_MASK, ICON_NONE, LABEL_CUE, ICON_PARKING, ICON_PARKING_ENTRANCE, ICON_RAIL,
    ICON_TRAM, IconInfo, VERTICAL_SIDEWAYS,
};
use annaiki_format::signs::*;
use annaiki_format::tile::{EXTENT, Label, TileId};
use crate::signs::{SignGlyph, Signs};
use crate::style::{self, LABEL_HALO, Look, Rgba};
use ash::vk;
use bytemuck::{Pod, Zeroable};
use foldhash::HashSet;

mod atlas;

const MAX_GLYPHS: usize = 16384;
const CELL: f32 = 24.0;
/// Space between shields side by side, px.
const SHIELD_GAP: f32 = 3.0;
/// Markers' single-digit numerals, as much of the shields' height, by
/// their routes' class (`shield_class`): every kind of a class reads
/// alike, and a lesser class smaller.
const SHIELD_NUMERALS: [f32; 4] = [0.5, 0.45, 0.415, 0.38];
/// The tallest a marker stands, in shields' heights: Mexico's, whose
/// numerals stand under a band.
const SHIELD_ROOM: f32 = 1.6;
/// The tallest a marker of each class is drawn, as a plain marker (a
/// diamond's or a banded shield's own extra height apart), in shields'
/// heights: a lesser class's, its numerals smaller in a roomier design
/// (Colorado's, a county's pentagon), no taller than the class above's.
const SHIELD_CEILING: [f32; 4] = [1.6, 1.2, 1.1, 1.0];
/// The least numerals, in shields' heights: 7 px at 1x, as small as a
/// plaque's word is lettered.
const SHIELD_LEGIBLE: f32 = 1.0 / 3.0;

/// The height a route's marker is drawn on the map, from its template
/// (see `Signs::template_index`), for shields `px` tall (see `fitted`).
pub fn marker_height(signs: &Signs, template: Option<usize>, route: &Route, px: f32) -> f32 {
    let class = annaiki_format::signs::shield_class(route) as usize;
    signs.fitted(template, px, SHIELD_NUMERALS[class] * px, SHIELD_CEILING[class] * px, SHIELD_ROOM * px, SHIELD_LEGIBLE * px)
}

/// Least screen distance between two labels of the same street.
const REPEAT_PX: f32 = 280.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    pos: [f32; 2],
    dir: [f32; 2],
    scale: f32,
    glyph: u32,
    fill: u32,
    halo: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphRect {
    xy: u32,
    wh: u32,
    offset: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Push {
    instances: u64,
    rects: u64,
    viewport: [f32; 2],
    atlas_size: [f32; 2],
    spread: f32,
    shield_spread: f32,
}

/// Glyphs are drawn twice: every halo, then every fill, so no letter's halo
/// covers its neighbour where they come close (tight kerning, a bend).
const PASS_HALOS: u32 = 1;
const PASS_FILLS: u32 = 2;

#[derive(Clone, Copy)]
struct ClassStyle {
    px: f32,
    fill: u32,
    halo: u32,
    halo_px: f32,
    /// Display zooms shown between.
    min_zoom: f64,
    max_zoom: f64,
}

/// A color packed for the shader, with opacity `a`.
fn pack(c: Rgba, a: f32) -> u32 {
    // unpackUnorm4x8 reads r from the low byte.
    let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    u(c[0]) | u(c[1]) << 8 | u(c[2]) << 16 | u(c[3] * a) << 24
}

fn unpack(c: u32) -> Rgba {
    let f = |s: u32| ((c >> s) & 255) as f32 / 255.0;
    [f(0), f(8), f(16), f(24)]
}

/// Signs' packed colors lit `light` times as brightly, the last few
/// remembered, as a sign's few colors repeat.
struct Lit {
    light: f32,
    seen: [(u32, u32); 8],
    next: usize,
}

impl Lit {
    fn new(light: f32) -> Self {
        let none = pack(style::illuminate(unpack(0), light), 1.0);
        Lit { light, seen: [(0, none); 8], next: 0 }
    }

    fn get(&mut self, c: u32) -> u32 {
        if let Some(&(_, lit)) = self.seen.iter().find(|s| s.0 == c) {
            return lit;
        }
        let lit = pack(style::illuminate(unpack(c), self.light), 1.0);
        self.seen[self.next] = (c, lit);
        self.next = (self.next + 1) % self.seen.len();
        lit
    }
}

fn class_style(class: LabelClass, look: Look) -> ClassStyle {
    use LabelClass::*;
    // Size, fill by day and by night, halo width and opacity, and the zooms
    // shown between. Settlement names give way to streets and landmarks
    // once inside them.
    let (px, day, night, halo_px, halo_a, min_zoom, max_zoom) = match class {
        City => (21.0, 0x222222, 0xebebeb, 2.0, 0.9, 0.0, 14.5),
        Town => (18.0, 0x2c2c2c, 0xe1e1e1, 2.0, 0.9, 8.0, 15.5),
        Village => (15.0, 0x333333, 0xd7d7d7, 1.8, 0.9, 10.5, 16.0),
        Suburb => (14.0, 0x555555, 0xbababa, 1.6, 0.9, 12.0, 16.0),
        Hamlet => (13.0, 0x444444, 0xc7c7c7, 1.6, 0.9, 12.5, 16.5),
        Neighbourhood => (12.5, 0x666666, 0xa8a8a8, 1.5, 0.9, 14.0, 17.0),
        Street => (13.0, 0x3a3631, 0xd4d0cb, 1.6, 0.9, 13.5, 99.0),
        Water => (13.0, 0x2f6f9f, 0x79abd4, 1.4, 0.785, 5.0, 99.0),
        Park => (12.5, 0x3f6b2a, 0x93b785, 1.5, 0.9, 14.5, 99.0),
        Poi => (12.0, 0x4f4a45, 0xbfb9b4, 1.5, 0.9, 15.5, 99.0),
        Transit => (12.5, 0x4b3592, 0xa99fec, 1.6, 0.9, 14.5, 99.0),
        Parking => (11.5, 0x2f5fbf, 0x7ba4f0, 1.5, 0.9, 15.5, 99.0),
        Landmark => (11.5, 0x6b5d4f, 0xb8a897, 1.5, 0.9, 16.0, 99.0),
        // px is the shield height.
        Shield => (21.0, 0x000000, 0x000000, 0.0, 0.9, 4.0, 99.0),
        HouseNumber => (10.5, 0x8a8178, 0x99928b, 1.2, 0.785, 17.5, 99.0),
        // As the blue plates over signals name them.
        Junction => (11.5, 0x1f4f9a, 0x8fb0e8, 1.5, 0.9, 16.0, 99.0),
    };
    let held = look.held();
    let halo = held.pair(LABEL_HALO.0, LABEL_HALO.1);
    let fill = held.ink(halo, (day, night)).pair(day, night);
    ClassStyle { px, fill: pack(fill, 1.0), halo: pack(halo, halo_a), halo_px, min_zoom, max_zoom }
}

/// While a route is driven, the map keeps what a driver finds their way by
/// and leaves out the rest of a city's shops: along the route, the
/// intersections' names and the landmarks Japan's car navigation points
/// out at a turn (cues: chains by their brand, filling stations, civic
/// buildings); near a stop, everything, for finding the place and parking
/// at it. Elsewhere no shops, buildings' names, lots or house numbers.
struct Guided {
    /// The legs it was made for.
    key: Vec<u64>,
    /// Web Mercator cells, `cell` square, the route's line runs through
    /// or beside.
    cells: HashSet<(i64, i64)>,
    cell: f64,
    stops: Vec<[f64; 2]>,
    /// How near a stop everything shows, in Web Mercator.
    near: f64,
}

/// How far either side of the route cues show: a cell of the grid, so from
/// this to twice it.
const ALONG_M: f64 = 40.0;
/// How near a stop everything shows.
const NEAR_STOP_M: f64 = 300.0;

impl Guided {
    /// From each leg's line (1e-7°) and stop (degrees).
    fn new(key: Vec<u64>, lines: &[&[[i32; 2]]], stops: &[[f64; 2]]) -> Self {
        let lat = stops.first().map_or(0.0, |s| s[1]).to_radians();
        // Web Mercator units to the metre, there.
        let per_m = 1.0 / (EARTH_M * lat.cos());
        let cell = ALONG_M * per_m;
        let mut cells = HashSet::default();
        for line in lines {
            let pts: Vec<[f64; 2]> = line.iter().map(|p| mercator([p[0] as f64 * 1e-7, p[1] as f64 * 1e-7])).collect();
            for w in pts.windows(2) {
                let steps = (((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) / (cell * 0.5)).ceil() as usize).max(1);
                for i in 0..=steps {
                    let f = i as f64 / steps as f64;
                    let c = ((w[0][0] + (w[1][0] - w[0][0]) * f) / cell, (w[0][1] + (w[1][1] - w[0][1]) * f) / cell);
                    let (cx, cy) = (c.0.floor() as i64, c.1.floor() as i64);
                    for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                        cells.insert((cx + dx, cy + dy));
                    }
                }
            }
        }
        Guided { key, cells, cell, stops: stops.iter().map(|&s| mercator(s)).collect(), near: NEAR_STOP_M * per_m }
    }

    /// Whether a label of `class`, with `flags`, at `at` (Web Mercator)
    /// shows while the route's driven.
    fn shows(&self, class: LabelClass, flags: u8, at: [f64; 2]) -> bool {
        use LabelClass::*;
        let cue = match class {
            Poi => flags & LABEL_CUE != 0,
            Junction => true,
            Landmark | Parking | HouseNumber => false,
            _ => return true,
        };
        if self.stops.iter().any(|s| (s[0] - at[0]).hypot(s[1] - at[1]) < self.near) {
            return true;
        }
        cue && self.cells.contains(&((at[0] / self.cell).floor() as i64, (at[1] / self.cell).floor() as i64))
    }
}

/// Whether a tile `hole` holds a point of its ancestor `t`'s.
fn holds(hole: TileId, t: TileId, p: [i16; 2]) -> bool {
    let d = hole.z - t.z;
    let at = |v: u32, a: i16| ((v as i64) << d) * EXTENT as i64 + ((a as i64) << d);
    let (x, y) = (at(t.x, p[0]), at(t.y, p[1]));
    let (x0, y0) = (hole.x as i64 * EXTENT as i64, hole.y as i64 * EXTENT as i64);
    (x0..x0 + EXTENT as i64).contains(&x) && (y0..y0 + EXTENT as i64).contains(&y)
}

/// The earth's circumference at the equator, metres.
const EARTH_M: f64 = 40_075_016.686;

/// Longitude and latitude (degrees) → Web Mercator, `0..1`.
fn mercator(ll: [f64; 2]) -> [f64; 2] {
    let lat = ll[1].to_radians();
    [(ll[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)]
}

/// How far from a label's path, in screen px, the path its glyphs are laid
/// along may be.
const LAYOUT_TOLERANCE: f64 = 0.25;
/// Steeper than this (the sine of 30°), a line's CJK labels stand upright.
const UPRIGHT_SLOPE: f32 = 0.5;
/// An upright glyph's square along the line, in em.
const UPRIGHT_SPACING: f32 = 1.04;

/// How much of a chunk of a label path is in the camera's range for laying
/// labels (see `place`).
#[derive(Clone, Copy)]
enum Reach {
    In,
    Out,
    Some,
}

/// Where a line label might be laid (see `place`).
#[derive(Clone, Copy)]
struct Anchor {
    /// The coarsest spacing of anchors its distance is a multiple of.
    level: f64,
    /// Its distance along the chain.
    g: f64,
    /// The kept point of the simplified path before it, how far on along
    /// its segment the anchor is in screen px, and what the path was
    /// simplified to (tile units).
    kept: usize,
    into: f32,
    tolerance: f32,
    /// Where it is in Web Mercator.
    world: [f64; 2],
}

/// The corners of a box of tile units: min x, min y, max x, max y.
fn corners(b: [i16; 4]) -> [[f64; 2]; 4] {
    let [x0, y0, x1, y1] = b.map(|v| v as f64);
    [[x0, y0], [x1, y0], [x0, y1], [x1, y1]]
}

/// Screen-space boxes of placed labels, bucketed.
struct Grid {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<[f32; 4]>>,
}

impl Grid {
    fn reset(&mut self, w: f32, h: f32) {
        self.cols = (w / CELL).ceil() as usize + 1;
        self.rows = (h / CELL).ceil() as usize + 1;
        self.cells.resize_with(self.cols * self.rows, Vec::new);
        for c in &mut self.cells {
            c.clear();
        }
    }

    fn range(&self, b: [f32; 4]) -> Option<(usize, usize, usize, usize)> {
        let x0 = (b[0] / CELL).floor().max(0.0) as usize;
        let y0 = (b[1] / CELL).floor().max(0.0) as usize;
        let x1 = ((b[2] / CELL).floor() as isize).min(self.cols as isize - 1);
        let y1 = ((b[3] / CELL).floor() as isize).min(self.rows as isize - 1);
        (x1 >= 0 && y1 >= 0 && x0 <= x1 as usize && y0 <= y1 as usize).then_some((x0, y0, x1 as usize, y1 as usize))
    }

    fn free(&self, boxes: &[[f32; 4]]) -> bool {
        boxes.iter().all(|&b| {
            let Some((x0, y0, x1, y1)) = self.range(b) else { return true };
            (y0..=y1).all(|y| {
                (x0..=x1).all(|x| {
                    self.cells[y * self.cols + x].iter().all(|o| b[2] < o[0] || o[2] < b[0] || b[3] < o[1] || o[3] < b[1])
                })
            })
        })
    }

    fn insert(&mut self, boxes: &[[f32; 4]]) {
        for &b in boxes {
            if let Some((x0, y0, x1, y1)) = self.range(b) {
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        self.cells[y * self.cols + x].push(b);
                    }
                }
            }
        }
    }
}

pub struct LabelRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    halo_pipeline: vk::Pipeline,
    rect_layout: vk::PipelineLayout,
    rect_pipeline: vk::Pipeline,
    /// Per-frame rectangles behind screen-space panels.
    panel_buf: MappedBuffer,
    panel: Vec<RectInstance>,
    /// Glyph instances from here on are panel glyphs, drawn over the rects.
    ui_start: u32,
    rect_count: u32,
    set_layout: vk::DescriptorSetLayout,
    sampler: vk::Sampler,
    atlas: atlas::Atlas,
    instances: MappedBuffer,
    font: FontHeader,
    infos: Vec<GlyphInfo>,
    /// Glyph id → slot in `infos`, or u16::MAX.
    slots: Vec<u16>,
    icons: Vec<IconInfo>,
    pub signs: Signs,
    grid: Grid,
    /// Where no label may go (screen px): the car's marker.
    pub keep_clear: Vec<[f32; 4]>,
    /// The route being driven, while the view follows it.
    guided: Option<Guided>,
    scratch: Vec<GlyphInstance>,
    pub count: u32,
    pub placed: u32,
    /// Line labels placed this frame with their CJK set upright.
    pub upright: u32,
    /// Where line labels were anchored this frame, by text: in Web
    /// Mercator, and where on screen the label was laid around.
    pub placed_anchors: Vec<(u32, [f64; 2], [f32; 2])>,
    /// Where point labels were anchored on screen this frame.
    pub placed_points: Vec<[f32; 2]>,
    /// How the labels this frame are drawn.
    look: Look,
    candidates: Candidates,
}

/// The labels a frame tried to place, in order (see `place`), and what chose
/// them: the tiles drawn and stood in, the route guided along, and the
/// zooms between which no other label shows.
#[derive(Default)]
struct Candidates {
    tiles: Vec<TileId>,
    stand_ins: Vec<(TileId, TileId)>,
    guided: Option<Vec<u64>>,
    zooms: (f64, f64),
    keys: Vec<u64>,
}

const MAX_RECTS: usize = 256;

/// A filled rounded rectangle in screen px.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct RectInstance {
    pub rect: [f32; 4],
    pub color: u32,
    pub radius: f32,
    pub _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RectPush {
    rects: u64,
    viewport: [f32; 2],
}

/// A blended screen-space pipeline with no vertex input and no depth.
pub(crate) fn overlay_pipeline(d: &ash::Device, layout: vk::PipelineLayout, vs: &[u8], fs: &[u8], color_format: vk::Format) -> vk::Pipeline {
    overlay_pipeline_options(d, layout, vs, fs, color_format, vk::PrimitiveTopology::TRIANGLE_LIST, None)
}

fn overlay_pipeline_options(d: &ash::Device, layout: vk::PipelineLayout, vs: &[u8], fs: &[u8], color_format: vk::Format, topology: vk::PrimitiveTopology, pass: Option<u32>) -> vk::Pipeline {
    let (vs, fs) = (shader(d, vs), shader(d, fs));
    let constants = [pass.unwrap_or(0)];
    let entries = [vk::SpecializationMapEntry { constant_id: 0, offset: 0, size: 4 }];
    let specialization = vk::SpecializationInfo::default().map_entries(&entries).data(bytemuck::cast_slice(&constants));
    let mut fragment = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(fs).name(c"main");
    if pass.is_some() { fragment = fragment.specialization_info(&specialization); }
    let stages = [
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(vs).name(c"main"),
        fragment,
    ];
    let vertex = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(vk::CullModeFlags::NONE)
        .line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let depth = vk::PipelineDepthStencilStateCreateInfo::default();
    let attachment = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::ONE)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachment);
    let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
    let formats = [color_format];
    let mut rendering =
        vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats).depth_attachment_format(DEPTH_FORMAT);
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
    let pipeline = unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None).unwrap()[0] };
    unsafe {
        d.destroy_shader_module(vs, None);
        d.destroy_shader_module(fs, None);
    }
    pipeline
}

pub(crate) fn shader(device: &ash::Device, spv: &[u8]) -> vk::ShaderModule {
    let words: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None).unwrap() }
}

impl LabelRenderer {
    pub fn new(gpu: &Gpu, store: &TileStore, color_format: vk::Format) -> Self {
        let d = &gpu.device;
        let archive = store.archive();
        let font: FontHeader = archive
            .section("font")
            .get(..size_of::<FontHeader>())
            .map(|b| *bytemuck::from_bytes(b))
            .unwrap_or(FontHeader { em_px: 1.0, spread: 1.0, width: 4, height: 4, ..Default::default() });
        let infos: Vec<GlyphInfo> = bytemuck::cast_slice(archive.section("glyphs")).to_vec();
        let signs = Signs::load(&archive);
        let mut icons: Vec<IconInfo> = bytemuck::cast_slice(archive.section("icons")).to_vec();
        icons.resize(ICON_COUNT, IconInfo::default());
        let mut slots = vec![u16::MAX; infos.iter().map(|g| g.id as usize + 1).max().unwrap_or(0)];
        for (i, g) in infos.iter().enumerate() {
            slots[g.id as usize] = i as u16;
        }
        let instances = gpu.mapped_buffer(
            (FRAMES_IN_FLIGHT * MAX_GLYPHS * size_of::<GlyphInstance>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
        );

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
        let set_layout = unsafe {
            d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None).unwrap()
        };
        let atlas = atlas::Atlas::new(gpu, font, &infos, set_layout, sampler);

        let push = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .size(size_of::<Push>() as u32)];
        let layout = unsafe {
            d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&[set_layout]).push_constant_ranges(&push),
                None,
            )
            .unwrap()
        };
        let text_pipeline = |pass| overlay_pipeline_options(
            d, layout,
            include_bytes!(concat!(env!("OUT_DIR"), "/text.vert.spv")),
            include_bytes!(concat!(env!("OUT_DIR"), "/text.frag.spv")),
            color_format, vk::PrimitiveTopology::TRIANGLE_STRIP, Some(pass),
        );
        let pipeline = text_pipeline(PASS_FILLS);
        let halo_pipeline = text_pipeline(PASS_HALOS);
        let rect_push = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .size(size_of::<RectPush>() as u32)];
        let rect_layout = unsafe {
            d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&rect_push), None).unwrap()
        };
        let rect_pipeline = overlay_pipeline(
            d,
            rect_layout,
            include_bytes!(concat!(env!("OUT_DIR"), "/rect.vert.spv")),
            include_bytes!(concat!(env!("OUT_DIR"), "/rect.frag.spv")),
            color_format,
        );
        let panel_buf = gpu.mapped_buffer(
            (FRAMES_IN_FLIGHT * MAX_RECTS * size_of::<RectInstance>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
        );
        LabelRenderer {
            layout,
            pipeline,
            halo_pipeline,
            rect_layout,
            rect_pipeline,
            panel_buf,
            panel: Vec::new(),
            ui_start: 0,
            rect_count: 0,
            set_layout,
            sampler,
            atlas,
            instances,
            font,
            infos,
            slots,
            icons,
            signs,
            grid: Grid { cols: 0, rows: 0, cells: Vec::new() },
            keep_clear: Vec::new(),
            guided: None,
            scratch: Vec::with_capacity(MAX_GLYPHS),
            count: 0,
            placed: 0,
            placed_anchors: Vec::new(),
            placed_points: Vec::new(),
            upright: 0,
            look: Look::DAY,
            candidates: Candidates::default(),
        }
    }

    /// Follow the route being driven, or none: see [`Guided`].
    pub fn guide(&mut self, nav: Option<&crate::nav::Nav>) {
        let legs: Vec<&crate::nav::Planned> = nav.into_iter().flat_map(|n| n.route.iter().chain(&n.legs)).collect();
        let key: Vec<u64> = legs.iter().map(|p| p.id).collect();
        if key.is_empty() {
            self.guided = None;
        } else if self.guided.as_ref().is_none_or(|g| g.key != key) {
            let lines: Vec<&[[i32; 2]]> = legs.iter().map(|p| p.route.line.as_slice()).collect();
            let stops: Vec<[f64; 2]> = legs.iter().map(|p| p.destination).collect();
            self.guided = Some(Guided::new(key, &lines, &stops));
        }
    }

    /// Place labels from a draw set's tiles, and those of its stand-ins
    /// anchored on the tiles they stand in for, and write this frame's glyph
    /// instances, in `look`'s colors.
    pub fn place(&mut self, camera: &Camera, store: &TileStore, set: &DrawSet, slot: usize, look: Look) {
        self.look = look;
        let styles: Vec<ClassStyle> = LabelClass::ALL.iter().map(|&c| class_style(c, look)).collect();
        // A settlement's name looks as its population has it, from the
        // zoom its label gives.
        let by_population = store.archive().meta.flags & annaiki_format::archive::FLAG_POPULATION != 0;
        let style_of = |class: LabelClass, priority: u16| {
            use annaiki_format::class::*;
            if !by_population || !is_settlement(class) {
                return styles[class as usize];
            }
            let people = place_population(priority);
            ClassStyle { px: place_px(people), min_zoom: 0.0, ..styles[settlement_class(people) as usize] }
        };
        let (w, h) = (camera.viewport[0] as f32, camera.viewport[1] as f32);
        self.grid.reset(w, h);
        self.grid.insert(&self.keep_clear);
        self.scratch.clear();
        self.placed = 0;
        self.upright = 0;
        let world = camera.world_px();
        let ratio = camera.pixel_ratio as f32;

        let mut tiles: Vec<TileId> = set.tiles.clone();
        for &(a, _) in &set.stand_ins {
            if !tiles.contains(&a) {
                tiles.push(a);
            }
        }
        let tiles = tiles.as_slice();
        let tile_labels: Vec<&crate::tiles::Labels> = tiles.iter().map(|t| &store.resident[t].labels).collect();
        // Tiles in order, and each tile's place in it.
        let mut by_rank: Vec<usize> = (0..tiles.len()).collect();
        by_rank.sort_by_key(|&i| tiles[i]);
        let mut rank = vec![0u64; tiles.len()];
        for (r, &i) in by_rank.iter().enumerate() {
            rank[i] = r as u64;
        }
        // Candidates as keys, in the order they're placed: by priority, then
        // tile, then table order (stable across frames). The last frame's,
        // where nothing that chooses them has changed.
        let guided = self.guided.as_ref().map(|g| g.key.as_slice());
        let zoom = camera.zoom;
        let fresh = self.candidates.tiles == tiles
            && self.candidates.stand_ins == set.stand_ins
            && self.candidates.guided.as_deref() == guided
            && (self.candidates.zooms.0..self.candidates.zooms.1).contains(&zoom);
        if !fresh {
            let mut candidates: Vec<u64> = std::mem::take(&mut self.candidates.keys);
            candidates.clear();
            // The zooms either side of this one where a label starts or
            // stops showing.
            let (mut below, mut above) = (f64::MIN, f64::MAX);
            // Shields against settlements' names, by the half zoom.
            let half = (zoom * 2.0).floor() / 2.0;
            if by_population {
                (below, above) = (half, half + 0.5);
            }
            for (ti, t) in tiles.iter().enumerate() {
                let standing_in = ti >= set.tiles.len();
                for (li, l) in tile_labels[ti].table.iter().enumerate() {
                    if standing_in && !set.stand_ins.iter().any(|&(a, hole)| a == *t && holds(hole, *t, l.anchor)) {
                        continue;
                    }
                    let Some(class) = LabelClass::from_u8(l.class) else { continue };
                    let style = style_of(class, l.priority);
                    let (first, last) = (style.min_zoom.max(l.shown_from().unwrap_or(0.0)), style.max_zoom);
                    for z in [first, last] {
                        if z <= zoom {
                            below = below.max(z);
                        } else {
                            above = above.min(z);
                        }
                    }
                    let shown = zoom >= first && zoom < last;
                    let along = || {
                        let n = (1u64 << t.z) as f64;
                        let at = [(t.x as f64 + l.anchor[0] as f64 / EXTENT as f64) / n, (t.y as f64 + l.anchor[1] as f64 / EXTENT as f64) / n];
                        self.guided.as_ref().is_none_or(|g| g.shows(class, l.flags, at))
                    };
                    if shown && along() {
                        let priority = if by_population && class == LabelClass::Shield {
                            let first = tile_labels[ti].routes(li).iter().map(|r| r.min_zoom).min().unwrap_or(u8::MAX);
                            annaiki_format::class::shield_priority(half, annaiki_format::class::shield_step(first))
                        } else {
                            l.priority
                        };
                        candidates.push(((u16::MAX - priority) as u64) << 48 | rank[ti] << 32 | li as u64);
                    }
                }
            }
            candidates.sort_unstable();
            self.candidates = Candidates { tiles: tiles.to_vec(), stand_ins: set.stand_ins.clone(), guided: guided.map(<[u64]>::to_vec), zooms: (below, above), keys: candidates };
        }
        let candidates = std::mem::take(&mut self.candidates.keys);
        // Each tile's points to the screen.
        let projections: Vec<TileProjection> = tiles
            .iter()
            .map(|t| {
                let n = (1u64 << t.z) as f64;
                let origin = [(t.x as f64 / n - camera.center[0]) * world, (t.y as f64 / n - camera.center[1]) * world];
                camera.tile_projection(origin, world / n / EXTENT as f64)
            })
            .collect();

        let mut shown_text: HashSet<u32> = HashSet::default();
        // Where each line label was placed, to keep repeats of a name apart,
        // and the names placed.
        let mut shown_at: Vec<(u32, [f32; 2])> = Vec::new();
        let mut shown_lines: HashSet<u32> = HashSet::default();
        let mut seen_paths: HashSet<(usize, u32)> = HashSet::default();
        let mut boxes: Vec<[f32; 4]> = Vec::new();
        let mut glyphs: Vec<GlyphInstance> = Vec::new();
        let mut run: Vec<([f32; 2], [i16; 2])> = Vec::new();
        let mut cum: Vec<f32> = Vec::new();
        let mut reach: Vec<Reach> = Vec::new();
        let mut candidates_on_path: Vec<Anchor> = Vec::new();
        // A shield label's routes shown, and each one's width and height.
        let mut routes: Vec<&crate::tiles::ShieldRoute> = Vec::new();
        let mut sizes: Vec<[f32; 2]> = Vec::new();
        let mut lit = Lit::new(look.sign_light());
        self.placed_anchors.clear();
        self.placed_points.clear();
        let near_w = camera.distance();
        for &key in &candidates {
            let (ti, li) = (by_rank[(key >> 32 & 0xffff) as usize], key as u32 as usize);
            let t = tiles[ti];
            let labels = tile_labels[ti];
            let l = &labels.table[li];
            let class = LabelClass::from_u8(l.class).unwrap();
            let mut style = style_of(class, l.priority);
            style.px *= ratio;
            style.halo_px *= ratio;
            let tp = projections[ti];
            let to_screen = |p: [i16; 2]| -> Option<[f32; 2]> {
                let (s, w) = tp.project_w([p[0] as f64, p[1] as f64]);
                // Not behind the camera, nor so far off that labels would
                // crowd the horizon.
                if w < 0.2 * near_w || w > 3.0 * near_w {
                    return None;
                }
                Some([s[0] as f32, s[1] as f32])
            };

            if l.path_count < 2 {
                // A place is named once on screen.
                if shown_text.contains(&l.text_hash) {
                    continue;
                }
                boxes.clear();
                glyphs.clear();
                let Some(a) = to_screen(l.anchor) else { continue };
                if self.layout_point(l, labels, &style, a, [w, h], &mut glyphs, &mut boxes) && self.fits(&boxes, w, h) && self.commit(&boxes, &glyphs) {
                    shown_text.insert(l.text_hash);
                    self.placed_points.push(a);
                }
                continue;
            }

            // A line label: its path, once per tile. Anchors sit at fixed
            // distances along the whole named line, so they stay put as the
            // view moves: at multiples of a power-of-two spacing, the finest
            // the nearest part of the path has room for. Each anchor shows
            // where its own level's spacing fits locally, so zooming in adds
            // anchors between the existing ones and zooming out takes them
            // away again, coarsest last.
            if labels.shares_path(li) && !seen_paths.insert((ti, l.path_offset)) {
                continue;
            }
            // Shields: the routes shown at this zoom, and their width.
            routes.clear();
            sizes.clear();
            if class == LabelClass::Shield {
                routes.extend(labels.routes(li).iter().filter(|r| camera.zoom >= r.min_zoom as f64));
                if routes.is_empty() {
                    continue;
                }
                sizes.extend(routes.iter().map(|r| self.signs.template_size(r.template(&self.signs), self.marker_px(r, style.px))));
            }
            let text = if class == LabelClass::Shield {
                sizes.iter().map(|s| s[0]).sum::<f32>() + SHIELD_GAP * ratio * routes.len() as f32
            } else {
                l.width as f32 / 64.0 * style.px
            };
            let spacing = if class == LabelClass::Shield {
                (text + 300.0 * ratio).max(420.0 * ratio)
            } else {
                (text + 180.0 * ratio).max(320.0 * ratio)
            };
            let measures = labels.path_measures(li);
            let (path, along, chunks, importance) = (measures.points, measures.along, measures.chunks, measures.importance);
            let n_pts = path.len();
            // Labels are laid where the path is in front of the camera, but
            // not so far off that they would crowd the horizon. A box's
            // reach of that: wholly in range, wholly out, or to be told
            // point by point, as its corners tell (w is linear).
            let in_range = |w: f64| !(w < 0.2 * near_w || w > 3.0 * near_w);
            let reach_of = |b: [i16; 4]| {
                let ws = corners(b).map(|p| tp.w(p));
                if ws.iter().all(|&w| in_range(w)) {
                    Reach::In
                } else if ws.iter().all(|&w| w < 0.2 * near_w) || ws.iter().all(|&w| w > 3.0 * near_w) {
                    Reach::Out
                } else {
                    Reach::Some
                }
            };
            // The whole path's, and if it's in range, whether it's so far
            // off screen (its bounds' projection is) that no label on it
            // could reach the screen.
            let whole = reach_of(measures.bounds);
            if matches!(whole, Reach::Out) {
                continue;
            }
            if matches!(whole, Reach::In) {
                let off = (0.5 * text + style.px + 4.0) as f64;
                let s = corners(measures.bounds).map(|p| tp.project_w(p).0);
                if s.iter().all(|p| p[0] < -off)
                    || s.iter().all(|p| p[0] > w as f64 + off)
                    || s.iter().all(|p| p[1] < -off)
                    || s.iter().all(|p| p[1] > h as f64 + off)
                {
                    continue;
                }
            }
            // Each chunk's, if it's not all in range.
            reach.clear();
            if !matches!(whole, Reach::In) {
                reach.extend(chunks.iter().map(|c| reach_of(c.bounds)));
            }
            let point_in = |i: usize| match reach[(i / PATH_CHUNK).min(reach.len() - 1)] {
                Reach::In => true,
                Reach::Out => false,
                Reach::Some => in_range(tp.w([path[i][0] as f64, path[i][1] as f64])),
            };
            let screen = |j: usize| -> [f32; 2] {
                let (p, _) = tp.project_w([path[j][0] as f64, path[j][1] as f64]);
                [p[0] as f32, p[1] as f32]
            };
            let px_between = |a: [f32; 2], b: [f32; 2]| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            let mut i = 0;
            while i < n_pts {
                // The next run of points in range: all of them, if the whole
                // path is; else passing over whole chunks where they're all
                // out or all in.
                let r0 = if matches!(whole, Reach::In) {
                    i = n_pts;
                    0
                } else {
                    while i < n_pts && !point_in(i) {
                        let k = i / PATH_CHUNK;
                        i = if i.is_multiple_of(PATH_CHUNK) && k < reach.len() && matches!(reach[k], Reach::Out) {
                            (i + PATH_CHUNK + 1).min(n_pts)
                        } else {
                            i + 1
                        };
                    }
                    let r0 = i;
                    while i < n_pts {
                        let k = i / PATH_CHUNK;
                        if i.is_multiple_of(PATH_CHUNK) && k < reach.len() && matches!(reach[k], Reach::In) {
                            i = (i + PATH_CHUNK).min(n_pts - 1);
                            if i == n_pts - 1 {
                                i = n_pts;
                            }
                            continue;
                        }
                        if !point_in(i) {
                            break;
                        }
                        i += 1;
                    }
                    r0
                };
                if i < r0 + 2 {
                    continue;
                }
                let r1 = i - 1;
                // The most screen px a tile unit spans anywhere on the run,
                // and a path unit, as the path's bounds bound them where
                // they're in range.
                let largest = tp.max_scale(measures.bounds.map(|v| v as f64), 0.2 * near_w);
                let densest = largest * measures.most;
                // The points that matter on screen: the run simplified (to
                // `tolerance` tile units), its ends kept. The next and last
                // such points after and before a point, past whole chunks
                // with none.
                let next = |mut j: usize, tolerance: f32| -> usize {
                    j += 1;
                    while j < r1 && importance[j] <= tolerance {
                        let k = j / PATH_CHUNK;
                        if j.is_multiple_of(PATH_CHUNK) && chunks[k].importance <= tolerance {
                            j += PATH_CHUNK;
                        } else {
                            j += 1;
                        }
                    }
                    j.min(r1)
                };
                let prev = |mut j: usize, tolerance: f32| -> usize {
                    j -= 1;
                    while j > r0 && importance[j] <= tolerance {
                        let k = j / PATH_CHUNK;
                        if (j + 1).is_multiple_of(PATH_CHUNK) && chunks[k].importance <= tolerance {
                            j = j.saturating_sub(PATH_CHUNK);
                        } else {
                            j -= 1;
                        }
                    }
                    j.max(r0)
                };
                // Too short on screen for the name, with room either side:
                // as far apart as its ends are, it's long enough; nearer,
                // measured along.
                let enough = text + 16.0 * ratio;
                if px_between(screen(r0), screen(r1)) < enough {
                    // Measured on the path in full, but for points in line.
                    let (mut total, mut j, mut at) = (0.0f32, r0, screen(r0));
                    while j < r1 && total < enough {
                        let k = next(j, 0.0);
                        let s = screen(k);
                        total += px_between(at, s);
                        (j, at) = (k, s);
                    }
                    if total < enough {
                        continue;
                    }
                }
                // Anchors at multiples of the finest spacing the run has room
                // for where it's densest. As its bounds bound it, that may be
                // finer than the run has room for, but the anchors that adds
                // all fall short where they are.
                if densest <= 0.0 {
                    continue;
                }
                let finest = (spacing as f64 / densest).log2().ceil().exp2();
                let off = 0.5 * text + style.px + 4.0;
                let (g0, g1) = (along[r0], along[r1]);
                let (k0, k1) = ((g0 / finest).ceil() as i64, (g1 / finest).floor() as i64);
                candidates_on_path.clear();
                // How many of the run's points are at or before an anchor,
                // anchors coming in order along it; and the last segment's
                // length on screen, and chunk's most px per unit.
                let mut before = 0;
                let mut seg: Option<(usize, f32)> = None;
                let mut chunk_scale: Option<(usize, f64)> = None;
                for k in k0..=k1.min(k0 + 512) {
                    // An anchor's level: the coarsest spacing it's a multiple of.
                    let level = if k == 0 { f64::MAX } else { finest * (1u64 << k.trailing_zeros()) as f64 };
                    let g = k as f64 * finest;
                    // Its segment of the path: whether there's room for its
                    // level here, and where on the map it is.
                    while r0 + before <= r1 && along[r0 + before] <= g {
                        before += 1;
                    }
                    let j = r0 + before.clamp(1, r1 - r0) - 1;
                    let units = along[j + 1] - along[j];
                    if units <= 0.0 {
                        continue;
                    }
                    let f = ((g - along[j]) / units).clamp(0.0, 1.0);
                    let seg_px = match seg {
                        Some((at, px)) if at == j => px,
                        _ => seg.insert((j, px_between(screen(j), screen(j + 1)))).1,
                    };
                    if level * (seg_px as f64 / units) < spacing as f64 {
                        continue;
                    }
                    // Anchors belong to the tile they fall in, so a path
                    // shared through tile buffers isn't labelled twice.
                    let (a0, a1) = (path[j], path[j + 1]);
                    let local = [a0[0] as f64 + f * (a1[0] as f64 - a0[0] as f64), a0[1] as f64 + f * (a1[1] as f64 - a0[1] as f64)];
                    if !(0.0..EXTENT as f64).contains(&local[0]) || !(0.0..EXTENT as f64).contains(&local[1]) {
                        continue;
                    }
                    let n = (1u64 << t.z) as f64;
                    let world = [(t.x as f64 + local[0] / EXTENT as f64) / n, (t.y as f64 + local[1] / EXTENT as f64) / n];
                    // Where the anchor is on screen, projected itself: under
                    // perspective a fraction of the way along in the map isn't
                    // that fraction along on screen, and interpolating would
                    // slide the anchor along a long segment as the view moves.
                    let (s, _) = tp.project_w(local);
                    let s = [s[0] as f32, s[1] as f32];
                    // None of it on screen, so it can't fit.
                    if s[0] < -off || s[0] > w + off || s[1] < -off || s[1] > h + off {
                        continue;
                    }
                    // The path as the label is laid along it, simplified to a
                    // quarter of a pixel as it is here, and as it may be a
                    // label's length away, nearer the camera: the kept points
                    // either side of the anchor, and how far along between
                    // them it is. Finer, a wiggle too small to see would turn
                    // the glyphs on it.
                    let here = match chunk_scale {
                        Some((at, scale)) if at == j / PATH_CHUNK => scale,
                        _ => chunk_scale.insert((j / PATH_CHUNK, tp.max_scale(chunks[j / PATH_CHUNK].bounds.map(|v| v as f64), 0.2 * near_w))).1,
                    };
                    let tolerance = (LAYOUT_TOLERANCE / (2.0 * here)) as f32;
                    let j0 = if j == r0 || importance[j] > tolerance { j } else { prev(j, tolerance) };
                    let (a, b) = (screen(j0), screen(next(j0, tolerance)));
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let len = d[0].hypot(d[1]);
                    let into = if len > 0.0 { (((s[0] - a[0]) * d[0] + (s[1] - a[1]) * d[1]) / len).clamp(0.0, len) } else { 0.0 };
                    candidates_on_path.push(Anchor { level, g, kept: j0, into, world, tolerance });
                }
                // Coarse anchors first, so the ones already showing keep
                // their place as finer ones come and go.
                candidates_on_path.sort_by(|a, b| b.level.total_cmp(&a.level).then(a.g.total_cmp(&b.g)));
                // How far along the path from its anchor a label reaches:
                // its text either way, or for shields, upright about the
                // anchor, nowhere.
                // Set upright along a diagonal, CJK spreads out by up to √2.
                let half = if class == LabelClass::Shield {
                    0.0
                } else if self.sets_upright(l, labels) {
                    0.5 * text * std::f32::consts::SQRT_2 * UPRIGHT_SPACING + 1.0
                } else {
                    0.5 * text + 1.0
                };
                for &Anchor { kept: j0, into, world, tolerance, .. } in candidates_on_path.iter() {
                    // The run as far either side of the anchor's segment as
                    // the label could reach.
                    run.clear();
                    let (mut j, mut back) = (j0, 0.0f32);
                    run.push((screen(j), path[j]));
                    while j > r0 && back < half {
                        j = prev(j, tolerance);
                        let s = screen(j);
                        back += px_between(s, run[run.len() - 1].0);
                        run.push((s, path[j]));
                    }
                    run.reverse();
                    let first = run.len() - 1;
                    let (mut j, mut ahead) = (next(j0, tolerance), 0.0f32);
                    run.push((screen(j), path[j]));
                    while j < r1 && ahead < half {
                        j = next(j, tolerance);
                        let s = screen(j);
                        ahead += px_between(run[run.len() - 1].0, s);
                        run.push((s, path[j]));
                    }
                    cum.clear();
                    cum.push(0.0);
                    let mut total = 0.0f32;
                    for w2 in run.windows(2) {
                        total += px_between(w2[0].0, w2[1].0);
                        cum.push(total);
                    }
                    let at = cum[first] + into.min(cum[first + 1] - cum[first]);
                    let Some((on_screen, _)) = point_at(&run, &cum, at) else { continue };
                    boxes.clear();
                    glyphs.clear();
                    let laid = if class == LabelClass::Shield {
                        self.layout_shields(&routes, &sizes, style.px, ratio, &run, &cum, at, [w, h], &mut lit, &mut glyphs, &mut boxes).then_some(false)
                    } else {
                        self.layout_along(l, labels, &style, &run, &cum, at, [w, h], &mut glyphs, &mut boxes)
                    };
                    let Some(upright) = laid.filter(|_| self.fits(&boxes, w, h)) else { continue };
                    let mid = boxes[boxes.len() / 2];
                    let centre = [(mid[0] + mid[2]) * 0.5, (mid[1] + mid[3]) * 0.5];
                    let repeat = shown_lines.contains(&l.text_hash)
                        && shown_at.iter().any(|&(hash, p)| {
                            hash == l.text_hash && (p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2) < (REPEAT_PX * ratio).powi(2)
                        });
                    if !repeat && self.commit(&boxes, &glyphs) {
                        self.upright += upright as u32;
                        shown_at.push((l.text_hash, centre));
                        shown_lines.insert(l.text_hash);
                        self.placed_anchors.push((l.text_hash, world, on_screen));
                    }
                }
            }
        }
        self.candidates.keys = candidates;
        if std::env::var_os("ANNAIKI_SHIELD_TEST").is_some() {
            self.shield_test(ratio, camera.viewport[0] as f32);
        }
        self.ui_start = self.scratch.len() as u32;
        self.panel.clear();
        let _ = slot;
    }

    /// Add a screen-space panel: its glyphs over its rects, over the map.
    pub fn add_panel(&mut self, glyphs: &[SignGlyph], rects: &[RectInstance]) {
        let mut lit = Lit::new(self.look.sign_light());
        let instances: Vec<GlyphInstance> =
            glyphs.iter().filter_map(|g| self.sign_glyph(&SignGlyph { color: lit.get(g.color), halo: lit.get(g.halo), ..*g })).collect();
        self.scratch.extend(instances);
        self.panel.extend(rects.iter().map(|r| RectInstance { color: lit.get(r.color), ..*r }));
    }

    /// Hand this frame's glyphs and panel rects to the GPU.
    pub fn upload(&mut self, slot: usize) {
        self.scratch.truncate(MAX_GLYPHS);
        self.panel.truncate(MAX_RECTS);
        self.atlas.upload(slot, &self.infos, self.scratch.iter().map(|g| (g.glyph & 0xffff) as usize));
        self.count = self.scratch.len() as u32;
        self.rect_count = self.panel.len() as u32;
        // SAFETY: this slot's previous frame has finished.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytemuck::cast_slice::<_, u8>(&self.scratch).as_ptr(),
                self.instances.ptr.add(slot * MAX_GLYPHS * size_of::<GlyphInstance>()),
                self.scratch.len() * size_of::<GlyphInstance>(),
            );
            std::ptr::copy_nonoverlapping(
                bytemuck::cast_slice::<_, u8>(&self.panel).as_ptr(),
                self.panel_buf.ptr.add(slot * MAX_RECTS * size_of::<RectInstance>()),
                self.panel.len() * size_of::<RectInstance>(),
            );
        }
    }

    fn instance(&self, id: u16, pos: [f32; 2], dir: [f32; 2], style: &ClassStyle) -> Option<GlyphInstance> {
        self.glyph(id, pos, dir, style.px, style.fill, style.halo, style.halo_px)
    }

    #[allow(clippy::too_many_arguments)]
    fn glyph(&self, id: u16, pos: [f32; 2], dir: [f32; 2], px: f32, fill: u32, halo: u32, halo_px: f32) -> Option<GlyphInstance> {
        let slot = *self.slots.get(id as usize)?;
        (slot != u16::MAX).then(|| GlyphInstance {
            pos,
            dir,
            scale: px / self.font.em_px,
            glyph: slot as u32 | ((halo_px * 16.0) as u32).min(0x7fff) << 16,
            fill,
            halo,
        })
    }

    /// Draw an icon centred at `at` for text of `px`; returns its half size
    /// (see `icon_half`).
    fn icon(&self, icon: u8, at: [f32; 2], px: f32, out: &mut Vec<GlyphInstance>) -> f32 {
        let info = self.icons[icon as usize];
        // A badge, ringed and lettered.
        let c = |day, night| self.look.pair(day, night);
        let (color, ring) = match icon {
            ICON_PARKING => (c(0x3166d4, 0x3166d4), c(0xffffff, 0xffffff)),
            ICON_PARKING_ENTRANCE => (c(0x24489a, 0x24489a), c(0xffffff, 0xffffff)),
            ICON_BUS => (c(0x2f8a5a, 0x2f8a5a), c(0xffffff, 0xffffff)),
            ICON_RAIL => (c(0x4d4d5c, 0x4d4d5c), c(0xffffff, 0xffffff)),
            ICON_TRAM => (c(0x6a4fb3, 0x6a4fb3), c(0xffffff, 0xffffff)),
            ICON_DOT => (c(0x8a7a68, 0x8a7a68), c(0xffffff, 0xffffff)),
            _ => (c(0x777777, 0x777777), c(0xffffff, 0xffffff)),
        };
        let icon_px = icon_px(icon, px);
        let ring = pack(ring, 1.0);
        if let Some(g) = self.glyph(info.shape, at, [1.0, 0.0], icon_px, pack(color, 1.0), ring, 1.0) {
            out.push(g);
        }
        if info.letter != 0 {
            let letter_px = icon_px * 0.62;
            let x = at[0] - info.letter_width as f32 / 64.0 * letter_px * 0.5;
            let baseline = at[1] + 0.36 * letter_px;
            if let Some(g) = self.glyph(info.letter, [x, baseline], [1.0, 0.0], letter_px, ring, ring, 0.0) {
                out.push(g);
            }
        }
        self.icon_half(icon, px)
    }

    /// An icon's half size, drawn for text of `px`.
    fn icon_half(&self, icon: u8, px: f32) -> f32 {
        // Rounded square half extent: 11 atlas px of a 28 px em.
        icon_px(icon, px) * 11.0 / self.font.em_px.max(1.0) + 1.0
    }

    /// Lay a point label about its anchor; false where it wouldn't fit on
    /// a `viewport` sized screen.
    #[allow(clippy::too_many_arguments)]
    fn layout_point(
        &self,
        l: &Label,
        labels: &crate::tiles::Labels,
        style: &ClassStyle,
        anchor: [f32; 2],
        viewport: [f32; 2],
        out: &mut Vec<GlyphInstance>,
        boxes: &mut Vec<[f32; 4]>,
    ) -> bool {
        let width = l.width as f32 / 64.0 * style.px;
        let pad = 0.2 * style.px;
        let mut x0 = anchor[0] - width * 0.5;
        let icon = l.flags & ICON_MASK;
        let icon = (icon != ICON_NONE && (icon as usize) < ICON_COUNT).then_some(icon);
        if let Some(icon) = icon {
            // Icon on the anchor, any text to its right.
            let half = self.icon_half(icon, style.px);
            boxes.push([anchor[0] - half, anchor[1] - half, anchor[0] + half, anchor[1] + half]);
            x0 = anchor[0] + half + 0.25 * style.px;
        }
        // Centre the x-height on the anchor.
        let baseline = anchor[1] + 0.36 * style.px;
        let text = icon.is_none() || l.glyph_count != 0;
        if text {
            boxes.push([x0 - pad, baseline - 0.95 * style.px - pad, x0 + width + pad, baseline + 0.3 * style.px + pad]);
        }
        if !boxes.iter().all(|&b| self.fits_box(b, viewport)) {
            return false;
        }
        if let Some(icon) = icon {
            self.icon(icon, anchor, style.px, out);
        }
        if text {
            for g in labels.glyphs(l) {
                let x = x0 + g.x as f32 / 64.0 * style.px;
                if let Some(i) = self.instance(g.id, [x, baseline], [1.0, 0.0], style) {
                    out.push(i);
                }
            }
        }
        true
    }

    /// The height a route's marker is drawn for shields `px` tall.
    fn marker_px(&self, r: &crate::tiles::ShieldRoute, px: f32) -> f32 {
        marker_height(&self.signs, r.template(&self.signs), &r.route, px)
    }

    /// Shields for a road's routes, upright and side by side, centred where
    /// the road is `at` along the run, each its size as drawn `height` tall;
    /// false where they wouldn't fit on a `viewport` sized screen.
    #[allow(clippy::too_many_arguments)]
    fn layout_shields(
        &self,
        routes: &[&crate::tiles::ShieldRoute],
        sizes: &[[f32; 2]],
        height: f32,
        ratio: f32,
        run: &[([f32; 2], [i16; 2])],
        cum: &[f32],
        at: f32,
        viewport: [f32; 2],
        lit: &mut Lit,
        out: &mut Vec<GlyphInstance>,
        boxes: &mut Vec<[f32; 4]>,
    ) -> bool {
        let Some((p, _)) = point_at(run, cum, at) else { return false };
        let gap = SHIELD_GAP * ratio;
        let total = sizes.iter().map(|s| s[0]).sum::<f32>() + gap * (routes.len() - 1) as f32;
        let pad = 2.0 * ratio;
        let tall = sizes.iter().map(|s| s[1]).fold(height, f32::max);
        let b = [p[0] - total * 0.5 - pad, p[1] - tall * 0.5 - pad, p[0] + total * 0.5 + pad, p[1] + tall * 0.5 + pad];
        if !self.fits_box(b, viewport) {
            return false;
        }
        boxes.push(b);
        let mut x = p[0] - total * 0.5;
        let mut sign = Vec::new();
        for (r, s) in routes.iter().zip(sizes) {
            self.signs.shield_from(r.template(&self.signs), &r.route, [x + s[0] * 0.5, p[1]], self.marker_px(r, height), &mut sign);
            x += s[0] + gap;
        }
        for g in &mut sign {
            g.color = lit.get(g.color);
        }
        out.extend(sign.iter().filter_map(|g| self.sign_glyph(g)));
        true
    }

    /// Every shield kind at a few sizes, for checking against the drawings.
    fn shield_test(&mut self, ratio: f32, width: f32) {
        let r = |kind: u8, number: &str, county: &str| Route { kind, number: number.into(), county: county.into(), direction: 0 };
        // `ANNAIKI_SHIELD_TEST=all` for every template the archive holds, at
        // card and map sizes; `map` for each as the map sizes it, a row a
        // region.
        let test = std::env::var("ANNAIKI_SHIELD_TEST").unwrap_or_default();
        if test == "all" || test == "map" {
            // Each kind and region with one to four characters, its
            // templates as they're chosen for each.
            let mut kinds: Vec<(u8, String)> = self.signs.templates().into_iter().map(|(kind, region, _)| (kind, region)).collect();
            kinds.dedup();
            // A country's markers each with a legend as long as it's drawn
            // for, in its class's letters.
            let countries: Vec<Route> = self
                .signs
                .templates()
                .into_iter()
                .filter(|t| t.0 == SHIELD_COUNTRY)
                .map(|(_, region, digits)| {
                    let prefix = match region.as_str() {
                        "GB:M" | "AU:M" | "ZA:M" => "M",
                        "GB:A" | "GB:AP" | "AU:A" | "MY:S" => "A",
                        "GB:B" | "AU:B" => "B",
                        "AU:C" => "C",
                        "FR:A" | "IT:A" => "A ",
                        "FR:N" => "N ",
                        "FR:D" => "D ",
                        "FR:C" => "C ",
                        "FR:M" => "M ",
                        "FR:E" | "DE:E" | "IT:E" => "E ",
                        "ES:E" => "E-",
                        r if r.starts_with("ES:") => "N-",
                        "IT:SS" => "SS ",
                        "IT:SR" => "SR ",
                        "IT:SP" => "SP",
                        "IT:SC" => "SC ",
                        "IT:RA" => "RA ",
                        "CN:G" | "CN:GR" => "G",
                        "CN:X" => "X",
                        r if r.starts_with("CN:S") => "S",
                        "ZA:N" => "N",
                        "ZA:R2" | "ZA:R3" => "R",
                        "MY:E" | "PH:E" | "AE:E" | "NL:E" | "BE:E" => "E",
                        "IN:NH" => "NH",
                        "IN:NE" => "NE",
                        "IN:SH" => "SH",
                        "PK:M" => "M-",
                        "PK:N" => "N-",
                        "VN:QL" => "QL.",
                        "VN:CT" => "CT.",
                        "VN:DT" => "ĐT.",
                        "VN:DH" => "ĐH.",
                        "BR:F" => "BR ",
                        "AE:D" => "D",
                        "PL:A" | "NL:A" | "BE:A" => "A",
                        "PL:S" => "S",
                        "PL:E" | "CZ:E" => "E ",
                        "NL:N" | "BE:N" => "N",
                        "NL:S" => "s",
                        "BE:R" => "R",
                        "TR:O" => "O-",
                        "TR:D" => "D-",
                        "TR:E" => "E-",
                        "TR:IL" => "06-",
                        _ => "",
                    };
                    let n = (digits as usize).saturating_sub(prefix.chars().count()).max(1);
                    let county = match region.as_str() {
                        r if r.starts_with("CN:S:") => format!("{r}\t"),
                        r if r.starts_with("BR:") => format!("{r}\tSP"),
                        r => r.to_owned(),
                    };
                    r(SHIELD_COUNTRY, &format!("{prefix}{}", &"4271960"[..n.min(7)]), &county)
                })
                .collect();
            kinds.retain(|k| k.0 != SHIELD_COUNTRY);
            let routes: Vec<Route> = kinds
                .into_iter()
                .flat_map(|(kind, region)| {
                    let county = match kind {
                        _ if !region.is_empty() => region,
                        SHIELD_COUNTY => "DODGE".to_owned(),
                        SHIELD_ON_MUNICIPAL => "WELLINGTON\tCOUNTY".to_owned(),
                        _ => String::new(),
                    };
                    ["1", "21", "127", "1960"].map(|n| r(kind, n, &county))
                })
                .chain(countries)
                .collect();
            let mut sign = Vec::new();
            let mut y = 12.0 * ratio;
            let map = test == "map";
            for size in [std::env::var("ANNAIKI_SHIELD_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(if map { 21.0 } else { 40.0 })] {
                let px = size * ratio;
                let mut x = 12.0 * ratio;
                let mut tall = px;
                let mut region = "";
                for route in &routes {
                    let h = if map {
                        marker_height(&self.signs, self.signs.template_index(route), route, px)
                    } else {
                        px
                    };
                    let w = self.signs.shield_width(route, h);
                    let here = match route.kind {
                        SHIELD_COUNTRY => annaiki_format::countries::country_of(&route.county),
                        SHIELD_STATE | SHIELD_MX_STATE => "states",
                        _ => "",
                    };
                    let next = map && here != region;
                    region = here;
                    if next || x + w > width - 12.0 * ratio {
                        x = 12.0 * ratio;
                        y += tall + 10.0 * ratio;
                        tall = px;
                    }
                    // A row's region, lettered before it.
                    if next {
                        self.signs.text(SERIES_D, here, [x, y + 0.75 * px], 0.4 * px, 0xFF00_0000, &mut sign);
                        x += 3.0 * px;
                    }
                    let sh = self.signs.shield_height(route, h);
                    tall = tall.max(sh);
                    self.signs.shield(route, [x + w * 0.5, y + sh * 0.5], h, &mut sign);
                    x += w + 8.0 * ratio;
                }
                y += tall + 18.0 * ratio;
            }
            let instances: Vec<GlyphInstance> = sign.iter().filter_map(|g| self.sign_glyph(g)).collect();
            self.scratch.extend(instances);
            return;
        }
        // `ANNAIKI_SHIELD_TEST=ca` for Canada's markers.
        let canada = std::env::var("ANNAIKI_SHIELD_TEST").is_ok_and(|v| v == "ca");
        let rows = if canada {
            [
                vec![r(SHIELD_TRANS_CANADA, "1", ""), r(SHIELD_TRANS_CANADA, "16", ""), r(SHIELD_TRANS_CANADA, "185", ""), r(SHIELD_AB_PRIMARY, "2", ""), r(SHIELD_AB_PRIMARY, "216", ""), r(SHIELD_AB_SECONDARY, "592", "")],
                vec![r(SHIELD_ON_KINGS, "401", ""), r(SHIELD_ON_KINGS, "17", ""), r(SHIELD_ON_QEW, "QEW", ""), r(SHIELD_ON_TOLL, "407", ""), r(SHIELD_ON_SECONDARY, "537", ""), r(SHIELD_QC_AUTOROUTE, "20", ""), r(SHIELD_QC_AUTOROUTE, "440", ""), r(SHIELD_QC_ROUTE, "132", "")],
                vec![r(SHIELD_BC, "99", ""), r(SHIELD_SK_PRIMARY, "11", ""), r(SHIELD_SK_SECONDARY, "602", ""), r(SHIELD_MB_PTH, "100", ""), r(SHIELD_MB_PR, "207", ""), r(SHIELD_NB_ARTERIAL, "7", ""), r(SHIELD_NS_100, "102", ""), r(SHIELD_NS_ROUTE, "7", ""), r(SHIELD_NL, "1", "")],
            ]
        } else {
            [
                vec![r(SHIELD_INTERSTATE, "5", ""), r(SHIELD_INTERSTATE, "96", ""), r(SHIELD_INTERSTATE, "696", ""), r(SHIELD_BUSINESS_LOOP, "69", ""), r(SHIELD_BUSINESS_LOOP, "196", "")],
                vec![r(SHIELD_BUSINESS_SPUR, "75", ""), r(SHIELD_BUSINESS_SPUR, "526", ""), r(SHIELD_US, "27", ""), r(SHIELD_US, "127", ""), r(SHIELD_US_BUSINESS, "27", ""), r(SHIELD_US_BUSINESS, "127", ""), r(SHIELD_STATE, "21", "")],
                vec![r(SHIELD_STATE, "115", ""), r(SHIELD_STATE, "1000", ""), r(SHIELD_MI_TRUNKLINE, "21", ""), r(SHIELD_MI_TRUNKLINE, "153", ""), r(b'C', "16", "STRAFFORD"), r(b'C', "A", "DODGE"), r(b'C', "612", "")],
            ]
        };
        let mut sign = Vec::new();
        let mut y = 20.0 * ratio;
        for (size, row) in [(96.0, &rows[0]), (96.0, &rows[1]), (96.0, &rows[2]), (36.0, &rows[0]), (21.0, &rows[1])] {
            let h = size * ratio;
            let tall = row.iter().map(|r| self.signs.shield_height(r, h)).fold(h, f32::max);
            let mut x = 20.0 * ratio;
            for route in row.iter() {
                let w = self.signs.shield_width(route, h);
                self.signs.shield(route, [x + w * 0.5, y + tall * 0.5], h, &mut sign);
                x += w + 12.0 * ratio;
            }
            y += tall + 12.0 * ratio;
        }
        let instances: Vec<GlyphInstance> = sign.iter().filter_map(|g| self.sign_glyph(g)).collect();
        self.scratch.extend(instances);
    }

    /// A sign glyph as an instance: no halo, its own scale.
    fn sign_glyph(&self, g: &SignGlyph) -> Option<GlyphInstance> {
        let slot = *self.slots.get(g.id as usize)?;
        (slot != u16::MAX).then_some(GlyphInstance {
            pos: g.pos,
            dir: [1.0, 0.0],
            scale: g.scale,
            glyph: slot as u32
                | ((g.halo_px * 16.0) as u32).min(0x7fff) << 16
                | (annaiki_format::signs::is_shield_layer(g.id) as u32) << 31,
            fill: g.color,
            halo: g.halo,
        })
    }

    /// Whether boxes are wholly on screen and clear of placed labels.
    fn fits(&self, boxes: &[[f32; 4]], w: f32, h: f32) -> bool {
        !boxes.is_empty() && boxes.iter().all(|&b| self.fits_box(b, [w, h]))
    }

    /// Whether a box is wholly on a screen this size and clear of placed
    /// labels.
    fn fits_box(&self, b: [f32; 4], [w, h]: [f32; 2]) -> bool {
        const MARGIN: f32 = 2.0;
        b[0] >= MARGIN && b[2] <= w - MARGIN && b[1] >= MARGIN && b[3] <= h - MARGIN && self.grid.free(&[b])
    }

    /// Claim the boxes and emit the glyphs, if there's room for them.
    fn commit(&mut self, boxes: &[[f32; 4]], glyphs: &[GlyphInstance]) -> bool {
        if self.scratch.len() + glyphs.len() > MAX_GLYPHS {
            return false;
        }
        self.grid.insert(boxes);
        self.scratch.extend_from_slice(glyphs);
        self.placed += 1;
        true
    }

    /// How a glyph is set in vertical text: upright as the glyph given, or
    /// None, turned with the line.
    fn upright(&self, id: u16) -> Option<u16> {
        let slot = *self.slots.get(id as usize)?;
        let v = self.infos.get(slot as usize)?.vertical;
        (slot != u16::MAX && v != VERTICAL_SIDEWAYS).then_some(v)
    }

    /// Whether a label has glyphs set upright where its line runs steeply.
    fn sets_upright(&self, l: &Label, labels: &crate::tiles::Labels) -> bool {
        self.font.upright_baseline > 0.0 && labels.glyphs(l).iter().any(|g| self.upright(g.id).is_some())
    }

    /// Lay a line label's glyphs along a screen polyline, centred `at` along
    /// it, reading left to right; CJK text where the line runs steeply is
    /// [set upright](Self::layout_upright): whether it was. None where it
    /// bends too sharply, runs out, or a glyph wouldn't fit on a `viewport`
    /// sized screen.
    #[allow(clippy::too_many_arguments)]
    fn layout_along(
        &self,
        l: &Label,
        labels: &crate::tiles::Labels,
        style: &ClassStyle,
        run: &[([f32; 2], [i16; 2])],
        cum: &[f32],
        at: f32,
        viewport: [f32; 2],
        out: &mut Vec<GlyphInstance>,
        boxes: &mut Vec<[f32; 4]>,
    ) -> Option<bool> {
        let glyphs = labels.glyphs(l);
        let width = l.width as f32 / 64.0 * style.px;
        if self.sets_upright(l, labels) {
            // The way the line runs across the label's length: steeper than
            // UPRIGHT_SLOPE, its CJK stands upright.
            let half = width * 0.5;
            let ends = (point_at(run, cum, (at - half).max(0.0)), point_at(run, cum, (at + half).min(*cum.last().unwrap_or(&0.0))));
            if let (Some((a, _)), Some((b, _))) = ends {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.hypot(dy);
                if len > 0.0 && (dy / len).abs() > UPRIGHT_SLOPE {
                    return self.layout_upright(glyphs, width, style, run, cum, at, [dx / len, dy / len], viewport, out, boxes).then_some(true);
                }
            }
        }
        // Reading direction: the way the path heads left to right here.
        let (_, d0) = point_at(run, cum, at)?;
        let sign = if d0[0] < 0.0 { -1.0 } else { 1.0 };
        let mut last_angle: Option<f32> = None;
        for (i, g) in glyphs.iter().enumerate() {
            let x = g.x as f32 / 64.0 * style.px;
            let next = glyphs.get(i + 1).map_or(width, |n| n.x as f32 / 64.0 * style.px);
            let centre = x + (next - x) * 0.5 - width * 0.5;
            let (p, dir) = point_at(run, cum, at + sign * centre)?;
            let dir = [dir[0] * sign, dir[1] * sign];
            if bends(&mut last_angle, dir, 0.6) {
                return None;
            }
            let r = 0.55 * style.px;
            let b = [p[0] - r, p[1] - r, p[0] + r, p[1] + r];
            if !self.fits_box(b, viewport) {
                return None;
            }
            boxes.push(b);
            // Pen at the glyph's left on the baseline, which sits a little
            // below the path so the text is centred on the road.
            let half = (next - x) * 0.5;
            let drop = 0.36 * style.px;
            let pen = [p[0] - dir[0] * half - dir[1] * drop, p[1] - dir[1] * half + dir[0] * drop];
            if let Some(inst) = self.instance(g.id, pen, dir, style) {
                out.push(inst);
            }
        }
        Some(false)
    }

    /// Lay a label along a steep line with its CJK upright, as vertical
    /// text sets it: each such glyph in its vertical form, unturned, in an em
    /// square of its own along the line, the squares spaced so they don't
    /// overlap where the line runs diagonally; the rest (Latin, digits)
    /// turned with the line. Read top to bottom where it's steeper than
    /// diagonal, else left to right. False where it bends too sharply, runs
    /// out, or a glyph wouldn't fit on a `viewport` sized screen.
    #[allow(clippy::too_many_arguments)]
    fn layout_upright(
        &self,
        glyphs: &[annaiki_format::tile::Glyph],
        width: f32,
        style: &ClassStyle,
        run: &[([f32; 2], [i16; 2])],
        cum: &[f32],
        at: f32,
        chord: [f32; 2],
        viewport: [f32; 2],
        out: &mut Vec<GlyphInstance>,
        boxes: &mut Vec<[f32; 4]>,
    ) -> bool {
        let px = style.px;
        // The way along the run that reads forward.
        let Some((_, d0)) = point_at(run, cum, at) else { return false };
        let down = chord[1].abs() >= chord[0].abs();
        let sign = if (if down { d0[1] } else { d0[0] }) < 0.0 { -1.0 } else { 1.0 };
        let square = UPRIGHT_SPACING * px / chord[0].abs().max(chord[1].abs());
        // Each glyph's advance, and its vertical form if it's set upright.
        let advances = glyphs.iter().enumerate().map(|(i, g)| {
            let x = g.x as f32 / 64.0 * px;
            let next = glyphs.get(i + 1).map_or(width, |n| n.x as f32 / 64.0 * px);
            (next - x, self.upright(g.id))
        });
        let length: f32 = advances.clone().map(|(a, v)| if v.is_some() { square } else { a }).sum();
        let mut along = -length * 0.5;
        let mut last_angle: Option<f32> = None;
        for (g, (advance, vertical)) in glyphs.iter().zip(advances) {
            let size = if vertical.is_some() { square } else { advance };
            let centre = along + size * 0.5;
            along += size;
            let Some((p, dir)) = point_at(run, cum, at + sign * centre) else { return false };
            let dir = [dir[0] * sign, dir[1] * sign];
            if bends(&mut last_angle, dir, 0.8) {
                return false;
            }
            let r = 0.55 * px;
            let b = [p[0] - r, p[1] - r, p[0] + r, p[1] + r];
            if !self.fits_box(b, viewport) {
                return false;
            }
            boxes.push(b);
            match vertical {
                // Centred in its em square, the square centred on the line.
                Some(v) => {
                    let pen = [p[0] - advance * 0.5, p[1] + (self.font.upright_baseline - 0.5) * px];
                    if let Some(inst) = self.instance(v, pen, [1.0, 0.0], style) {
                        out.push(inst);
                    }
                }
                // Turned with the line, reading along it (top to bottom, its
                // tops face right).
                None => {
                    let (half, drop) = (advance * 0.5, 0.36 * px);
                    let pen = [p[0] - dir[0] * half - dir[1] * drop, p[1] - dir[1] * half + dir[0] * drop];
                    if let Some(inst) = self.instance(g.id, pen, dir, style) {
                        out.push(inst);
                    }
                }
            }
        }
        true
    }

    /// Upload new SDF texels before starting the map's rendering pass.
    pub fn prepare(&mut self, gpu: &Gpu, cmd: vk::CommandBuffer, slot: usize, store: &TileStore) {
        self.atlas.prepare(gpu, cmd, slot, store.archive().section("atlas"));
    }

    pub fn record(&self, d: &ash::Device, cmd: vk::CommandBuffer, slot: usize, viewport: [f32; 2]) {
        if self.count == 0 && self.rect_count == 0 {
            return;
        }
        let push = Push {
            instances: self.instances.address + (slot * MAX_GLYPHS * size_of::<GlyphInstance>()) as u64,
            rects: self.atlas.rects(slot),
            viewport,
            atlas_size: self.atlas.size(),
            spread: self.font.spread,
            shield_spread: annaiki_format::signs::SHIELD_SPREAD,
        };
        // A range of glyphs, halos first, then fills.
        let glyphs = |count: u32, first: u32| {
            if count == 0 { return; }
            unsafe {
                d.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT, 0, bytemuck::bytes_of(&push));
            }
            for pass in [PASS_HALOS, PASS_FILLS] {
                unsafe {
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, if pass == PASS_HALOS { self.halo_pipeline } else { self.pipeline });
                    d.cmd_draw(cmd, 4, count, 0, first);
                }
            }
        };
        unsafe {
            d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.atlas.set()], &[]);
            // Map labels, then panels: their backgrounds, then their glyphs.
            glyphs(self.ui_start.min(self.count), 0);
            if self.rect_count > 0 {
                let rp = RectPush {
                    rects: self.panel_buf.address + (slot * MAX_RECTS * size_of::<RectInstance>()) as u64,
                    viewport,
                };
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.rect_pipeline);
                d.cmd_push_constants(cmd, self.rect_layout, vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT, 0, bytemuck::bytes_of(&rp));
                d.cmd_draw(cmd, 6 * self.rect_count, 1, 0, 0);
                d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.atlas.set()], &[]);
            }
            if self.count > self.ui_start {
                glyphs(self.count - self.ui_start, self.ui_start);
            }
        }
    }

    pub fn destroy(&self, d: &ash::Device) {
        self.atlas.destroy(d);
        unsafe {
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_pipeline(self.halo_pipeline, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_pipeline(self.rect_pipeline, None);
            d.destroy_pipeline_layout(self.rect_layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_sampler(self.sampler, None);
        }
        self.instances.destroy(d);
        self.panel_buf.destroy(d);
        let _ = &self.infos;
    }
}

/// How large an icon is drawn for text of `px`: shapes are a little under
/// an em, so a little over the text.
fn icon_px(icon: u8, px: f32) -> f32 {
    if icon == ICON_DOT { px * 0.7 } else { px * 1.45 }
}

/// Whether the line turns more than `limit` radians from the last glyph's
/// direction, noting this one's.
fn bends(last: &mut Option<f32>, dir: [f32; 2], limit: f32) -> bool {
    let angle = dir[1].atan2(dir[0]);
    if let Some(a) = *last {
        let mut d = (angle - a).abs();
        if d > std::f32::consts::PI {
            d = 2.0 * std::f32::consts::PI - d;
        }
        if d > limit {
            return true;
        }
    }
    *last = Some(angle);
    false
}

/// The screen point `d` along a run and the run's unit direction there.
fn point_at(run: &[([f32; 2], [i16; 2])], cum: &[f32], d: f32) -> Option<([f32; 2], [f32; 2])> {
    if d < 0.0 || d > *cum.last()? {
        return None;
    }
    let i = cum.partition_point(|&c| c <= d).clamp(1, cum.len() - 1) - 1;
    let (a, b) = (run[i].0, run[i + 1].0);
    let len = cum[i + 1] - cum[i];
    if len <= 1e-3 {
        return None;
    }
    let dir = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    let t = d - cum[i];
    Some(([a[0] + dir[0] * t, a[1] + dir[1] * t], dir))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// A route 1 km east from Kanda, its stop at the end.
    /// Beside the route, cues and intersections show and shops don't; off
    /// it, neither; at the stop, everything; places and streets always.
    #[test]
    fn guided_keeps_cues_along_the_route() {
        let (a, b) = ([139.760, 35.695], [139.771, 35.695]);
        let line = [a, b].map(|p| [(p[0] * 1e7) as i32, (p[1] * 1e7) as i32]);
        let g = Guided::new(vec![1], &[&line], &[b]);
        // Metres north of the route, 300 m along it.
        let at = |north: f64| mercator([139.7633, 35.695 + north / 111_000.0]);
        assert!(g.shows(LabelClass::Poi, ICON_DOT | LABEL_CUE, at(20.0)));
        assert!(g.shows(LabelClass::Junction, ICON_NONE, at(0.0)));
        assert!(!g.shows(LabelClass::Poi, ICON_DOT, at(20.0)));
        assert!(!g.shows(LabelClass::Landmark, ICON_NONE, at(20.0)));
        assert!(!g.shows(LabelClass::Poi, ICON_DOT | LABEL_CUE, at(200.0)));
        assert!(g.shows(LabelClass::Poi, ICON_DOT, mercator([139.7705, 35.6955])));
        assert!(g.shows(LabelClass::Neighbourhood, ICON_NONE, at(500.0)));
        assert!(g.shows(LabelClass::Street, ICON_NONE, at(500.0)));
    }

    /// A z10 tile standing in for its z12 child (1, 2), and points of it.
    /// Only those in the child's square are its labels there.
    #[test]
    fn stand_in_labels_on_their_hole() {
        let (t, hole) = (TileId::new(10, 5, 7), TileId::new(12, 21, 30));
        let q = EXTENT as i16 / 4;
        assert!(holds(hole, t, [q + 1, 2 * q + 1]));
        assert!(holds(hole, t, [2 * q - 1, 3 * q - 1]));
        assert!(!holds(hole, t, [2 * q, 2 * q + 1]));
        assert!(!holds(hole, t, [q - 1, 2 * q + 1]));
    }
}
