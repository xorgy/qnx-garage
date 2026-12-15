use annaiki::app::{App, drive_camera, nav_framing};
use annaiki::appearance::Appearance;
use annaiki::camera::{self, Camera};
use annaiki::controls::BTN_LEFT;
use annaiki::gpu::Gpu;
use annaiki::headless::{Frame, Headless, Timer, command_buffers, open_store, panels, record, route_lines, vehicle_box};
use annaiki::input::Input;
use annaiki::labels::LabelRenderer;
use annaiki::render::{self, FRAMES_IN_FLIGHT, Renderer, RouteLine, RouteStyle};
use annaiki::style::ThemeMode;
use annaiki::target::Swapchain;
use annaiki::tiles::TileStore;
use annaiki::ui::render::UiRenderer;
use annaiki::{exits, gps, interface, nav, nmea, panel};
use annaiki_pacer::present::{Presentation, monotonic_ns};
use ash::vk;
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use annaiki::macos::{State as WindowState, Window};
#[cfg(target_os = "qnx")]
use annaiki::qnx::{State as WindowState, Window};
#[cfg(not(any(target_os = "macos", target_os = "qnx")))]
use annaiki::wayland::{State as WindowState, Window};

/// QNX's malloc() is slow for small blocks: a thread cache in front of it.
#[cfg(target_os = "qnx")]
#[global_allocator]
static ALLOCATOR: annaiki_tcache::ThreadCache = annaiki_tcache::ThreadCache;

struct Args {
    archive: PathBuf,
    center: (f64, f64),
    zoom: f64,
    bearing: f64,
    pitch: f64,
    size: (u32, u32),
    scale: f64,
    screenshot: Option<PathBuf>,
    demo: bool,
    /// Inject a pointer drag at this rate, to measure the interactive path.
    input_hz: Option<f64>,
    /// Pan with pointer motion, no button needed: for driving the real input
    /// path from a virtual device.
    pan_on_hover: bool,
    hide_cursor: bool,
    /// Drive along a freeway corridor ("I96 E"), from `drive_at` km.
    drive: Option<String>,
    drive_at: f32,
    /// A routing file, if not the one beside the archive.
    routing: Option<PathBuf>,
    /// Plan a route to here, or to the best match for words (from
    /// `route_from`, or the view's centre).
    route_to: Option<nav::Destination>,
    /// Open search with this, as though typed.
    find: Option<String>,
    /// Steps for the interface before a screenshot: `open`, `type=...`,
    /// `context=route|nearby|map`, `pick=N`, `voice=listening|recognizing`.
    ui: Vec<String>,
    route_from: Option<[f64; 2]>,
    prefs: annaiki_route::metric::Preferences,
    /// The car, as its energy goes, and how full it starts (a share).
    vehicle: annaiki_route::energy::Vehicle,
    level: Option<f64>,
    /// The air outside, °C, as the car would read it.
    outside: Option<f64>,
    /// Drive along the route planned, from `drive_at` km.
    drive_route: bool,
    /// gpsd's address, or None not to use one.
    gpsd: Option<String>,
    /// Where the driven car's NMEA goes: served over TCP at an address, and
    /// written to a file, FIFO or pseudo-terminal.
    nmea_listen: Option<String>,
    nmea_out: Option<PathBuf>,
    /// The driven car's position read back from gpsd, fed by those.
    drive_fix_gpsd: bool,
    /// Start with the view following the vehicle.
    follow: bool,
    /// Day, night, or the system's mode.
    theme: ThemeMode,
    /// The map's and interface's light relative to full.
    brightness: f32,
    trace: Option<PathBuf>,
    /// Per-frame app timeline, written on exit.
    frame_log: Option<PathBuf>,
}

