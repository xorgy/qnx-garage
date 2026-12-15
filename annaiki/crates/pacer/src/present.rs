//! Vulkan presentation driven by [`FramePacer`], ported from Allegiance's
//! `Native::Presentation` (Linux and macOS paths).
//!
//! Presentation feedback is in the compositor/display clock, calibrated to
//! CLOCK_MONOTONIC. CPU fence completion is never treated as display feedback.
//!
//! # Setup
//! 1. Enable [`instance_extensions`] on the instance (where available).
//! 2. `let support = PresentSupport::query(&instance, physical)`; enable
//!    `support.extension_names()` on the device and chain the features:
//!    `let mut features = support.device_features();`
//!    `device_info.p_next = features.chain(device_info.p_next);`
//!    (keep `features` alive until `vkCreateDevice` returns).
//! 3. Per swapchain: `let surface = support.surface(&entry, &instance, physical,
//!    surface)`; OR `surface.swapchain_create_flags()` into the create info
//!    (FIFO present mode), then `presentation.reset(&instance, &device,
//!    &swapchain_fn, swapchain, &surface, refresh_hz)`. `refresh_hz` may be 0
//!    when unknown (e.g. wl_output's mode refresh / 1000 if you have it).
//!
//! # Per frame
//! 1. Wait for the frame-in-flight fence, then `vkAcquireNextImageKHR`.
//! 2. `presentation.begin()`: reads feedback and sleeps until the frame's
//!    scheduled start. Sample input / animation *after* this returns, at
//!    [`Presentation::frame_timing`] (the predicted display time).
//! 3. Record and `vkQueueSubmit2`.
//! 4. `presentation.present(queue, &mut present_info)`: stamps the present id
//!    and timing request onto `present_info`'s pNext chain and calls
//!    `vkQueuePresentKHR`. Treat SUBOPTIMAL / OUT_OF_DATE as "recreate".
//!
//! `gpu_ready` / `gpu_timing` are optional. With VK_EXT_present_timing, the
//! QUEUE_OPERATIONS_END stage (RADV reports it) already tells the pacer when
//! the GPU finished, so GPU timestamp queries aren't needed; Allegiance only
//! uses them on macOS. Call `gpu_timing(true)` only when feeding calibrated
//! GPU completion times through `gpu_ready`.

#![allow(clippy::field_reassign_with_default)]

use crate::pacer::{FramePacer, RefreshMode, Schedule};
use crate::vk_ext::{self as x, NULL};
use crate::FrameTiming;
use ash::vk;
use std::ffi::{CStr, c_void};
use std::io::Write;

/// Now, in nanoseconds on the clock presentation feedback uses:
/// CLOCK_MONOTONIC on Linux; on macOS the host time Metal stamps drawables
/// with (`mach_absolute_time`, here in nanoseconds).
#[cfg(not(target_os = "macos"))]
pub fn monotonic_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid out pointer; CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

#[cfg(target_os = "macos")]
mod mach {
    unsafe extern "C" {
        pub fn mach_absolute_time() -> u64;
        pub fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
        pub fn mach_wait_until(deadline: u64) -> i32;
    }

    /// Nanoseconds per tick, as numerator and denominator.
    pub fn timebase() -> (u128, u128) {
        static BASE: std::sync::OnceLock<(u128, u128)> = std::sync::OnceLock::new();
        *BASE.get_or_init(|| {
            let mut info = [0u32; 2];
            // SAFETY: valid out pointer to {numer, denom}.
            unsafe { mach_timebase_info(&mut info) };
            (info[0].max(1) as u128, info[1].max(1) as u128)
        })
    }
}

#[cfg(target_os = "macos")]
pub fn monotonic_ns() -> u64 {
    let (numer, denom) = mach::timebase();
    // SAFETY: no arguments.
    (unsafe { mach::mach_absolute_time() } as u128 * numer / denom) as u64
}

/// Sleep until `time` on [`monotonic_ns`]'s clock.
#[cfg(not(target_os = "macos"))]
pub fn sleep_until(time: u64) {
    if time <= monotonic_ns() {
        return;
    }
    let t = libc::timespec {
        tv_sec: (time / 1_000_000_000) as libc::time_t,
        tv_nsec: (time % 1_000_000_000) as libc::c_long,
    };
    // SAFETY: valid timespec; absolute sleep restarts cleanly after EINTR.
    while unsafe {
        // TIMER_ABSTIME is unsigned on QNX.
        libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME as _, &t, std::ptr::null_mut())
    } == libc::EINTR
    {}
}

#[cfg(target_os = "macos")]
mod dispatch {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct Object {
        _private: [u8; 0],
    }

    pub const QOS_CLASS_USER_INTERACTIVE: isize = 0x21;
    pub const TIMER_STRICT: usize = 1;
    pub const TIME_NOW: u64 = 0;
    pub const TIME_FOREVER: u64 = !0;

