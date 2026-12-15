//! Bindings ash 0.38 (Vulkan 1.3.281) lacks: VK_EXT_present_timing,
//! VK_KHR_present_id2 and VK_KHR_present_wait2. Values and layouts are copied
//! from vulkan_core.h (1.4.357).
#![allow(non_camel_case_types, clippy::upper_case_acronyms)]

use ash::vk;
use std::ffi::{CStr, c_void};
use std::ptr;

pub const EXT_PRESENT_TIMING_NAME: &CStr = c"VK_EXT_present_timing";
pub const KHR_PRESENT_ID_2_NAME: &CStr = c"VK_KHR_present_id2";
pub const KHR_PRESENT_WAIT_2_NAME: &CStr = c"VK_KHR_present_wait2";

const fn st(raw: i32) -> vk::StructureType {
    vk::StructureType::from_raw(raw)
}

pub const ST_PHYSICAL_DEVICE_PRESENT_TIMING_FEATURES_EXT: vk::StructureType = st(1000208000);
pub const ST_SWAPCHAIN_TIMING_PROPERTIES_EXT: vk::StructureType = st(1000208001);
pub const ST_SWAPCHAIN_TIME_DOMAIN_PROPERTIES_EXT: vk::StructureType = st(1000208002);
pub const ST_PRESENT_TIMINGS_INFO_EXT: vk::StructureType = st(1000208003);
pub const ST_PRESENT_TIMING_INFO_EXT: vk::StructureType = st(1000208004);
pub const ST_PAST_PRESENTATION_TIMING_INFO_EXT: vk::StructureType = st(1000208005);
pub const ST_PAST_PRESENTATION_TIMING_PROPERTIES_EXT: vk::StructureType = st(1000208006);
pub const ST_PAST_PRESENTATION_TIMING_EXT: vk::StructureType = st(1000208007);
pub const ST_PRESENT_TIMING_SURFACE_CAPABILITIES_EXT: vk::StructureType = st(1000208008);
pub const ST_SWAPCHAIN_CALIBRATED_TIMESTAMP_INFO_EXT: vk::StructureType = st(1000208009);
pub const ST_SURFACE_CAPABILITIES_PRESENT_ID_2_KHR: vk::StructureType = st(1000479000);
pub const ST_PRESENT_ID_2_KHR: vk::StructureType = st(1000479001);
pub const ST_PHYSICAL_DEVICE_PRESENT_ID_2_FEATURES_KHR: vk::StructureType = st(1000479002);
pub const ST_SURFACE_CAPABILITIES_PRESENT_WAIT_2_KHR: vk::StructureType = st(1000480000);
pub const ST_PHYSICAL_DEVICE_PRESENT_WAIT_2_FEATURES_KHR: vk::StructureType = st(1000480001);
pub const ST_PRESENT_WAIT_2_INFO_KHR: vk::StructureType = st(1000480002);

pub const ERROR_PRESENT_TIMING_QUEUE_FULL_EXT: vk::Result = vk::Result::from_raw(-1000208000);

pub const SWAPCHAIN_CREATE_PRESENT_ID_2_BIT_KHR: vk::SwapchainCreateFlagsKHR =
    vk::SwapchainCreateFlagsKHR::from_raw(0x40);
pub const SWAPCHAIN_CREATE_PRESENT_WAIT_2_BIT_KHR: vk::SwapchainCreateFlagsKHR =
    vk::SwapchainCreateFlagsKHR::from_raw(0x80);
pub const SWAPCHAIN_CREATE_PRESENT_TIMING_BIT_EXT: vk::SwapchainCreateFlagsKHR =
    vk::SwapchainCreateFlagsKHR::from_raw(0x200);

pub const TIME_DOMAIN_PRESENT_STAGE_LOCAL_EXT: vk::TimeDomainKHR =
    vk::TimeDomainKHR::from_raw(1000208000);
pub const TIME_DOMAIN_SWAPCHAIN_LOCAL_EXT: vk::TimeDomainKHR =
    vk::TimeDomainKHR::from_raw(1000208001);

pub type PresentStageFlagsEXT = vk::Flags;
pub const PRESENT_STAGE_QUEUE_OPERATIONS_END_BIT_EXT: PresentStageFlagsEXT = 0x1;
pub const PRESENT_STAGE_REQUEST_DEQUEUED_BIT_EXT: PresentStageFlagsEXT = 0x2;
pub const PRESENT_STAGE_IMAGE_FIRST_PIXEL_OUT_BIT_EXT: PresentStageFlagsEXT = 0x4;
pub const PRESENT_STAGE_IMAGE_FIRST_PIXEL_VISIBLE_BIT_EXT: PresentStageFlagsEXT = 0x8;

pub type PastPresentationTimingFlagsEXT = vk::Flags;
pub const PAST_PRESENTATION_TIMING_ALLOW_PARTIAL_RESULTS_BIT_EXT: PastPresentationTimingFlagsEXT = 0x1;
pub const PAST_PRESENTATION_TIMING_ALLOW_OUT_OF_ORDER_RESULTS_BIT_EXT: PastPresentationTimingFlagsEXT =
    0x2;