fn parse_args() -> Args {
    let raw: Vec<String> = std::env::args()
        .skip(1)
        .flat_map(|a| match a.split_once('=') {
            Some((f, v)) if a.starts_with("--") => vec![f.to_owned(), v.to_owned()],
            _ => vec![a],
        })
        .collect();
    let usage = || -> ! {
        eprintln!(
            "usage: annaiki <archive.akt> [--center lon,lat] [--zoom z] [--bearing deg] [--pitch deg] \
             [--size WxH] [--scale ratio] [--screenshot out.png] [--demo] [--input-hz rate] [--pan-on-hover] [--hide-cursor] [--drive CORRIDOR] [--drive-at km] [--trace frames.csv] [--frame-log app.csv] \
             [--routing file.akr] [--route-to lon,lat|words] [--route-from lon,lat] [--find words] [--ui steps] [--avoid highways,tolls,ferries,unpaved] [--shortest | --eco] [--vehicle electric|combustion|file] [--level share] [--outside celsius] [--drive-route] \
             [--gpsd host:port | --gpsd off] [--nmea-listen host:port] [--nmea-out path] [--drive-fix internal|gpsd] [--follow] [--theme auto|day|night] [--brightness 0..1]"
        );
        std::process::exit(2)
    };
    let mut args = Args {
        archive: PathBuf::new(),
        // St Johns, Michigan.
        center: (-84.5592, 43.0011),
        zoom: 14.0,
        bearing: 0.0,
        pitch: 0.0,
        size: (1280, 800),
        scale: 1.0,
        screenshot: None,
        demo: false,
        input_hz: None,
        pan_on_hover: false,
        hide_cursor: false,
        drive: None,
        drive_at: 0.0,
        routing: None,
        route_to: None,
        find: None,
        ui: Vec::new(),
        route_from: None,
        prefs: Default::default(),
        vehicle: Default::default(),
        level: None,
        outside: None,
        drive_route: false,
        gpsd: Some("127.0.0.1:2947".into()),
        nmea_listen: None,
        nmea_out: None,
        drive_fix_gpsd: false,
        follow: false,
        theme: ThemeMode::Auto,
        brightness: 1.0,
        trace: None,
        frame_log: None,
    };
    let mut it = raw.into_iter();
    let mut positional = Vec::new();
    while let Some(a) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--center" => {
                let v = val();
                let (lon, lat) = v.split_once(',').unwrap_or_else(|| usage());
                args.center = (lon.parse().unwrap_or_else(|_| usage()), lat.parse().unwrap_or_else(|_| usage()));
            }
            "--zoom" => args.zoom = val().parse().unwrap_or_else(|_| usage()),
            "--bearing" => args.bearing = val().parse::<f64>().unwrap_or_else(|_| usage()).to_radians(),
            "--pitch" => args.pitch = val().parse::<f64>().unwrap_or_else(|_| usage()).to_radians(),
            "--size" => {
                let v = val();
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage());
                args.size = (w.parse().unwrap_or_else(|_| usage()), h.parse().unwrap_or_else(|_| usage()));
            }
            "--screenshot" => args.screenshot = Some(val().into()),
            "--scale" => args.scale = val().parse().unwrap_or_else(|_| usage()),
            "--trace" => args.trace = Some(val().into()),
            "--frame-log" => args.frame_log = Some(val().into()),
            "--demo" => args.demo = true,
            "--pan-on-hover" => args.pan_on_hover = true,
            "--hide-cursor" => args.hide_cursor = true,
            "--drive" => args.drive = Some(val()),
            "--drive-at" => args.drive_at = val().parse().unwrap_or_else(|_| usage()),
            "--routing" => args.routing = Some(val().into()),
            "--route-to" => args.route_to = Some(nav::Destination::parse(&val())),
            "--route-from" => {
                let v = val();
                let (lon, lat) = v.split_once(',').unwrap_or_else(|| usage());
                args.route_from = Some([lon.parse().unwrap_or_else(|_| usage()), lat.parse().unwrap_or_else(|_| usage())]);
            }
            "--find" => args.find = Some(val()),
            "--ui" => args.ui.extend(val().split(';').map(str::to_owned)),
            "--avoid" => {
                let v = val();
                args.prefs.avoid_highways = v.contains("highways");
                args.prefs.avoid_tolls = v.contains("tolls");
                args.prefs.avoid_ferries = v.contains("ferries");
                args.prefs.avoid_unpaved = v.contains("unpaved");
            }
            "--shortest" => args.prefs.objective = annaiki_route::metric::Objective::Shortest,
            "--eco" => args.prefs.objective = annaiki_route::metric::Objective::Economical,
            "--vehicle" => {
                let v = val();
                let (vehicle, level) = match v.as_str() {
                    "electric" => (annaiki_route::energy::ELECTRIC, None),
                    "combustion" => (annaiki_route::energy::COMBUSTION, None),
                    path => {
                        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
                        annaiki_route::energy::Vehicle::parse(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
                    }
                };
                args.vehicle = vehicle;
                args.level = args.level.or(level);
            }
            "--level" => {
                let v = val();
                let x: f64 = v.trim_end_matches('%').parse().unwrap_or_else(|_| usage());
                args.level = Some(if v.ends_with('%') || x > 1.0 { x / 100.0 } else { x }.clamp(0.0, 1.0));
            }
            "--outside" => args.outside = Some(val().parse().unwrap_or_else(|_| usage())),
            "--drive-route" => args.drive_route = true,
            "--gpsd" => {
                let v = val();
                args.gpsd = (v != "off").then_some(v);
            }
            "--nmea-listen" => args.nmea_listen = Some(val()),
            "--nmea-out" => args.nmea_out = Some(val().into()),
            "--drive-fix" => {
                args.drive_fix_gpsd = match val().as_str() {
                    "internal" => false,
                    "gpsd" => true,
                    _ => usage(),
                }
            }
            "--follow" => args.follow = true,
            "--theme" => args.theme = ThemeMode::parse(&val()).unwrap_or_else(|| usage()),
            "--brightness" => args.brightness = val().parse::<f32>().ok().filter(|b| (0.0..=1.0).contains(b)).unwrap_or_else(|| usage()),
            "--input-hz" => args.input_hz = Some(val().parse().unwrap_or_else(|_| usage())),
            s if s.starts_with("--") => usage(),
            _ => positional.push(a),
        }
    }
    if positional.len() != 1 {
        usage();
    }
    args.archive = positional.remove(0).into();
    args
}