    unsafe extern "C" {
        pub static _dispatch_source_type_timer: Object;
        pub fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut Object;
        pub fn dispatch_source_create(kind: *const Object, handle: usize, mask: usize, queue: *mut Object) -> *mut Object;
        pub fn dispatch_source_set_event_handler_f(source: *mut Object, handler: extern "C" fn(*mut c_void));
        pub fn dispatch_source_set_timer(source: *mut Object, start: u64, interval: u64, leeway: u64);
        pub fn dispatch_set_context(object: *mut Object, context: *mut c_void);
        pub fn dispatch_activate(object: *mut Object);
        pub fn dispatch_time(when: u64, delta: i64) -> u64;
        pub fn dispatch_semaphore_create(value: isize) -> *mut Object;
        pub fn dispatch_semaphore_wait(semaphore: *mut Object, timeout: u64) -> isize;
        pub fn dispatch_semaphore_signal(semaphore: *mut Object) -> isize;
    }

    extern "C" fn fire(semaphore: *mut c_void) {
        // SAFETY: the context is the timer's semaphore, which is never released.
        unsafe { dispatch_semaphore_signal(semaphore as *mut Object) };
    }

    /// A one-shot strict timer, reused, and the semaphore it signals.
    pub struct Timer {
        source: *mut Object,
        fired: *mut Object,
    }

    impl Timer {
        pub fn new() -> Option<Self> {
            // SAFETY: plain libdispatch object creation; null on failure.
            unsafe {
                let fired = dispatch_semaphore_create(0);
                if fired.is_null() {
                    return None;
                }
                let queue = dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0);
                let source = dispatch_source_create(&_dispatch_source_type_timer, 0, TIMER_STRICT, queue);
                if source.is_null() {
                    return None;
                }
                dispatch_set_context(source, fired as *mut c_void);
                dispatch_source_set_event_handler_f(source, fire);
                dispatch_activate(source);
                Some(Timer { source, fired })
            }
        }

        pub fn wait(&self, ns: u64) {
            // SAFETY: both objects live as long as the timer.
            unsafe {
                dispatch_source_set_timer(self.source, dispatch_time(TIME_NOW, ns as i64), TIME_FOREVER, 0);
                dispatch_semaphore_wait(self.fired, TIME_FOREVER);
            }
        }
    }
}

/// `mach_wait_until` is coalesced with other timers, waking about 2 ms late
/// even at interactive QoS; a strict dispatch timer isn't.
#[cfg(target_os = "macos")]
pub fn sleep_until(time: u64) {
    thread_local! {
        static TIMER: Option<dispatch::Timer> = dispatch::Timer::new();
    }
    let now = monotonic_ns();
    if time <= now {
        return;
    }
    if TIMER.with(|t| t.as_ref().map(|t| t.wait(time - now))).is_some() {
        return;
    }
    // The deadline in ticks: the same clock, in its own units.
    let (numer, denom) = mach::timebase();
    // SAFETY: plain absolute wait; returns early only when interrupted.
    unsafe { mach::mach_wait_until((time as u128 * denom / numer) as u64) };
}

/// Instance extensions needed to query present timing surface capabilities.
pub fn instance_extensions() -> &'static [&'static CStr] {
    &[ash::khr::get_surface_capabilities2::NAME]
}

/// Every optional device extension this module can use.
pub fn device_extensions() -> &'static [&'static CStr] {
    &[
        x::KHR_PRESENT_ID_2_NAME,
        x::KHR_PRESENT_WAIT_2_NAME,
        x::EXT_PRESENT_TIMING_NAME,
        ash::khr::calibrated_timestamps::NAME,
        ash::google::display_timing::NAME,
    ]
}

/// What the physical device supports, as Allegiance requires it: wait2 needs
/// present_id2 and present_wait2; timing additionally needs present_timing with
/// absolute times and calibrated timestamps.
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentSupport {
    pub present_wait2: bool,
    pub present_timing: bool,
    pub google_display_timing: bool,
}

/// Feature structs to chain into `VkDeviceCreateInfo`. Boxed so the pointers
/// in the chain stay put.
#[derive(Default)]
pub struct DeviceFeatures {
    id2: x::PhysicalDevicePresentId2FeaturesKHR,
    wait2: x::PhysicalDevicePresentWait2FeaturesKHR,
    timing: x::PhysicalDevicePresentTimingFeaturesEXT,
    support: PresentSupport,
}

impl DeviceFeatures {
    /// Link the enabled feature structs in front of `next` and return the new
    /// head of the chain.
    pub fn chain(&mut self, next: *const c_void) -> *const c_void {
        let mut head = next as *mut c_void;
        if self.support.present_timing {
            self.timing.p_next = head;
            head = &mut self.timing as *mut _ as *mut c_void;
        }
        if self.support.present_wait2 {
            self.wait2.p_next = head;
            head = &mut self.wait2 as *mut _ as *mut c_void;
            self.id2.p_next = head;
            head = &mut self.id2 as *mut _ as *mut c_void;
        }
        head
    }
}