pub type PresentTimingInfoFlagsEXT = vk::Flags;
pub const PRESENT_TIMING_INFO_PRESENT_AT_RELATIVE_TIME_BIT_EXT: PresentTimingInfoFlagsEXT = 0x1;
pub const PRESENT_TIMING_INFO_PRESENT_AT_NEAREST_REFRESH_CYCLE_BIT_EXT: PresentTimingInfoFlagsEXT =
    0x2;

/// Declares a `#[repr(C)]` Vulkan struct whose `Default` sets its `s_type` and
/// zeroes everything else.
macro_rules! vk_struct {
    ($name:ident, $stype:expr, { $($field:ident : $ty:ty),* $(,)? }) => {
        #[repr(C)]
        #[derive(Clone, Copy, Debug)]
        pub struct $name {
            pub s_type: vk::StructureType,
            $(pub $field: $ty,)*
        }
        impl Default for $name {
            fn default() -> Self {
                // SAFETY: plain C data; null pointers and zero values are valid.
                let mut value: Self = unsafe { std::mem::zeroed() };
                value.s_type = $stype;
                value
            }
        }
    };
}

vk_struct!(PhysicalDevicePresentTimingFeaturesEXT, ST_PHYSICAL_DEVICE_PRESENT_TIMING_FEATURES_EXT, {
    p_next: *mut c_void,
    present_timing: vk::Bool32,
    present_at_absolute_time: vk::Bool32,
    present_at_relative_time: vk::Bool32,
});

vk_struct!(PresentTimingSurfaceCapabilitiesEXT, ST_PRESENT_TIMING_SURFACE_CAPABILITIES_EXT, {
    p_next: *mut c_void,
    present_timing_supported: vk::Bool32,
    present_at_absolute_time_supported: vk::Bool32,
    present_at_relative_time_supported: vk::Bool32,
    present_stage_queries: PresentStageFlagsEXT,
});

vk_struct!(SwapchainCalibratedTimestampInfoEXT, ST_SWAPCHAIN_CALIBRATED_TIMESTAMP_INFO_EXT, {
    p_next: *const c_void,
    swapchain: vk::SwapchainKHR,
    present_stage: PresentStageFlagsEXT,
    time_domain_id: u64,
});

vk_struct!(SwapchainTimingPropertiesEXT, ST_SWAPCHAIN_TIMING_PROPERTIES_EXT, {
    p_next: *mut c_void,
    refresh_duration: u64,
    refresh_interval: u64,
});

vk_struct!(SwapchainTimeDomainPropertiesEXT, ST_SWAPCHAIN_TIME_DOMAIN_PROPERTIES_EXT, {
    p_next: *mut c_void,
    time_domain_count: u32,
    p_time_domains: *mut vk::TimeDomainKHR,
    p_time_domain_ids: *mut u64,
});

vk_struct!(PastPresentationTimingInfoEXT, ST_PAST_PRESENTATION_TIMING_INFO_EXT, {
    p_next: *const c_void,
    flags: PastPresentationTimingFlagsEXT,
    swapchain: vk::SwapchainKHR,
});

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentStageTimeEXT {
    pub stage: PresentStageFlagsEXT,
    pub time: u64,
}

vk_struct!(PastPresentationTimingEXT, ST_PAST_PRESENTATION_TIMING_EXT, {
    p_next: *mut c_void,
    present_id: u64,
    target_time: u64,
    present_stage_count: u32,
    p_present_stages: *mut PresentStageTimeEXT,
    time_domain: vk::TimeDomainKHR,
    time_domain_id: u64,
    report_complete: vk::Bool32,
});

vk_struct!(PastPresentationTimingPropertiesEXT, ST_PAST_PRESENTATION_TIMING_PROPERTIES_EXT, {
    p_next: *mut c_void,
    timing_properties_counter: u64,
    time_domains_counter: u64,
    presentation_timing_count: u32,
    p_presentation_timings: *mut PastPresentationTimingEXT,
});

vk_struct!(PresentTimingInfoEXT, ST_PRESENT_TIMING_INFO_EXT, {
    p_next: *const c_void,
    flags: PresentTimingInfoFlagsEXT,
    target_time: u64,
    time_domain_id: u64,
    present_stage_queries: PresentStageFlagsEXT,
    target_time_domain_present_stage: PresentStageFlagsEXT,
});

vk_struct!(PresentTimingsInfoEXT, ST_PRESENT_TIMINGS_INFO_EXT, {
    p_next: *const c_void,
    swapchain_count: u32,
    p_timing_infos: *const PresentTimingInfoEXT,
});

vk_struct!(SurfaceCapabilitiesPresentId2KHR, ST_SURFACE_CAPABILITIES_PRESENT_ID_2_KHR, {
    p_next: *mut c_void,
    present_id2_supported: vk::Bool32,
});

