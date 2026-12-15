//! Where frames are drawn: a Wayland swapchain or an offscreen image.

use crate::gpu::Gpu;
use crate::render::DEPTH_FORMAT;
use annaiki_pacer::present::SurfaceSupport;
use ash::vk;

pub struct Image {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub memory: vk::DeviceMemory,
}

impl Image {
    /// A device-local image. Transient attachments get lazily allocated
    /// memory where offered, which tilers never back with DRAM at all.
    pub fn new(gpu: &Gpu, format: vk::Format, extent: vk::Extent2D, usage: vk::ImageUsageFlags, aspect: vk::ImageAspectFlags) -> Self {
        let d = &gpu.device;
        unsafe {
            let image = d
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(usage),
                    None,
                )
                .unwrap();
            let req = d.get_image_memory_requirements(image);
            let prefer = if usage.contains(vk::ImageUsageFlags::TRANSIENT_ATTACHMENT) {
                vk::MemoryPropertyFlags::LAZILY_ALLOCATED
            } else {
                vk::MemoryPropertyFlags::empty()
            };
            let type_index = gpu.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL, prefer);
            let memory = d
                .allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(type_index), None)
                .unwrap();
            d.bind_image_memory(image, memory, 0).unwrap();
            let view = d
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(format)
                        .subresource_range(range(aspect)),
                    None,
                )
                .unwrap();
            Image { image, view, memory }
        }
    }

    pub fn depth(gpu: &Gpu, extent: vk::Extent2D) -> Self {
        Self::new(
            gpu,
            DEPTH_FORMAT,
            extent,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::TRANSIENT_ATTACHMENT,
            vk::ImageAspectFlags::DEPTH,
        )
    }

    pub fn destroy(&self, d: &ash::Device) {
        unsafe {
            d.destroy_image_view(self.view, None);
            d.destroy_image(self.image, None);
            d.free_memory(self.memory, None);
        }
    }
}

pub fn range(aspect: vk::ImageAspectFlags) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default().aspect_mask(aspect).level_count(1).layer_count(1)
}

pub struct Swapchain {
    pub loader: ash::khr::swapchain::Device,
    pub swapchain: vk::SwapchainKHR,
    pub images: Vec<vk::Image>,
    pub views: Vec<vk::ImageView>,
    /// Signalled by each image's rendering, waited by its present. One per
    /// image, since a present may hold its semaphore until the image returns.
    pub rendered: Vec<vk::Semaphore>,
    pub depth: Image,
    pub extent: vk::Extent2D,
    pub format: vk::Format,
}

impl Swapchain {
    pub fn new(
        gpu: &Gpu,
        surface: vk::SurfaceKHR,
        surface_fn: &ash::khr::surface::Instance,
        support: &SurfaceSupport,
        size: (u32, u32),
        old: vk::SwapchainKHR,
    ) -> Self {
        let d = &gpu.device;
        unsafe {
            let caps = surface_fn.get_physical_device_surface_capabilities(gpu.physical, surface).unwrap();
            let formats = surface_fn.get_physical_device_surface_formats(gpu.physical, surface).unwrap();
            // UNORM: colours are blended as authored, like every web map.
            let format = formats
                .iter()
                .find(|f| f.format == vk::Format::B8G8R8A8_UNORM)
                .or_else(|| formats.iter().find(|f| f.format == vk::Format::R8G8B8A8_UNORM))
                .copied()
                .unwrap_or(formats[0]);
            let extent = if caps.current_extent.width != u32::MAX {
                caps.current_extent
            } else {
                vk::Extent2D { width: size.0, height: size.1 }
            };
            let count = (caps.min_image_count + 1).min(if caps.max_image_count == 0 { u32::MAX } else { caps.max_image_count });
            let loader = ash::khr::swapchain::Device::new(&gpu.instance, d);
            let swapchain = loader
                .create_swapchain(
                    &vk::SwapchainCreateInfoKHR::default()
                        .flags(support.swapchain_create_flags())
                        .surface(surface)
                        .min_image_count(count)
                        .image_format(format.format)
                        .image_color_space(format.color_space)
                        .image_extent(extent)
                        .image_array_layers(1)
                        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
                        .pre_transform(vk::SurfaceTransformFlagsKHR::IDENTITY)
                        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
                        .present_mode(vk::PresentModeKHR::FIFO)
                        .clipped(true)
                        .old_swapchain(old),
                    None,
                )
                .expect("create swapchain");
            let images = loader.get_swapchain_images(swapchain).unwrap();
            eprintln!("swapchain: {} images ({} minimum), {:?}", images.len(), caps.min_image_count, extent);
            let views = images
                .iter()
                .map(|&image| {
                    d.create_image_view(
                        &vk::ImageViewCreateInfo::default()
                            .image(image)
                            .view_type(vk::ImageViewType::TYPE_2D)
                            .format(format.format)
                            .subresource_range(range(vk::ImageAspectFlags::COLOR)),
                        None,
                    )
                    .unwrap()
                })
                .collect();
            let rendered =
                images.iter().map(|_| d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None).unwrap()).collect();
            let depth = Image::depth(gpu, extent);
            Swapchain { loader, swapchain, images, views, rendered, depth, extent, format: format.format }
        }
    }

    /// Destroy everything but the swapchain handle itself, which the caller
    /// may still pass as `old` to its replacement.
    pub fn destroy_resources(&self, d: &ash::Device) {
        unsafe {
            for &v in &self.views {
                d.destroy_image_view(v, None);
            }
            for &s in &self.rendered {
                d.destroy_semaphore(s, None);
            }
        }
        self.depth.destroy(d);
    }
}
