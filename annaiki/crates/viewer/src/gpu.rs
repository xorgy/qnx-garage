//! Vulkan context and the unified-memory arena tiles live in.

use annaiki_pacer::present::{self, PresentSupport};
use ash::vk;
use std::collections::BTreeMap;
use std::ffi::{CStr, c_char};

pub struct Gpu {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub queue_family: u32,
    pub memory: vk::PhysicalDeviceMemoryProperties,
    pub present: PresentSupport,
    pub name: String,
    /// A host clock GPU timestamps can be calibrated against, where offered.
    pub host_domain: Option<vk::TimeDomainKHR>,
}

pub(crate) fn has(list: &[vk::ExtensionProperties], name: &CStr) -> bool {
    list.iter().any(|e| e.extension_name_as_c_str() == Ok(name))
}

/// The Vulkan libraries to try, in order: the system's loader, or on macOS
/// one in the app bundle's Frameworks, or Homebrew's (which dyld doesn't
/// search by default), else MoltenVK itself, which can stand in for a
/// loader. A loader that finds no driver it can use (none installed, or a
/// MoltenVK too old for Vulkan 1.3) fails only at creating an instance, so
/// each is tried until one makes one. One that fails stays loaded: QNX's
/// loader corrupts its heap when it's unloaded, and a library's few pages
/// cost nothing anywhere.
pub(crate) fn vulkan_libraries() -> Vec<std::path::PathBuf> {
    #[cfg(not(target_os = "macos"))]
    let libraries = vec!["libvulkan.so.1".into(), "libvulkan.so".into()];
    #[cfg(target_os = "macos")]
    let libraries = {
        let mut libraries: Vec<std::path::PathBuf> = vec!["libvulkan.dylib".into(), "libvulkan.1.dylib".into()];
        if let Some(frameworks) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("Frameworks"))) {
            libraries.extend(["libvulkan.1.dylib", "libMoltenVK.dylib"].map(|name| frameworks.join(name)));
        }
        libraries.extend(
            [
                "/opt/homebrew/lib/libvulkan.1.dylib",
                "/usr/local/lib/libvulkan.1.dylib",
                "/opt/homebrew/lib/libMoltenVK.dylib",
                "/usr/local/lib/libMoltenVK.dylib",
            ]
            .map(Into::into),
        );
        libraries
    };
    libraries
}

/// The windowing system's window, for its surface extensions.
#[cfg(target_os = "macos")]
use crate::macos::Window;
#[cfg(target_os = "qnx")]
use crate::qnx::Window;
#[cfg(not(any(target_os = "macos", target_os = "qnx")))]
use crate::wayland::Window;