vk_struct!(PresentId2KHR, ST_PRESENT_ID_2_KHR, {
    p_next: *const c_void,
    swapchain_count: u32,
    p_present_ids: *const u64,
});

vk_struct!(PhysicalDevicePresentId2FeaturesKHR, ST_PHYSICAL_DEVICE_PRESENT_ID_2_FEATURES_KHR, {
    p_next: *mut c_void,
    present_id2: vk::Bool32,
});

vk_struct!(SurfaceCapabilitiesPresentWait2KHR, ST_SURFACE_CAPABILITIES_PRESENT_WAIT_2_KHR, {
    p_next: *mut c_void,
    present_wait2_supported: vk::Bool32,
});

vk_struct!(PhysicalDevicePresentWait2FeaturesKHR, ST_PHYSICAL_DEVICE_PRESENT_WAIT_2_FEATURES_KHR, {
    p_next: *mut c_void,
    present_wait2: vk::Bool32,
});

vk_struct!(PresentWait2InfoKHR, ST_PRESENT_WAIT_2_INFO_KHR, {
    p_next: *const c_void,
    present_id: u64,
    timeout: u64,
});

pub type PFN_vkSetSwapchainPresentTimingQueueSizeEXT =
    unsafe extern "system" fn(device: vk::Device, swapchain: vk::SwapchainKHR, size: u32) -> vk::Result;
pub type PFN_vkGetSwapchainTimingPropertiesEXT = unsafe extern "system" fn(
    device: vk::Device,
    swapchain: vk::SwapchainKHR,
    properties: *mut SwapchainTimingPropertiesEXT,
    counter: *mut u64,
) -> vk::Result;
pub type PFN_vkGetSwapchainTimeDomainPropertiesEXT = unsafe extern "system" fn(
    device: vk::Device,
    swapchain: vk::SwapchainKHR,
    properties: *mut SwapchainTimeDomainPropertiesEXT,
    counter: *mut u64,
) -> vk::Result;
pub type PFN_vkGetPastPresentationTimingEXT = unsafe extern "system" fn(
    device: vk::Device,
    info: *const PastPresentationTimingInfoEXT,
    properties: *mut PastPresentationTimingPropertiesEXT,
) -> vk::Result;
pub type PFN_vkWaitForPresent2KHR = unsafe extern "system" fn(
    device: vk::Device,
    swapchain: vk::SwapchainKHR,
    info: *const PresentWait2InfoKHR,
) -> vk::Result;

/// Load a device function, or `None` when its extension isn't enabled.
///
/// # Safety
/// `F` must be the function pointer type of `name`.
pub unsafe fn load<F: Copy>(instance: &ash::Instance, device: vk::Device, name: &CStr) -> Option<F> {
    debug_assert_eq!(size_of::<F>(), size_of::<unsafe extern "system" fn()>());
    let f = unsafe { instance.get_device_proc_addr(device, name.as_ptr()) }?;
    Some(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn(), F>(&f) })
}

pub(crate) const NULL: *mut c_void = ptr::null_mut();

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// Sizes and last-field offsets as compiled from vulkan_core.h (x86_64 and
    /// AArch64 share the LP64 layout).
    #[test]
    fn layouts_match_header() {
        macro_rules! check {
            ($t:ty, $f:ident, $size:expr, $off:expr) => {
                assert_eq!((size_of::<$t>(), offset_of!($t, $f)), ($size, $off), stringify!($t));
            };
        }
        check!(PhysicalDevicePresentTimingFeaturesEXT, present_at_relative_time, 32, 24);
        check!(PresentTimingSurfaceCapabilitiesEXT, present_stage_queries, 32, 28);
        check!(SwapchainCalibratedTimestampInfoEXT, time_domain_id, 40, 32);
        check!(SwapchainTimingPropertiesEXT, refresh_interval, 32, 24);
        check!(SwapchainTimeDomainPropertiesEXT, p_time_domain_ids, 40, 32);
        check!(PastPresentationTimingInfoEXT, swapchain, 32, 24);
        check!(PresentStageTimeEXT, time, 16, 8);
        check!(PastPresentationTimingEXT, report_complete, 72, 64);
        check!(PastPresentationTimingPropertiesEXT, p_presentation_timings, 48, 40);
        check!(PresentTimingInfoEXT, target_time_domain_present_stage, 48, 44);
        check!(PresentTimingsInfoEXT, p_timing_infos, 32, 24);
        check!(SurfaceCapabilitiesPresentId2KHR, present_id2_supported, 24, 16);
        check!(PresentId2KHR, p_present_ids, 32, 24);
        check!(PhysicalDevicePresentId2FeaturesKHR, present_id2, 24, 16);
        check!(SurfaceCapabilitiesPresentWait2KHR, present_wait2_supported, 24, 16);
        check!(PhysicalDevicePresentWait2FeaturesKHR, present_wait2, 24, 16);
        check!(PresentWait2InfoKHR, timeout, 32, 24);
    }
}