impl PresentSupport {
    /// # Safety
    /// `physical` must belong to `instance`.
    pub unsafe fn query(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Self {
        let available = unsafe { instance.enumerate_device_extension_properties(physical) }
            .unwrap_or_default();
        let has = |name: &CStr| available.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        let mut support = PresentSupport {
            present_wait2: has(x::KHR_PRESENT_ID_2_NAME) && has(x::KHR_PRESENT_WAIT_2_NAME),
            present_timing: false,
            google_display_timing: has(ash::google::display_timing::NAME),
        };
        support.present_timing = support.present_wait2
            && has(x::EXT_PRESENT_TIMING_NAME)
            && has(ash::khr::calibrated_timestamps::NAME);
        if support.present_wait2 {
            let mut id2 = x::PhysicalDevicePresentId2FeaturesKHR::default();
            let mut wait2 = x::PhysicalDevicePresentWait2FeaturesKHR::default();
            let mut timing = x::PhysicalDevicePresentTimingFeaturesEXT::default();
            id2.p_next = &mut wait2 as *mut _ as *mut c_void;
            if support.present_timing {
                wait2.p_next = &mut timing as *mut _ as *mut c_void;
            }
            let mut features = vk::PhysicalDeviceFeatures2::default();
            features.p_next = &mut id2 as *mut _ as *mut c_void;
            unsafe { instance.get_physical_device_features2(physical, &mut features) };
            support.present_wait2 = id2.present_id2 != 0 && wait2.present_wait2 != 0;
            support.present_timing = support.present_wait2
                && support.present_timing
                && timing.present_timing != 0
                && timing.present_at_absolute_time != 0;
        }
        support
    }

    pub fn extension_names(&self) -> Vec<&'static CStr> {
        let mut names = Vec::new();
        if self.present_wait2 {
            names.extend([x::KHR_PRESENT_ID_2_NAME, x::KHR_PRESENT_WAIT_2_NAME]);
        }
        if self.present_timing {
            names.extend([x::EXT_PRESENT_TIMING_NAME, ash::khr::calibrated_timestamps::NAME]);
        }
        if self.google_display_timing {
            names.push(ash::google::display_timing::NAME);
        }
        names
    }

    pub fn device_features(&self) -> Box<DeviceFeatures> {
        let mut features = Box::<DeviceFeatures>::default();
        features.support = *self;
        features.id2.present_id2 = vk::TRUE;
        features.wait2.present_wait2 = vk::TRUE;
        features.timing.present_timing = vk::TRUE;
        features.timing.present_at_absolute_time = vk::TRUE;
        features.timing.present_at_relative_time = vk::FALSE;
        features
    }

    /// Query what `surface` supports. The instance must have
    /// VK_KHR_get_surface_capabilities2 enabled for wait2 or timing.
    ///
    /// # Safety
    /// Handles must be valid and related.
    pub unsafe fn surface(
        &self,
        entry: &ash::Entry,
        instance: &ash::Instance,
        physical: vk::PhysicalDevice,
        surface: vk::SurfaceKHR,
    ) -> SurfaceSupport {
        let mut out = SurfaceSupport { google_display_timing: self.google_display_timing, ..Default::default() };
        if !self.present_wait2 {
            return out;
        }
        let caps2 = ash::khr::get_surface_capabilities2::Instance::new(entry, instance);
        let mut id2 = x::SurfaceCapabilitiesPresentId2KHR::default();
        let mut wait2 = x::SurfaceCapabilitiesPresentWait2KHR::default();
        id2.p_next = &mut wait2 as *mut _ as *mut c_void;
        if self.present_timing {
            wait2.p_next = &mut out.caps as *mut _ as *mut c_void;
        }
        let info = vk::PhysicalDeviceSurfaceInfo2KHR::default().surface(surface);
        let mut caps = vk::SurfaceCapabilities2KHR::default();
        caps.p_next = &mut id2 as *mut _ as *mut c_void;
        if unsafe { caps2.get_physical_device_surface_capabilities2(physical, &info, &mut caps) }.is_err() {
            return out;
        }
        out.caps.p_next = NULL;
        out.present_wait2 = id2.present_id2_supported != 0 && wait2.present_wait2_supported != 0;
        let c = &out.caps;
        out.present_timing = out.present_wait2
            && c.present_timing_supported != 0
            && c.present_at_absolute_time_supported != 0
            && c.present_stage_queries
                & (x::PRESENT_STAGE_IMAGE_FIRST_PIXEL_OUT_BIT_EXT
                    | x::PRESENT_STAGE_IMAGE_FIRST_PIXEL_VISIBLE_BIT_EXT)
                != 0;
        out
    }
}

/// What a swapchain on a given surface can use.
#[derive(Clone, Copy, Debug, Default)]
pub struct SurfaceSupport {
    pub present_wait2: bool,
    pub present_timing: bool,
    pub google_display_timing: bool,
    pub caps: x::PresentTimingSurfaceCapabilitiesEXT,
}

impl SurfaceSupport {
    pub fn swapchain_create_flags(&self) -> vk::SwapchainCreateFlagsKHR {
        let mut flags = vk::SwapchainCreateFlagsKHR::empty();
        if self.present_wait2 {
            flags |= x::SWAPCHAIN_CREATE_PRESENT_ID_2_BIT_KHR | x::SWAPCHAIN_CREATE_PRESENT_WAIT_2_BIT_KHR;
        }
        if self.present_timing {
            flags |= x::SWAPCHAIN_CREATE_PRESENT_TIMING_BIT_EXT;
        }
        flags
    }
}

const HISTORY: usize = 64;
const TIMINGS: usize = 32;
/// Frames in a row reported ready after they were shown before the driver's
/// queue completion times are given up on.
const WRONG_READIES: u32 = 8;