fn main() {
    #[cfg(target_os = "qnx")]
    assert!(annaiki_tcache::system_aligns(), "malloc() aligns to less than the thread cache assumes");
    let args = parse_args();
    // Before there's a window: what can't be opened, or isn't an archive.
    if let Err(e) = check_archive(&args.archive) {
        eprintln!("{}: {e}", args.archive.display());
        std::process::exit(1);
    }
    if args.screenshot.is_some() { screenshot(&args) } else { run(&args) }
    report_pager();
}

/// Whether a file starts as a tile archive does.
fn check_archive(path: &std::path::Path) -> std::io::Result<()> {
    use std::io::Read;
    let mut magic = [0; annaiki_format::archive::MAGIC.len()];
    match std::fs::File::open(path)?.read_exact(&mut magic) {
        Err(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => Err(e),
        Ok(()) if magic == annaiki_format::archive::MAGIC => Ok(()),
        _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a tile archive (.akt)")),
    }
}

/// What paging the files took, if they were paged.
fn report_pager() {
    #[cfg(any(target_os = "linux", target_os = "qnx"))]
    {
        let s = annaiki_pager::stats();
        if s.pool > 0 {
            eprintln!(
                "pager: {} chunks read ({} MiB, {:.1} ms, {:.0} us each), {:.1} ms mapping, {} soft faults, {} evicted, pool {} MiB",
                s.reads,
                s.bytes_read >> 20,
                s.read_ns as f64 * 1e-6,
                s.read_ns as f64 * 1e-3 / s.reads.max(1) as f64,
                s.map_ns as f64 * 1e-6,
                s.soft,
                s.evictions,
                s.pool >> 20
            );
        }
    }
}

fn screenshot(args: &Args) {
    let extent = [(args.size.0 as f64 * args.scale).round() as u32, (args.size.1 as f64 * args.scale).round() as u32];
    let mut h = Headless::new(&args.archive, extent);
    let extent = h.extent;
    let mut camera = Camera::from_lon_lat(args.center.0, args.center.1, args.zoom, [extent.width as f64, extent.height as f64]);
    camera.pixel_ratio = args.scale;
    camera.bearing = args.bearing;
    camera.pitch = args.pitch.min(camera::MAX_PITCH);
    let exit_index = exits::ExitIndex::load(&h.store.archive());
    if let Some(name) = &args.drive {
        let corridor = exit_index.find(name).unwrap_or_else(|| panic!("no corridor {name}"));
        drive_camera(&mut camera, &exit_index, corridor, args.drive_at * 1000.0);
    }
    let mut nav = open_nav(args, &camera);
    // A still shows everything it will.
    if let Some(n) = &mut nav {
        n.gather_latin();
        n.inline = true;
    }
    // Following: where the vehicle is, once gpsd says (a while to wait).
    let mut vehicle = None;
    if args.follow
        && let Some(addr) = &args.gpsd
    {
        let mut gps = gps::Gps::start(addr.clone());
        let t = std::time::Instant::now();
        while gps.fix().is_none() && t.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        vehicle = gps.vehicle(0.0);
        match vehicle {
            Some((ll, heading)) => {
                eprintln!("vehicle at {:.5},{:.5} heading {heading:.0}", ll[0], ll[1]);
                camera.set_lon_lat(ll);
                camera.set_heading(heading.to_radians());
                nav_framing(&mut camera);
                if let Some(n) = &mut nav {
                    if let Some(to) = args.route_to.as_ref().filter(|_| waits_for_fix(args)) {
                        n.plan_to(ll, Some(heading), to);
                    }
                    n.follow(ll, heading, true, std::time::Instant::now());
                }
            }
            None => eprintln!("no fix from gpsd"),
        }
    }
    // The interface, scripted: searches answered here and now, and none
    // of what the viewer remembers read or kept.
    let mut iface = interface::Interface::with_state(nav.as_ref(), None);
    iface.inline = true;
    let mut app = App::new(camera, nav, iface);
    app.scale = args.scale;
    app.following = args.follow;
    app.exits = Some(exit_index);
    app.theme_mode = args.theme;
    app.brightness = args.brightness;
    if args.drive_route {
        app.drive_from(args.drive_at as f64 * 1000.0);
        app.cruise();
    }
    if args.theme == ThemeMode::Auto {
        app.system_dark = Appearance::start().dark_within(std::time::Duration::from_secs(1));
    }
    if let Some(text) = &args.find {
        app.iface.shell.script("open");
        app.iface.shell.script(&format!("type={text}"));
    }
    let layout = |app: &mut App, k: usize| {
        app.iface.layout(&app.camera, app.nav.as_ref(), app.following, app.can_follow(vehicle), 0.0, &[], &[], k as f64 * 0.05, 0.05, None);
        app.iface.fonts.end_frame();
    };
    let update = |app: &mut App| {
        let car = app.car(vehicle);
        app.iface.update(&mut app.nav, &mut app.camera, car, &mut app.following, 0.05);
    };
    for step in &args.ui {
        // The map moved by hand, by logical px.
        if let Some((dx, dy)) = step.strip_prefix("pan=").and_then(|d| d.split_once(',')) {
            let (dx, dy): (f64, f64) = (dx.parse().unwrap_or(0.0), dy.parse().unwrap_or(0.0));
            let camera = &mut app.camera;
            let k = camera.pixel_ratio / camera.world_px();
            camera.center = [camera.center[0] + dx * k, camera.center[1] + dy * k];
        } else {
            // The exit list laid out, for what's pressed in it.
            app.exit_panel(h.signs());
            layout(&mut app, 0);
            app.iface.shell.script(step);
        }
        update(&mut app);
        // Let the sheet settle, and what it asks for happen.
        for k in 0..30 {
            layout(&mut app, k);
            update(&mut app);
        }
    }
    for _ in 0..60 {
        update(&mut app);
    }
    let sustain: usize = std::env::var("ANNAIKI_SUSTAIN").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let shot = h.render(&mut app, vehicle, sustain);
    if std::env::var_os("ANNAIKI_DUMP_LABELS").is_some() {
        let camera = app.camera;
        let world = camera.world_px();
        for (hash, w, s) in &shot.anchors {
            // And how far from the anchor's own projection it was laid.
            let p = camera.project([(w[0] - camera.center[0]) * world, (w[1] - camera.center[1]) * world]);
            let off = ((p[0] - s[0] as f64).powi(2) + (p[1] - s[1] as f64).powi(2)).sqrt();
            println!("anchor {hash:08x} {:.9} {:.9} off {off:.2}", w[0], w[1]);
        }
    }
    let path = args.screenshot.as_ref().unwrap();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(file, shot.width, shot.height);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(&shot.rgba).unwrap();
    eprintln!("wrote {}", path.display());
}

/// A slow scripted flight, to exercise pacing under steady load.
fn demo_camera(start: &Camera, t: f64) -> Camera {
    let mut c = *start;
    c.bearing = start.bearing + t * 0.15;
    c.pitch = 0.55 + 0.45 * (t * 0.21).sin();
    c.zoom = start.zoom + 1.5 * (t * 0.13).sin();
    let r = 0.0018 * (t * 0.05).sin();
    c.center[0] += r * (t * 0.07).cos() * 0.05;
    c.center[1] += r * (t * 0.07).sin() * 0.05;
    c
}

fn run(args: &Args) {
    let mut window = Window::open("annaiki", args.size, args.hide_cursor);
    let gpu = Gpu::new(true);
    let surface_fn = ash::khr::surface::Instance::new(&gpu.entry, &gpu.instance);
    let mut surface = window.create_surface(&gpu.entry, &gpu.instance);
    assert!(unsafe { surface_fn.get_physical_device_surface_support(gpu.physical, gpu.queue_family, surface) }.unwrap());
    let support = unsafe { gpu.present.surface(&gpu.entry, &gpu.instance, gpu.physical, surface) };
    eprintln!("present support: wait2 {} timing {}", support.present_wait2, support.present_timing);

    let (arena, mut store) = open_store(&gpu, &args.archive, window.waker());
    let mut swapchain = Swapchain::new(&gpu, surface, &surface_fn, &support, window.buffer_size(), vk::SwapchainKHR::null());
    let mut renderer = Renderer::new(&gpu, swapchain.format);
    let mut labels = LabelRenderer::new(&gpu, &store, swapchain.format);
    let mut timer = Timer::new(&gpu);
    let mut presentation = Presentation::new();
    if let Some(path) = &args.trace {
        presentation.set_trace(Some(Box::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()))));
    }
    unsafe { presentation.reset(&gpu.instance, &gpu.device, swapchain.swapchain, &support, window.refresh_hz()) };

    let (pool, cmds) = command_buffers(&gpu, FRAMES_IN_FLIGHT as u32);
    let d = &gpu.device;
    let fences: Vec<vk::Fence> = (0..FRAMES_IN_FLIGHT)
        .map(|_| unsafe { d.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None).unwrap() })
        .collect();
    let acquired: Vec<vk::Semaphore> =
        (0..FRAMES_IN_FLIGHT).map(|_| unsafe { d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None).unwrap() }).collect();

    let size = |s: &Swapchain| [s.extent.width as f64, s.extent.height as f64];
    let mut camera = Camera::from_lon_lat(args.center.0, args.center.1, args.zoom, size(&swapchain));
    camera.pixel_ratio = window.pixel_ratio() * args.scale;
    eprintln!(
        "surface {:?} at scale {}, buffer {:?}, content scale {}",
        window.state.size,
        window.pixel_ratio(),
        window.buffer_size(),
        camera.pixel_ratio
    );
    camera.bearing = args.bearing;
    camera.pitch = args.pitch.min(camera::MAX_PITCH);
    let demo_start = camera;
    let nav = open_nav(args, &camera);
    let mut route_line = RouteLine::new(&gpu);
    let mut gps = args.gpsd.clone().map(gps::Gps::start);
    let iface = interface::Interface::new(nav.as_ref());
    let mut ui_renderer = UiRenderer::new(&gpu, iface.fonts.atlas.size, swapchain.format);
    let mut app = App::new(camera, nav, iface);
    app.speaker = app.nav.as_ref().and_then(|_| annaiki::speak::Speaker::start());
    app.scale = args.scale;
    app.controls.panning = args.pan_on_hover;
    let exit_index = exits::ExitIndex::load(&store.archive());
    app.corridor = args.drive.as_ref().map(|n| (exit_index.find(n).unwrap_or_else(|| panic!("no corridor {n}")), args.drive_at * 1000.0));
    if let Some((c, along)) = app.corridor {
        drive_camera(&mut app.camera, &exit_index, c, along);
    }
    app.exits = Some(exit_index);
    app.following = args.follow;
    app.theme_mode = args.theme;
    app.brightness = args.brightness;
    if let Some(addr) = &args.nmea_listen {
        match nmea::Feed::serve(addr) {
            Ok(f) => app.nmea.push(f),
            Err(e) => eprintln!("nmea: {addr}: {e}"),
        }
    }
    if let Some(path) = &args.nmea_out {
        app.nmea.push(nmea::Feed::write(path));
    }
    app.fix_from_service = args.drive_fix_gpsd && gps.is_some();
    app.settle_look();
    let appearance = Appearance::start();
    // A route to plan from the vehicle once there's a fix.
    app.pending_to = args.route_to.clone().filter(|_| waits_for_fix(args));
    if let Some(text) = &args.find {
        app.iface.shell.script("open");
        app.iface.shell.script(&format!("type={text}"));
    }
    let mut ui_time = 0.0f64;
    if app.following {
        nav_framing(&mut app.camera);
    }
    if args.drive_route {
        app.drive_from(args.drive_at as f64 * 1000.0);
    }
    let mut frame: u64 = 0;
    let mut dirty = true;
    let mut recreate = false;
    let mut last_time: Option<u64> = None;
    let start_ns = monotonic_ns();
    let mut stats = Stats::default();
    let mut idled = false;
    // Timeline per frame: see FRAME_LOG_COLUMNS.
    let mut timeline: Vec<[u64; 14]> = Vec::with_capacity(if args.frame_log.is_some() { 1 << 16 } else { 0 });
    let mut loop_top = monotonic_ns();
    let mut events_before = window.state.pointer_events;

    // Synthetic drag: the next event time and how many were sent.
    let input_period = args.input_hz.map(|hz| (1e9 / hz) as u64);
    let mut next_input = monotonic_ns();
    let input_epoch = next_input;
    let mut inputs = 0u64;
    let synthesize = |window: &mut Window, next: &mut u64, n: &mut u64, viewport: [f64; 2]| {
        let Some(period) = input_period else { return };
        let now = monotonic_ns();
        // Optional drag-and-pause rhythm: ANNAIKI_BURST=move_ms,pause_ms.
        if let Some((m, p)) = std::env::var("ANNAIKI_BURST").ok().and_then(|v| {
            let (m, p) = v.split_once(',')?;
            Some((m.parse::<u64>().ok()? * 1_000_000, p.parse::<u64>().ok()? * 1_000_000))
        }) {
            let phase = (*next - input_epoch) % (m + p);
            if phase >= m {
                *next += m + p - phase;
            }
        }
        while *next <= now {
            if *n == 0 {
                window.state.input.push(Input::PointerMove { x: viewport[0] * 0.5, y: viewport[1] * 0.5 });
                window.state.input.push(Input::Button { button: BTN_LEFT, pressed: true });
            }
            let t = *n as f64 / 125.0;
            let (x, y) = (viewport[0] * 0.5 + 200.0 * t.cos(), viewport[1] * 0.5 + 200.0 * t.sin());
            window.state.input.push(Input::PointerMove { x, y });
            *n += 1;
            *next += period;
        }
    };
    handle_signals();
    while !window.state.closed && !app.controls.quit && !QUIT.load(std::sync::atomic::Ordering::Relaxed) {
        window.poll();
        if window.state.closed {
            // (what it showed on may be gone, too)
            break;
        }
        // The system's light or dark mode, heard at least twice a second
        // while idle.
        dirty |= app.hear_system(appearance.dark());
        synthesize(&mut window, &mut next_input, &mut inputs, app.camera.viewport);
        let input = std::mem::take(&mut window.state.input);
        let text = std::mem::take(&mut window.state.text);
        let had_input = !input.is_empty() || !text.is_empty();
        dirty |= had_input;
        dirty |= app.input(&input, &text, window.pixel_ratio());
        dirty |= store.receive(frame);
        dirty |= app.nav.as_mut().is_some_and(|n| n.latin_arrived());
        let tracking = app.following || gps.as_ref().is_some_and(|g| g.fix().is_some());
        let animating = args.demo
            || app.fading()
            || app.corridor.is_some()
            || app.driving()
            || tracking
            || app.controls.target_zoom.is_some()
            || !app.controls.keys.is_empty()
            || app.iface.animating()
            || window.repeating();
        if window.state.resized || window.state.rescaled {
            window.state.resized = false;
            window.state.rescaled = false;
            recreate = true;
        }
        if !dirty && !animating && !recreate {
            // Idle: nothing to draw until input or a tile arrives, or the
            // caret blinks.
            let blink = app.iface.redraw_in();
            let timeout = match (input_period, blink) {
                (Some(_), _) => (next_input.saturating_sub(monotonic_ns()) / 1_000_000) as i32,
                (None, Some(b)) => (b * 1000.0).ceil() as i32,
                (None, None) => 500,
            };
            let before = monotonic_ns();
            window.wait(timeout, Some(store.event_fd));
            if blink.is_some_and(|b| (monotonic_ns() - before) as f64 * 1e-9 >= b) {
                dirty = true;
            }
            // The interface's clock runs while idle, for its blink.
            ui_time += (monotonic_ns() - before) as f64 * 1e-9;
            last_time = None;
            idled = true;
            continue;
        }

        // After sitting idle, this frame became wanted only now: the wait
        // was for input, not frame time.
        let was_idle = idled;
        let wanted = if std::mem::take(&mut idled) { monotonic_ns() } else { 0 };
        let t_decided = monotonic_ns();
        let slot = (frame % FRAMES_IN_FLIGHT as u64) as usize;
        unsafe { d.wait_for_fences(&[fences[slot]], true, u64::MAX).unwrap() };
        let t_fence = monotonic_ns();
        // (a slot's first frame has no timestamps before it)
        if timer.ids[slot] != 0
            && let Some(ms) = timer.read(d, slot)
        {
            stats.gpu_ms.push(ms);
        }

        if recreate {
            recreate = false;
            unsafe { d.device_wait_idle().unwrap() };
            // A display's new mode is a new surface, which the old
            // swapchain can't hand over to.
            let renewed = window.renew_surface();
            let on = renewed.unwrap_or(surface);
            // (on Wayland, only its formats tell)
            let lost = Some(vk::Result::ERROR_SURFACE_LOST_KHR);
            if unsafe {
                surface_fn.get_physical_device_surface_capabilities(gpu.physical, on).err() == lost
                    || surface_fn.get_physical_device_surface_formats(gpu.physical, on).err() == lost
            } {
                eprintln!("the window's surface was lost");
                if renewed.is_some() {
                    unsafe { surface_fn.destroy_surface(on, None) };
                }
                break;
            }
            let old = swapchain.swapchain;
            swapchain.destroy_resources(d);
            swapchain = Swapchain::new(&gpu, on, &surface_fn, &support, window.buffer_size(), if renewed.is_some() { vk::SwapchainKHR::null() } else { old });
            unsafe { swapchain.loader.destroy_swapchain(old, None) };
            if renewed.is_some() {
                unsafe { surface_fn.destroy_surface(surface, None) };
                surface = on;
            }
            unsafe { presentation.reset(&gpu.instance, d, swapchain.swapchain, &support, window.refresh_hz()) };
            app.camera.viewport = size(&swapchain);
            app.camera.pixel_ratio = window.pixel_ratio() * args.scale;
        }

        let image = match unsafe {
            swapchain.loader.acquire_next_image(swapchain.swapchain, u64::MAX, acquired[slot], vk::Fence::null())
        } {
            // Suboptimal, it's still an image to draw and its semaphore is
            // signaled: shown, then replaced.
            Ok((i, suboptimal)) => {
                recreate |= suboptimal;
                i as usize
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                recreate = true;
                continue;
            }
            Err(vk::Result::ERROR_SURFACE_LOST_KHR) => {
                eprintln!("the window's surface was lost");
                break;
            }
            Err(e) => panic!("acquire: {e:?}"),
        };

        let t_acquired = monotonic_ns();
        // Where the display reports only when frames were shown, tell the
        // pacer when they were ready, too: each frame in flight that's done
        // (its fence signalled, so its slot's timestamps are its own).
        if presentation.wants_gpu_ready() {
            for s in 0..FRAMES_IN_FLIGHT {
                if timer.ids[s] == 0 || unsafe { d.get_fence_status(fences[s]) } != Ok(true) {
                    continue;
                }
                if presentation.trusts_gpu_clock() {
                    if let Some((id, ready)) = timer.ready(d, s) {
                        presentation.gpu_timing(true);
                        presentation.gpu_ready(id, ready);
                    }
                } else if let Some(ms) = timer.read(d, s) {
                    presentation.gpu_timing(true);
                    presentation.gpu_took(timer.ids[s], (ms * 1e6) as u64);
                }
            }
        }
        // Sleeps until the frame's scheduled start.
        presentation.begin_after(wanted);
        let cpu_start = monotonic_ns();
        let events_at_start = window.state.pointer_events;
        // Input sampled as late as possible, for the time the frame shows.
        window.poll();
        synthesize(&mut window, &mut next_input, &mut inputs, app.camera.viewport);
        let input = std::mem::take(&mut window.state.input);
        let text = std::mem::take(&mut window.state.text);
        app.input(&input, &text, window.pixel_ratio());
        // Animation's clock: the frame's predicted display time, never
        // before the last frame's, as a missed prediction falls back to
        // sampling time.
        let display_ns = last_time.unwrap_or(0).max(presentation.frame_timing().evaluated_ns());
        let dt = last_time.map_or(0.0, |t| (display_ns - t) as f64 * 1e-9).min(0.1);
        last_time = Some(display_ns);
        let vehicle = gps.as_mut().and_then(|g| g.vehicle(dt));
        app.advance(dt, vehicle, std::time::Instant::now());
        if std::mem::take(&mut app.iface.paste) {
            window.paste();
        }
        if args.demo {
            let camera = &mut app.camera;
            *camera = Camera { viewport: camera.viewport, pixel_ratio: camera.pixel_ratio, ..demo_camera(&demo_start, (display_ns - start_ns) as f64 * 1e-9) };
        }
        dirty = false;

        let t_sampled = monotonic_ns();
        let camera = app.camera;
        let cover = camera.cover(&store.zooms);
        store.request(&render::wanted(&cover, &store.zooms), frame, FRAMES_IN_FLIGHT as u64);
        let set = render::draw_set(&cover, &store);
        let tiles = &set.tiles;
        let t_tiles = monotonic_ns();
        labels.keep_clear = vehicle_box(&camera, app.car(vehicle)).into_iter().collect();
        labels.guide(app.nav.as_ref().filter(|_| app.following));
        labels.place(&camera, &store, &set, slot, app.look());
        let exits = panels(&mut app, &mut labels);
        ui_time += dt;
        let (following, can_follow) = (app.following, app.can_follow(vehicle));
        app.iface.paint(&mut ui_renderer, slot, &camera, app.nav.as_ref(), following, can_follow, exits.1, exits.0.as_slice(), &exits.2, ui_time, dt as f32);
        window.set_text_field(app.iface.text_field(args.scale).as_ref());
        if app.following && vehicle.is_none() {
            gps_status(gps.as_ref(), &mut labels, &camera);
        }
        labels.upload(slot);
        let lines = route_lines(&app);
        let refs: Vec<(&[[f64; 2]], RouteStyle)> = lines.iter().map(|(l, s)| (l.as_slice(), *s)).collect();
        route_line.set(slot, &refs);
        let route = (!lines.is_empty()).then_some(&route_line);
        let t_labels = monotonic_ns();
        let f = Frame {
            color: swapchain.images[image],
            color_view: swapchain.views[image],
            depth: swapchain.depth.image,
            depth_view: swapchain.depth.view,
            extent: swapchain.extent,
            final_layout: vk::ImageLayout::PRESENT_SRC_KHR,
            tiles: &set,
            look: app.look(),
        };
        record(&gpu, &mut renderer, &mut labels, &timer, cmds[slot], slot, &camera, &store, arena.buffer, &f, route, &mut ui_renderer, |_| {});
        let t_recorded = monotonic_ns();
        unsafe {
            d.reset_fences(&[fences[slot]]).unwrap();
            let wait = [vk::SemaphoreSubmitInfo::default()
                .semaphore(acquired[slot])
                .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)];
            let signal = [vk::SemaphoreSubmitInfo::default()
                .semaphore(swapchain.rendered[image])
                .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)];
            let cmd_info = [vk::CommandBufferSubmitInfo::default().command_buffer(cmds[slot])];
            d.queue_submit2(
                gpu.queue,
                &[vk::SubmitInfo2::default().wait_semaphore_infos(&wait).signal_semaphore_infos(&signal).command_buffer_infos(&cmd_info)],
                fences[slot],
            )
            .unwrap();
        }
        stats.cpu_ms.push((monotonic_ns() - cpu_start) as f64 / 1e6);
        stats.tiles = tiles.len();
        stats.draws = renderer.draws;

        let swapchains = [swapchain.swapchain];
        let indices = [image as u32];
        let waits = [swapchain.rendered[image]];
        let mut info = vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&swapchains).image_indices(&indices);
        let t_submitted = monotonic_ns();
        let schedule = *presentation.schedule();
        let presented = unsafe { presentation.present(gpu.queue, &mut info) };
        timer.ids[slot] = presentation.id();
        if args.frame_log.is_some() && timeline.len() < timeline.capacity() {
            timeline.push([
                presentation.id(),
                loop_top,
                t_decided,
                t_fence,
                t_acquired,
                cpu_start,
                t_sampled,
                t_tiles,
                t_labels,
                t_recorded,
                t_submitted,
                schedule.start,
                schedule.deadline,
                (was_idle as u64) | (events_at_start - events_before) << 1 | (window.state.pointer_events - events_at_start) << 32,
            ]);
        }
        events_before = window.state.pointer_events;
        loop_top = monotonic_ns();
        match presented {
            vk::Result::SUCCESS => {}
            vk::Result::SUBOPTIMAL_KHR | vk::Result::ERROR_OUT_OF_DATE_KHR => recreate = true,
            vk::Result::ERROR_SURFACE_LOST_KHR => {
                eprintln!("the window's surface was lost");
                break;
            }
            e => panic!("present: {e:?}"),
        }
        frame += 1;
        stats.frames += 1;
        stats.report(&presentation, &store, &window.state);
    }

    if let Some(path) = &args.frame_log {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        writeln!(f, "{FRAME_LOG_COLUMNS}").unwrap();
        for r in &timeline {
            let row: Vec<String> = r.iter().map(|v| v.to_string()).collect();
            writeln!(f, "{}", row.join(",")).unwrap();
        }
    }
    unsafe { d.device_wait_idle().unwrap() };
    drop(store);
    unsafe {
        for &f in &fences {
            d.destroy_fence(f, None);
        }
        for &s in &acquired {
            d.destroy_semaphore(s, None);
        }
        d.destroy_command_pool(pool, None);
        swapchain.destroy_resources(d);
        swapchain.loader.destroy_swapchain(swapchain.swapchain, None);
        surface_fn.destroy_surface(surface, None);
    }
    renderer.destroy(d);
    labels.destroy(d);
    ui_renderer.destroy(d);
    route_line.destroy(d);
}