impl Gpu {
    pub fn new(windowed: bool) -> Self {
        unsafe {
            let mut tried = Vec::new();
            let mut found = None;
            for library in vulkan_libraries() {
                let Ok(entry) = ash::Entry::load_from(&library) else { continue };
                match Self::create_instance(&entry, windowed) {
                    Ok(instance) => {
                        found = Some((entry, instance));
                        break;
                    }
                    Err(why) => {
                        tried.push(format!("{}: {why}", library.display()));
                        std::mem::forget(entry);
                    }
                }
            }
            let Some((entry, instance)) = found else {
                panic!(
                    "no Vulkan 1.3 implementation found{}{}",
                    tried.iter().map(|t| format!("\n  {t}")).collect::<String>(),
                    if cfg!(target_os = "macos") { "\n(on macOS: brew install molten-vk vulkan-loader)" } else { "" }
                );
            };
            // Say what was passed over, in case it was meant to be used.
            for t in &tried {
                eprintln!("vulkan: passed over {t}");
            }

            // Prefer an integrated GPU: the unified-memory path is what this
            // renderer is shaped around.
            let physicals = instance.enumerate_physical_devices().unwrap();
            let physical = *physicals
                .iter()
                .filter(|&&p| instance.get_physical_device_properties(p).api_version >= vk::API_VERSION_1_3)
                .max_by_key(|&&p| {
                    let props = instance.get_physical_device_properties(p);
                    match props.device_type {
                        vk::PhysicalDeviceType::INTEGRATED_GPU => 3,
                        vk::PhysicalDeviceType::DISCRETE_GPU => 2,
                        vk::PhysicalDeviceType::CPU => 0,
                        _ => 1,
                    }
                })
                .expect("no Vulkan device");
            let props = instance.get_physical_device_properties(physical);
            let name = props.device_name_as_c_str().unwrap().to_string_lossy().into_owned();
            let queue_family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .expect("no graphics queue") as u32;

            let dev_available = instance.enumerate_device_extension_properties(physical).unwrap();
            let present = if windowed { PresentSupport::query(&instance, physical) } else { PresentSupport::default() };
            let mut dev_exts: Vec<*const c_char> = Vec::new();
            if windowed {
                dev_exts.push(ash::khr::swapchain::NAME.as_ptr());
                dev_exts.extend(present.extension_names().iter().map(|e| e.as_ptr()));
            }
            dev_exts.retain(|&e| has(&dev_available, CStr::from_ptr(e)));
            // GPU timestamps on a host clock, to tell the pacer when frames
            // are done where the display doesn't (VK_GOOGLE_display_timing).
            let mut host_domain = None;
            if windowed && has(&dev_available, ash::khr::calibrated_timestamps::NAME) {
                let domains = ash::khr::calibrated_timestamps::Instance::new(&entry, &instance)
                    .get_physical_device_calibrateable_time_domains(physical)
                    .unwrap_or_default();
                if domains.contains(&vk::TimeDomainKHR::DEVICE) {
                    host_domain = [vk::TimeDomainKHR::CLOCK_MONOTONIC, vk::TimeDomainKHR::CLOCK_MONOTONIC_RAW]
                        .into_iter()
                        .find(|d| domains.contains(d));
                }
                if host_domain.is_some() && !dev_exts.iter().any(|&e| CStr::from_ptr(e) == ash::khr::calibrated_timestamps::NAME) {
                    dev_exts.push(ash::khr::calibrated_timestamps::NAME.as_ptr());
                }
            }
            // Required wherever offered (MoltenVK).
            let portability = c"VK_KHR_portability_subset";
            if has(&dev_available, portability) {
                dev_exts.push(portability.as_ptr());
            }

            let mut f12 = vk::PhysicalDeviceVulkan12Features::default()
                .buffer_device_address(true)
                .scalar_block_layout(true);
            let mut f13 = vk::PhysicalDeviceVulkan13Features::default()
                .dynamic_rendering(true)
                .synchronization2(true)
                // Vulkan 1.3 glslc uses demote for the shaders' discard.
                .shader_demote_to_helper_invocation(true);
            let priorities = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(queue_family).queue_priorities(&priorities)];
            let mut info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&dev_exts)
                .push_next(&mut f12)
                .push_next(&mut f13);
            let mut present_features = present.device_features();
            info.p_next = present_features.chain(info.p_next);
            let device = instance.create_device(physical, &info, None).expect("create device");
            let queue = device.get_device_queue(queue_family, 0);
            let memory = instance.get_physical_device_memory_properties(physical);
            Gpu { entry, instance, physical, device, queue, queue_family, memory, present, name, host_domain }
        }
    }

    /// An instance from `entry`, with what a window needs if `windowed`.
    unsafe fn create_instance(entry: &ash::Entry, windowed: bool) -> Result<ash::Instance, String> {
        unsafe {
            // MoltenVK refuses an instance for a newer Vulkan than its own.
            let version = entry.try_enumerate_instance_version().map_err(|e| e.to_string())?.unwrap_or(vk::API_VERSION_1_0);
            if version < vk::API_VERSION_1_3 {
                return Err(format!(
                    "Vulkan {}.{} (1.3 needed)",
                    vk::api_version_major(version),
                    vk::api_version_minor(version)
                ));
            }
            let available = entry.enumerate_instance_extension_properties(None).map_err(|e| e.to_string())?;
            let mut exts: Vec<*const c_char> = Vec::new();
            if windowed {
                for &e in Window::instance_extensions() {
                    if !has(&available, e) {
                        return Err(format!("no {}", e.to_string_lossy()));
                    }
                    exts.push(e.as_ptr());
                }
                for &e in present::instance_extensions() {
                    if has(&available, e) {
                        exts.push(e.as_ptr());
                    }
                }
            }
            // MoltenVK is a portability implementation: listed only when asked.
            let mut flags = vk::InstanceCreateFlags::empty();
            if has(&available, ash::khr::portability_enumeration::NAME) {
                exts.push(ash::khr::portability_enumeration::NAME.as_ptr());
                flags |= vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR;
            }
            let mut layers: Vec<*const c_char> = Vec::new();
            if std::env::var_os("ANNAIKI_VALIDATION").is_some() {
                layers.push(c"VK_LAYER_KHRONOS_validation".as_ptr());
            }
            let app = vk::ApplicationInfo::default().application_name(c"annaiki").api_version(vk::API_VERSION_1_3);
            let instance = entry
                .create_instance(
                    &vk::InstanceCreateInfo::default()
                        .flags(flags)
                        .application_info(&app)
                        .enabled_extension_names(&exts)
                        .enabled_layer_names(&layers),
                    None,
                )
                .map_err(|e| e.to_string())?;
            // A loader makes an instance whatever drivers are behind it.
            let devices = instance.enumerate_physical_devices().map_err(|e| e.to_string());
            let old = devices.as_deref().unwrap_or_default().iter().map(|&p| instance.get_physical_device_properties(p));
            let why = match devices.as_deref() {
                Ok([]) => "no device".into(),
                Ok(_) if !old.clone().all(|p| p.api_version < vk::API_VERSION_1_3) => return Ok(instance),
                Ok(_) => old
                    .map(|p| {
                        let name = p.device_name_as_c_str().unwrap_or_default().to_string_lossy();
                        let v = p.api_version;
                        format!("{name}: Vulkan {}.{} (1.3 needed)", vk::api_version_major(v), vk::api_version_minor(v))
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                Err(e) => e.clone(),
            };
            instance.destroy_instance(None);
            Err(why)
        }
    }

    /// The first memory type allowed by `bits` with all of `want`, preferring
    /// ones that also have `prefer`.
    pub fn memory_type(&self, bits: u32, want: vk::MemoryPropertyFlags, prefer: vk::MemoryPropertyFlags) -> u32 {
        let types = &self.memory.memory_types[..self.memory.memory_type_count as usize];
        let ok = |i: usize, f: vk::MemoryPropertyFlags| bits & (1 << i) != 0 && types[i].property_flags.contains(f);
        (0..types.len())
            .find(|&i| ok(i, want | prefer))
            .or_else(|| (0..types.len()).find(|&i| ok(i, want)))
            .expect("no suitable memory type") as u32
    }

    /// A persistently mapped buffer, device-local where the device can map
    /// its own memory (every UMA part, and resizable-BAR discrete ones).
    pub fn mapped_buffer(&self, size: u64, usage: vk::BufferUsageFlags) -> MappedBuffer {
        unsafe {
            let d = &self.device;
            let buffer = d
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(size)
                        .usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS),
                    None,
                )
                .unwrap();
            let req = d.get_buffer_memory_requirements(buffer);
            let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let type_index = self.memory_type(req.memory_type_bits, host, vk::MemoryPropertyFlags::DEVICE_LOCAL);
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let memory = d
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(type_index)
                        .push_next(&mut flags),
                    None,
                )
                .expect("allocate mapped memory");
            d.bind_buffer_memory(buffer, memory, 0).unwrap();
            let ptr = d.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap() as *mut u8;
            let address = d.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer));
            let flags = self.memory.memory_types[type_index as usize].property_flags;
            MappedBuffer { buffer, memory, ptr, address, size, flags }
        }
    }
}