#[derive(Default)]
struct Fns {
    wait_for_present: Option<x::PFN_vkWaitForPresent2KHR>,
    past: Option<x::PFN_vkGetPastPresentationTimingEXT>,
    domains: Option<x::PFN_vkGetSwapchainTimeDomainPropertiesEXT>,
    properties: Option<x::PFN_vkGetSwapchainTimingPropertiesEXT>,
    queue_size: Option<x::PFN_vkSetSwapchainPresentTimingQueueSizeEXT>,
    timestamps: Option<vk::PFN_vkGetCalibratedTimestampsKHR>,
    google_past: Option<vk::PFN_vkGetPastPresentationTimingGOOGLE>,
    google_refresh: Option<vk::PFN_vkGetRefreshCycleDurationGOOGLE>,
    queue_present: Option<vk::PFN_vkQueuePresentKHR>,
}

pub struct Presentation {
    device: vk::Device,
    swapchain: vk::SwapchainKHR,
    fns: Fns,
    pacer: FramePacer,
    schedule: Schedule,
    id: u64,
    shown: u64,
    waited: u64,
    domain_id: u64,
    domains_counter: u64,
    properties_counter: u64,
    domain: vk::TimeDomainKHR,
    ready_stage: x::PresentStageFlagsEXT,
    shown_stage: x::PresentStageFlagsEXT,
    /// Reports in a row whose queue completion came after the frame was
    /// shown, and whether that stage is given up on for good.
    wrong_readies: u32,
    ready_wrong: bool,
    ready_offset: i64,
    shown_offset: i64,
    pending: u32,
    since_calibration: u32,
    wait2: bool,
    timing: bool,
    google: bool,
    gpu_timing: bool,
    latency_ms: f64,
    starts: [u64; HISTORY],
    submitted: [u64; HISTORY],
    deadlines: [u64; HISTORY],
    scheduled: [u64; HISTORY],
    ready: [u64; HISTORY],
    trace: Option<Box<dyn Write + Send>>,
    segment: u64,
    timings: Box<[x::PastPresentationTimingEXT; TIMINGS]>,
    stages: Box<[x::PresentStageTimeEXT; TIMINGS * 2]>,
    google_timings: Box<[vk::PastPresentationTimingGOOGLE; TIMINGS]>,
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            device: vk::Device::null(),
            swapchain: vk::SwapchainKHR::null(),
            fns: Fns::default(),
            pacer: FramePacer::new(),
            schedule: Schedule::default(),
            id: 0,
            shown: 0,
            waited: 0,
            domain_id: 0,
            domains_counter: 0,
            properties_counter: 0,
            domain: vk::TimeDomainKHR::CLOCK_MONOTONIC,
            ready_stage: 0,
            shown_stage: 0,
            wrong_readies: 0,
            ready_wrong: false,
            ready_offset: 0,
            shown_offset: 0,
            pending: 0,
            since_calibration: 0,
            wait2: false,
            timing: false,
            google: false,
            gpu_timing: false,
            latency_ms: 0.0,
            starts: [0; HISTORY],
            submitted: [0; HISTORY],
            deadlines: [0; HISTORY],
            scheduled: [0; HISTORY],
            ready: [0; HISTORY],
            trace: None,
            segment: 0,
            timings: Box::new([x::PastPresentationTimingEXT::default(); TIMINGS]),
            stages: Box::new([x::PresentStageTimeEXT::default(); TIMINGS * 2]),
            google_timings: Box::new([vk::PastPresentationTimingGOOGLE::default(); TIMINGS]),
        }
    }
}