/// Columns of `--frame-log`: monotonic ns, except `id` and `flags`
/// (bit 0: followed an idle wait; bits 1..32: pointer events up to the frame's
/// start; bits 32..: events while it was built).
const FRAME_LOG_COLUMNS: &str =
    "id,loop_top,decided,fence,acquired,started,sampled,tiles,labels,recorded,submitted,sched_start,deadline,flags";

static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Quit cleanly on SIGINT or SIGTERM, so logs are written and the device is
/// torn down in order.
fn handle_signals() {
    extern "C" fn on_signal(_: libc::c_int) {
        QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
}

#[derive(Default)]
struct Stats {
    since: u64,
    frames: u64,
    misses: u64,
    cpu_ms: Vec<f64>,
    gpu_ms: Vec<f64>,
    tiles: usize,
    draws: u32,
}

impl Stats {
    fn report(&mut self, p: &Presentation, store: &TileStore, ws: &WindowState) {
        let now = monotonic_ns();
        if self.since == 0 {
            self.since = now;
            self.misses = p.pacer().misses();
            return;
        }
        if now - self.since < 2_000_000_000 {
            return;
        }
        let secs = (now - self.since) as f64 * 1e-9;
        let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let pacer = p.pacer();
        eprintln!(
            "{:5.1} fps | ptr {} {} ev | {} {:.2} ms | step {:.2} ms budget {:.2} ms | misses +{} | latency {:.1} ms | cpu {:.2}/{:.2} ms gpu {:.2}/{:.2} ms (avg/max) | {} tiles {} draws | {:.1} MB resident",
            self.frames as f64 / secs,
            if ws.pointer_inside { "in" } else { "out" },
            ws.pointer_events,
            if pacer.is_refresh_variable() { "VRR" } else { "fixed" },
            pacer.refresh_period() as f64 / 1e6,
            pacer.step() as f64 / 1e6,
            pacer.budget() as f64 / 1e6,
            pacer.misses().saturating_sub(self.misses),
            p.last_latency_ms(),
            avg(&self.cpu_ms),
            max(&self.cpu_ms),
            avg(&self.gpu_ms),
            max(&self.gpu_ms),
            self.tiles,
            self.draws,
            store.loaded_bytes as f64 / 1e6,
        );
        self.since = now;
        self.frames = 0;
        self.misses = pacer.misses();
        self.cpu_ms.clear();
        self.gpu_ms.clear();
    }
}

/// Whether a route asked for is to be planned from the vehicle's first fix:
/// following it, from nowhere else.
fn waits_for_fix(args: &Args) -> bool {
    args.follow && args.route_from.is_none() && args.gpsd.is_some()
}

/// Following without a fix: say why.
fn gps_status(gps: Option<&gps::Gps>, labels: &mut LabelRenderer, camera: &Camera) {
    let text = match gps {
        None => "GPS OFF",
        Some(g) if !g.connected() => "NO GPSD",
        Some(_) => "NO GPS FIX",
    };
    let (mut glyphs, mut rects) = (Vec::new(), Vec::new());
    let viewport = [camera.viewport[0] as f32, camera.viewport[1] as f32];
    panel::status(&labels.signs, text, viewport, camera.pixel_ratio as f32, &mut glyphs, &mut rects);
    labels.add_panel(&glyphs, &rects);
}

/// The routing file, with a route planned if one was asked for.
/// How full the car starts, unless said: a battery charged as it's
/// usually kept, a tank most of the way.
const DEFAULT_LEVEL: f64 = 0.8;

fn open_nav(args: &Args, camera: &Camera) -> Option<nav::Nav> {
    let mut n = match &args.routing {
        Some(p) => Some(nav::Nav::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))),
        None => nav::Nav::beside(&args.archive),
    }?;
    n.prefs = annaiki_route::metric::Preferences { powertrain: args.vehicle.powertrain, ..args.prefs };
    n.vehicle = args.vehicle;
    n.outside = args.outside;
    n.level = args.level.unwrap_or(DEFAULT_LEVEL) * args.vehicle.capacity;
    if let Some(to) = args.route_to.as_ref().filter(|_| !waits_for_fix(args)) {
        let from = args.route_from.unwrap_or_else(|| camera.lon_lat());
        if !n.plan_to(from, None, to) {
            eprintln!("no route found");
        }
    }
    Some(n)
}