pub struct MappedBuffer {
    pub buffer: vk::Buffer,
    pub memory: vk::DeviceMemory,
    pub ptr: *mut u8,
    pub address: u64,
    pub size: u64,
    pub flags: vk::MemoryPropertyFlags,
}

unsafe impl Send for MappedBuffer {}
unsafe impl Sync for MappedBuffer {}

impl MappedBuffer {
    pub fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.memory, None);
        }
    }
}

/// First-fit suballocator over a fixed range, coalescing on free.
pub struct Allocator {
    /// Free ranges by offset.
    free: BTreeMap<u64, u64>,
    pub used: u64,
}

pub const ALLOC_ALIGN: u64 = 256;

impl Allocator {
    pub fn new(capacity: u64) -> Self {
        Self { free: BTreeMap::from([(0, capacity)]), used: 0 }
    }

    pub fn alloc(&mut self, size: u64) -> Option<u64> {
        let size = size.next_multiple_of(ALLOC_ALIGN);
        let (&at, &len) = self.free.iter().find(|&(_, &len)| len >= size)?;
        self.free.remove(&at);
        if len > size {
            self.free.insert(at + size, len - size);
        }
        self.used += size;
        Some(at)
    }

    pub fn free(&mut self, at: u64, size: u64) {
        let mut size = size.next_multiple_of(ALLOC_ALIGN);
        let mut at = at;
        self.used -= size;
        if let Some((&next, &len)) = self.free.range(at + size..).next()
            && next == at + size
        {
            self.free.remove(&next);
            size += len;
        }
        if let Some((&prev, &len)) = self.free.range(..at).next_back()
            && prev + len == at
        {
            self.free.remove(&prev);
            at = prev;
            size += len;
        }
        self.free.insert(at, size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocator_coalesces() {
        let mut a = Allocator::new(4096);
        let x = a.alloc(1000).unwrap();
        let y = a.alloc(1000).unwrap();
        let z = a.alloc(1000).unwrap();
        a.free(y, 1000);
        a.free(x, 1000);
        a.free(z, 1000);
        assert_eq!(a.used, 0);
        assert_eq!(a.free.len(), 1);
        assert_eq!(a.alloc(4096), Some(0));
    }
}