impl Presentation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start presenting to a new swapchain. Pacing restarts from scratch.
    ///
    /// # Safety
    /// Handles must be valid; the swapchain must have been created with
    /// `surface.swapchain_create_flags()` on a device with the extensions and
    /// features from [`PresentSupport`] enabled.
    pub unsafe fn reset(
        &mut self,
        instance: &ash::Instance,
        device: &ash::Device,
        swapchain: vk::SwapchainKHR,
        surface: &SurfaceSupport,
        refresh_hz: f64,
    ) {
        let trace = self.trace.take();
        let segment = self.segment + 1;
        *self = Self::default();
        self.trace = trace;
        self.segment = segment;
        self.device = device.handle();
        self.swapchain = swapchain;
        self.wait2 = surface.present_wait2;
        let d = device.handle();
        unsafe {
            self.fns = Fns {
                wait_for_present: x::load(instance, d, c"vkWaitForPresent2KHR"),
                past: x::load(instance, d, c"vkGetPastPresentationTimingEXT"),
                domains: x::load(instance, d, c"vkGetSwapchainTimeDomainPropertiesEXT"),
                properties: x::load(instance, d, c"vkGetSwapchainTimingPropertiesEXT"),
                queue_size: x::load(instance, d, c"vkSetSwapchainPresentTimingQueueSizeEXT"),
                timestamps: x::load(instance, d, c"vkGetCalibratedTimestampsKHR"),
                google_past: x::load(instance, d, c"vkGetPastPresentationTimingGOOGLE"),
                google_refresh: x::load(instance, d, c"vkGetRefreshCycleDurationGOOGLE"),
                queue_present: x::load(instance, d, c"vkQueuePresentKHR"),
            };
        }
        let caps = &surface.caps;
        self.ready_stage =
            if self.ready_wrong { 0 } else { caps.present_stage_queries & x::PRESENT_STAGE_QUEUE_OPERATIONS_END_BIT_EXT };
        self.shown_stage = if caps.present_stage_queries & x::PRESENT_STAGE_IMAGE_FIRST_PIXEL_OUT_BIT_EXT != 0 {
            x::PRESENT_STAGE_IMAGE_FIRST_PIXEL_OUT_BIT_EXT
        } else {
            x::PRESENT_STAGE_IMAGE_FIRST_PIXEL_VISIBLE_BIT_EXT
        };
        self.timing = surface.present_timing
            && self.fns.past.is_some()
            && self.fns.domains.is_some()
            && self.fns.properties.is_some()
            && self
                .fns
                .queue_size
                .is_some_and(|f| unsafe { f(d, swapchain, TIMINGS as u32) } == vk::Result::SUCCESS)
            && self.choose_domain();
        self.google = !self.timing
            && surface.google_display_timing
            && self.fns.google_past.is_some()
            && self.fns.google_refresh.is_some();
        self.pacer.set_every_presentation_reported(self.timed());
        if refresh_hz > 0.0 {
            let mode = if self.google { RefreshMode::Fixed } else { RefreshMode::Unknown };
            self.pacer.set_refresh_period((1e9 / refresh_hz) as u64, mode);
        }
        self.compositor_lead();
        eprintln!(
            "Presentation: {}; initial refresh {:.3} Hz",
            if self.timing {
                "EXT present timing"
            } else if self.google {
                "GOOGLE display timing"
            } else if self.wait2 {
                "present wait2"
            } else {
                "FIFO acquire"
            },
            refresh_hz
        );
    }

    /// Write a CSV line per displayed frame: segment, id, start, submitted,
    /// ready, shown, deadline, misses, scheduled start.
    pub fn set_trace(&mut self, trace: Option<Box<dyn Write + Send>>) {
        self.trace = trace;
    }

    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn pacer(&self) -> &FramePacer {
        &self.pacer
    }
    pub fn timed(&self) -> bool {
        self.timing || self.google
    }
    /// Whether GPU completion times should be fed through [`Self::gpu_ready`]:
    /// the display reports when frames were shown but not when they were
    /// ready (or not truly). Feed each as soon as it's known, before the
    /// report of the frame's display is read.
    pub fn wants_gpu_ready(&self) -> bool {
        (self.google && !self.timing) || (self.timing && self.ready_stage == 0)
    }
    pub fn last_latency_ms(&self) -> f64 {
        self.latency_ms
    }
    /// Expected display time, not the earlier compositor request time.
    pub fn target_present_time(&self) -> u64 {
        if self.schedule.deadline == 0 { 0 } else { self.schedule.deadline + self.pacer.display_delay() }
    }
    /// The current frame's schedule, valid after `begin`.
    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }
    /// When to sample the frame's state: now, projected to its display time.
    pub fn frame_timing(&self) -> FrameTiming {
        FrameTiming { sampled_ns: monotonic_ns(), target_present_ns: self.target_present_time() }
    }

    fn choose_domain(&mut self) -> bool {
        let Some(domains) = self.fns.domains else { return false };
        let mut p = x::SwapchainTimeDomainPropertiesEXT::default();
        if unsafe { domains(self.device, self.swapchain, &mut p, std::ptr::null_mut()) } != vk::Result::SUCCESS {
            return false;
        }
        let count = p.time_domain_count as usize;
        let mut kinds = vec![vk::TimeDomainKHR::default(); count];
        let mut ids = vec![0u64; count];
        p.p_time_domains = kinds.as_mut_ptr();
        p.p_time_domain_ids = ids.as_mut_ptr();
        if unsafe { domains(self.device, self.swapchain, &mut p, &mut self.domains_counter) }
            != vk::Result::SUCCESS
        {
            return false;
        }
        let count = (p.time_domain_count as usize).min(count);
        for preferred in [
            vk::TimeDomainKHR::CLOCK_MONOTONIC,
            x::TIME_DOMAIN_SWAPCHAIN_LOCAL_EXT,
            x::TIME_DOMAIN_PRESENT_STAGE_LOCAL_EXT,
        ] {
            if let Some(i) = kinds[..count].iter().position(|&k| k == preferred) {
                self.domain = preferred;
                self.domain_id = ids[i];
                return self.calibrate();
            }
        }
        false
    }

    pub fn gpu_timing(&mut self, reliable: bool) {
        if self.gpu_timing == reliable {
            return;
        }
        self.gpu_timing = reliable;
        eprintln!(
            "GPU completion feedback: {}",
            if reliable { "calibrated counters" } else { "conservative fallback" }
        );
        // Real rendering-completion measurements cover GPU cost. Without
        // reliable counters retain the safe estimate.
        self.pacer.set_gpu_completion_measured(reliable);
    }

    pub fn gpu_ready(&mut self, id: u64, time: u64) {
        if time == 0 || id > self.id || self.id - id >= HISTORY as u64 {
            return;
        }
        // The GPU can finish while vkQueuePresent is still being encoded on
        // the CPU. That overlap has no additional GPU tail after submission.
        let slot = id as usize % HISTORY;
        self.ready[slot] = time.max(self.submitted[slot]);
        self.pacer.on_frame_ready(id, self.ready[slot]);
    }

    /// Whether GPU timestamps can be put on the host's clock: not where the
    /// driver's own were found skewed from it. Feed [`Self::gpu_took`] then.
    pub fn trusts_gpu_clock(&self) -> bool {
        !self.ready_wrong
    }

    /// [`Self::gpu_ready`] from how long the GPU took over the frame: it
    /// started once the frame was submitted and the one before was done.
    pub fn gpu_took(&mut self, id: u64, duration: u64) {
        if id == 0 || id > self.id || self.id - id >= HISTORY as u64 {
            return;
        }
        let slot = id as usize % HISTORY;
        let before = self.ready[(id - 1) as usize % HISTORY];
        self.ready[slot] = self.submitted[slot].max(before) + duration;
        self.pacer.on_frame_ready(id, self.ready[slot]);
    }

    /// With GOOGLE timing (MoltenVK on macOS, Android) a frame isn't shown
    /// at the first refresh after it's ready: the compositor takes it for the
    /// next refresh's composition and shows it the one after. That refresh
    /// is display pipeline lead, as [`FramePacer::set_presentation_lead`]
    /// keeps it; the latch learns the fraction more the compositor needs. A
    /// lead learned from the frames themselves would see frames held for
    /// their present time as the compositor's delay, and chase it.
    fn compositor_lead(&mut self) {
        if self.google && self.pacer.refresh_period() != 0 {
            self.pacer.set_presentation_lead(self.pacer.refresh_period());
        }
    }

    fn calibrate(&mut self) -> bool {
        self.since_calibration = 0;
        if self.domain == vk::TimeDomainKHR::CLOCK_MONOTONIC {
            self.ready_offset = 0;
            self.shown_offset = 0;
            return true;
        }
        let Some(timestamps) = self.fns.timestamps else { return false };
        let offset = |stage: x::PresentStageFlagsEXT| -> Option<i64> {
            let mut swap = x::SwapchainCalibratedTimestampInfoEXT::default();
            swap.swapchain = self.swapchain;
            swap.time_domain_id = self.domain_id;
            swap.present_stage = if self.domain == x::TIME_DOMAIN_PRESENT_STAGE_LOCAL_EXT { stage } else { 0 };
            let mut infos = [vk::CalibratedTimestampInfoKHR::default(); 2];
            infos[0].p_next = &swap as *const _ as *const c_void;
            infos[0].time_domain = self.domain;
            infos[1].time_domain = vk::TimeDomainKHR::CLOCK_MONOTONIC;
            let mut times = [0u64; 2];
            let mut deviation = 0u64;
            let result =
                unsafe { timestamps(self.device, 2, infos.as_ptr(), times.as_mut_ptr(), &mut deviation) };
            (result == vk::Result::SUCCESS).then(|| times[0] as i64 - times[1] as i64)
        };
        let Some(shown) = offset(self.shown_stage) else { return false };
        self.shown_offset = shown;
        if self.ready_stage != 0 {
            let Some(ready) = offset(self.ready_stage) else { return false };
            self.ready_offset = ready;
        }
        true
    }

    fn feedback(&mut self) {
        let (Some(past), Some(properties)) = (self.fns.past, self.fns.properties) else { return };
        let stages = self.stages.as_mut_ptr();
        for (i, t) in self.timings.iter_mut().enumerate() {
            *t = x::PastPresentationTimingEXT::default();
            t.present_stage_count = 2;
            // SAFETY: two stage slots per timing, inside the boxed array.
            t.p_present_stages = unsafe { stages.add(i * 2) };
        }
        let mut info = x::PastPresentationTimingInfoEXT::default();
        info.swapchain = self.swapchain;
        let mut props = x::PastPresentationTimingPropertiesEXT::default();
        props.presentation_timing_count = TIMINGS as u32;
        props.p_presentation_timings = self.timings.as_mut_ptr();
        let result = unsafe { past(self.device, &info, &mut props) };
        if result != vk::Result::SUCCESS && result != vk::Result::INCOMPLETE {
            return;
        }
        if props.time_domains_counter != self.domains_counter {
            self.timing = self.choose_domain();
        } else if self.since_calibration >= 256 {
            self.timing = self.calibrate();
        }
        self.pacer.set_every_presentation_reported(self.timing);
        for i in 0..(props.presentation_timing_count as usize).min(TIMINGS) {
            let t = self.timings[i];
            if t.report_complete == 0 {
                continue;
            }
            self.pending -= self.pending.min(1);
            self.since_calibration += 1;
            let (mut ready, mut shown) = (0u64, 0u64);
            if t.time_domain_id == self.domain_id {
                for s in 0..(t.present_stage_count as usize).min(2) {
                    let time = self.stages[i * 2 + s];
                    if time.time == 0 {
                        continue;
                    }
                    if time.stage == self.ready_stage {
                        ready = (time.time as i64 - self.ready_offset) as u64;
                    } else if time.stage == self.shown_stage {
                        shown = (time.time as i64 - self.shown_offset) as u64;
                    }
                }
            }
            // Some drivers put GPU time on the host's clock skewed (RADV on
            // an APU, by a constant quarter second), so the queue finishes
            // after the frame was shown: the app's GPU durations say when
            // frames are ready instead.
            if ready != 0 && shown != 0 && !self.ready_wrong {
                self.wrong_readies = if ready > shown { self.wrong_readies + 1 } else { 0 };
                if self.wrong_readies >= WRONG_READIES {
                    self.ready_wrong = true;
                    self.ready_stage = 0;
                    eprintln!("present timing: queue completion reported after display; timing frames by their GPU durations");
                }
            }
            if self.ready_wrong {
                ready = self.ready[t.present_id as usize % HISTORY];
            }
            self.displayed(t.present_id, ready, shown);
        }
        if props.timing_properties_counter == self.properties_counter && self.pacer.refresh_period() != 0 {
            return;
        }
        let mut timing = x::SwapchainTimingPropertiesEXT::default();
        let mut counter = 0u64;
        if unsafe { properties(self.device, self.swapchain, &mut timing, &mut counter) } != vk::Result::SUCCESS
            || timing.refresh_duration == 0
        {
            return;
        }
        self.properties_counter = counter;
        let mode = match timing.refresh_interval {
            u64::MAX => RefreshMode::Variable,
            0 => RefreshMode::Unknown,
            _ => RefreshMode::Fixed,
        };
        self.pacer.set_refresh_period(timing.refresh_duration, mode);
    }

    fn displayed(&mut self, id: u64, ready: u64, shown: u64) {
        if ready != 0 {
            self.pacer.on_frame_ready(id, ready);
        }
        self.pacer.on_frame_displayed(id, shown);
        self.shown = self.shown.max(id);
        let slot = id as usize % HISTORY;
        if shown != 0 && id <= self.id && self.id - id < HISTORY as u64 && shown >= self.starts[slot] {
            self.latency_ms = (shown - self.starts[slot]) as f64 / 1e6;
            if let Some(trace) = &mut self.trace {
                let _ = writeln!(
                    trace,
                    "{},{},{},{},{},{},{},{},{}",
                    self.segment,
                    id,
                    self.starts[slot],
                    self.submitted[slot],
                    ready,
                    shown,
                    self.deadlines[slot],
                    self.pacer.misses(),
                    self.scheduled[slot]
                );
            }
        }
    }

    fn google_feedback(&mut self) {
        let (Some(past), Some(refresh)) = (self.fns.google_past, self.fns.google_refresh) else { return };
        let mut count = TIMINGS as u32;
        let result = unsafe { past(self.device, self.swapchain, &mut count, self.google_timings.as_mut_ptr()) };
        if result == vk::Result::SUCCESS || result == vk::Result::INCOMPLETE {
            for i in 0..(count as usize).min(TIMINGS) {
                let t = self.google_timings[i];
                // GOOGLE IDs are 32-bit. Resolve them against the bounded
                // recent-frame history rather than truncating the pacer's
                // 64-bit identity after wrap.
                let age = (self.id as u32).wrapping_sub(t.present_id) as u64;
                if age >= HISTORY as u64 || age > self.id || t.actual_present_time == 0 {
                    continue;
                }
                let id = self.id - age;
                // earliestPresentTime and presentMargin are estimates, not
                // GPU-ready times. Only the actual time feeds pacing.
                self.displayed(id, self.ready[id as usize % HISTORY], t.actual_present_time);
            }
        }
        if self.id & 63 == 0 {
            let mut duration = vk::RefreshCycleDurationGOOGLE::default();
            if unsafe { refresh(self.device, self.swapchain, &mut duration) } == vk::Result::SUCCESS
                && duration.refresh_duration != 0
            {
                self.pacer.set_refresh_period(duration.refresh_duration, RefreshMode::Fixed);
                self.compositor_lead();
            }
        }
    }

    fn wait_one(&self, id: u64, timeout: u64) -> vk::Result {
        let Some(wait) = self.fns.wait_for_present else { return vk::Result::ERROR_EXTENSION_NOT_PRESENT };
        let mut info = x::PresentWait2InfoKHR::default();
        info.present_id = id;
        info.timeout = timeout;
        unsafe { wait(self.device, self.swapchain, &info) }
    }

    fn check_late(&mut self) -> bool {
        if !self.wait2 {
            return false;
        }
        let now = monotonic_ns();
        while self.shown < self.id {
            let next = self.shown + 1;
            let overdue = self.pacer.overdue_time(next);
            if overdue == 0 || now <= overdue {
                return false;
            }
            let result = self.wait_one(next, 0);
            if result == vk::Result::TIMEOUT {
                self.pacer.on_frame_not_shown_by(next, now);
                return true;
            }
            if result != vk::Result::SUCCESS && result != vk::Result::SUBOPTIMAL_KHR {
                return false;
            }
            self.shown = next;
            self.waited = self.waited.max(next);
        }
        false
    }

    /// Wait for presents up to `id` (0: all) to be shown, until `until`.
    fn wait(&mut self, id: u64, until: u64) {
        while self.waited < self.id && (id == 0 || self.waited < id) {
            let next = self.waited + 1;
            let mut shown = 0;
            let mut result = self.wait_one(next, 0);
            if result == vk::Result::TIMEOUT {
                let now = monotonic_ns();
                if now >= until {
                    return;
                }
                result = self.wait_one(next, until - now);
                shown = monotonic_ns();
                if result == vk::Result::TIMEOUT && !self.google {
                    self.pacer.on_frame_not_shown_by(next, shown);
                }
            }
            if result != vk::Result::SUCCESS && result != vk::Result::SUBOPTIMAL_KHR {
                return;
            }
            self.waited = next;
            if !self.timed() {
                self.shown = next;
                self.pacer.on_frame_displayed(next, shown);
            }
        }
    }

    /// Read feedback and sleep until the next frame should start. Call after
    /// acquiring the swapchain image and before sampling input.
    pub fn begin(&mut self) {
        self.begin_after(0);
    }

    fn schedule_for(&mut self, available: u64) -> Schedule {
        let now = monotonic_ns();
        let mut schedule =
            if available != 0 { self.pacer.schedule_on_demand(now, available) } else { self.pacer.schedule(now) };
        // On macOS the drawable was acquired before this, so a start already
        // past was spent waiting for it, not on the frame.
        if cfg!(target_os = "macos") && schedule.deadline != 0 {
            schedule.start = schedule.start.max(now);
        }
        schedule
    }

    /// [`Self::begin`] for a frame there was nothing to draw for before
    /// `available` (when an app drawing on demand found input, say). Waiting
    /// for something to draw isn't charged to the frame's cost.
    pub fn begin_after(&mut self, available: u64) {
        if self.timing {
            self.feedback();
            self.check_late();
        } else if self.wait2 {
            self.wait(0, 0);
        }
        if self.google {
            self.google_feedback();
        }
        self.schedule = self.schedule_for(available);
        if self.schedule.deadline != 0 {
            if !self.timed() && self.wait2 {
                self.wait(0, self.schedule.start);
            }
            let mut last = 0;
            while self.timing && self.shown < self.id {
                let overdue = self.pacer.overdue_time(self.shown + 1);
                if overdue == 0 || overdue == last || overdue >= self.schedule.start {
                    break;
                }
                sleep_until(overdue + 1);
                last = overdue;
                if self.check_late() {
                    self.schedule = self.schedule_for(available);
                }
            }
            sleep_until(self.schedule.start);
        } else if self.wait2 && self.id >= 2 {
            self.wait(self.id - 1, monotonic_ns() + 100_000_000);
        }
        let now = monotonic_ns();
        let slot = (self.id + 1) as usize % HISTORY;
        self.starts[slot] = now;
        self.deadlines[slot] = self.schedule.deadline;
        self.scheduled[slot] = self.schedule.start;
        self.ready[slot] = 0;
        let schedule = self.schedule;
        self.pacer.on_frame_started_after(self.id + 1, now, &schedule, available);
    }

    /// Present with this frame's id and timing request chained onto `info`,
    /// which is restored before returning.
    ///
    /// # Safety
    /// `info` must be a valid present info for this presentation's swapchain
    /// (and only it), on `queue`.
    pub unsafe fn present(&mut self, queue: vk::Queue, info: &mut vk::PresentInfoKHR) -> vk::Result {
        self.id += 1;
        let original_next = info.p_next;
        let ids = [self.id];
        let mut id2 = x::PresentId2KHR::default();
        id2.swapchain_count = 1;
        id2.p_present_ids = ids.as_ptr();
        let mut timing = x::PresentTimingInfoEXT::default();
        let mut timings = x::PresentTimingsInfoEXT::default();
        let mut google_time = vk::PresentTimeGOOGLE { present_id: self.id as u32, desired_present_time: 0 };
        let mut google_times = vk::PresentTimesInfoGOOGLE::default();
        if self.wait2 {
            id2.p_next = info.p_next;
            info.p_next = &id2 as *const _ as *const c_void;
        }
        if self.timing {
            timing.time_domain_id = self.domain_id;
            if self.schedule.deadline != 0 {
                timing.target_time = (self.schedule.target as i64 + self.shown_offset) as u64;
                if self.schedule.nearest_refresh {
                    timing.flags = x::PRESENT_TIMING_INFO_PRESENT_AT_NEAREST_REFRESH_CYCLE_BIT_EXT;
                }
                if self.domain == x::TIME_DOMAIN_PRESENT_STAGE_LOCAL_EXT {
                    timing.target_time_domain_present_stage = self.shown_stage;
                }
            }
            if (self.pending as usize) < TIMINGS {
                timing.present_stage_queries = self.ready_stage | self.shown_stage;
                self.pending += 1;
            }
            timings.swapchain_count = 1;
            timings.p_timing_infos = &timing;
            timings.p_next = info.p_next;
            info.p_next = &timings as *const _ as *const c_void;
        }
        if self.google {
            // On macOS presentAtTime holds the drawable until the time asked
            // and the compositor shows it a refresh after that, so a ready
            // frame isn't held back there.
            if self.schedule.deadline != 0 && !cfg!(target_os = "macos") {
                // GOOGLE is a strict "no sooner than" request, unlike EXT's
                // nearest-refresh flag. Leave a quarter-refresh window before
                // the predicted vblank so phase error cannot add a refresh.
                google_time.desired_present_time =
                    self.schedule.deadline - self.pacer.refresh_period() / 4;
            }
            google_times.swapchain_count = 1;
            google_times.p_times = &google_time;
            google_times.p_next = info.p_next;
            info.p_next = &google_times as *const _ as *const c_void;
        }
        let mut now = monotonic_ns();
        let result = match self.fns.queue_present {
            Some(present) => unsafe { present(queue, info) },
            None => vk::Result::ERROR_INITIALIZATION_FAILED,
        };
        // MoltenVK encodes the drawable's present in the call: CPU work.
        if cfg!(target_os = "macos") {
            now = monotonic_ns();
        }
        self.submitted[self.id as usize % HISTORY] = now;
        self.pacer.on_frame_presented(self.id, now);
        info.p_next = original_next;
        result
    }
}
