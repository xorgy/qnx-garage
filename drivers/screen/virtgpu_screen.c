/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * libvirtgpu-screen.so: see virtgpu_screen.h.
 */

#include <devctl.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include <screen/screen.h>
#include <vulkan/vulkan.h>

#include "virtgpu_screen.h"

#define CAPSET_VENUS 4
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static int fd = -1;

bool vgs_tracing, vgs_stats;
int vgs_trace_level;

double
vgs_trace_ms(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

/* Whether buffers only the GPU and display use are made for them (tiled,
 * in the GPU's memory), else as for the CPU (linear, host-cached), which
 * Screen's CPU compositor (screen-sw.so) reads as it reads any: the former
 * where Screen composites with our blitter (or nothing on the CPU, as where
 * windows always cover the display).
 */
static bool tiled;
bool vgs_gpu_blitter;

/*
 * Whether Screen's configuration (screen -c FILE) composites with our
 * blitter (blit-config = virtgpu).  Screen loads its blit module the first
 * time it composites, and buffers are made before that (an application
 * covering the display is shown as it is): they'd be linear, which hosts
 * may scan out worse, until a swapchain is made again after Screen first
 * composites.
 */
static bool
config_blits_on_gpu(void)
{
   char cmdline[1024];
   const int fd = open("/proc/self/cmdline", O_RDONLY | O_CLOEXEC);
   if (fd < 0)
      return false;
   const ssize_t n = read(fd, cmdline, sizeof(cmdline) - 1);
   close(fd);
   if (n <= 0)
      return false;
   cmdline[n] = 0;
   const char *path = NULL;
   for (const char *arg = cmdline; arg < cmdline + n; arg += strlen(arg) + 1) {
      if (!strcmp(arg, "-c") && arg + strlen(arg) + 1 < cmdline + n)
         path = arg + strlen(arg) + 1;
      else if (!strncmp(arg, "-c", 2) && arg[2])
         path = arg + 2;
   }
   FILE *f = path ? fopen(path, "r") : NULL;
   if (!f)
      return false;
   bool gpu = false;
   char line[256];
   while (fgets(line, sizeof(line), f)) {
      char *hash = strchr(line, '#');
      if (hash)
         *hash = 0;
      const char *key = strstr(line, "blit-config");
      const char *eq = key ? strchr(key, '=') : NULL;
      if (eq && strstr(eq, "virtgpu"))
         gpu = true;
   }
   fclose(f);
   return gpu;
}

__attribute__((constructor)) static void
vgs_start(void)
{
   const char *trace = getenv("VIRTGPU_SCREEN_TRACE");
   vgs_tracing = trace != NULL;
   vgs_trace_level = trace ? (atoi(trace) > 1 ? 2 : 1) : 0;
   vgs_stats = getenv("VIRTGPU_SCREEN_STATS") != NULL;
   const char *t = getenv("VIRTGPU_SCREEN_TILED");
   tiled = t ? atoi(t) != 0 : config_blits_on_gpu();
}

/* ----- devg-virtgpu ------------------------------------------------------ */

/* How long the first vgs_init() waits for devg-virtgpu to appear (at boot,
 * Screen can start before it), in ms.
 */
#define DEVICE_WAIT_MS 10000

static int
open_device(const char *path)
{
   static bool waited;
   int file = open(path, O_RDWR | O_CLOEXEC);
   if (file < 0 && errno == ENOENT && !waited) {
      vgs_log("waiting for %s", path);
      for (int ms = 0; file < 0 && errno == ENOENT && ms < DEVICE_WAIT_MS; ms += 100) {
         usleep(100000);
         file = open(path, O_RDWR | O_CLOEXEC);
      }
   }
   waited = true;
   return file;
}

int
vgs_init(void)
{
   pthread_mutex_lock(&lock);
   int ret = 0;
   if (fd < 0) {
      /* (another devg-virtgpu's, for one started with -p) */
      const char *path = getenv("VIRTGPU_SCREEN_DEVICE");
      if (!path)
         path = VIRTGPU_QNX_PATH;
      fd = open_device(path);
      if (fd < 0) {
         ret = errno;
         vgs_log_some("%s: %s", path, strerror(ret));
      } else {
         /* A context (for imports and flips): Venus's, as no other is
          * needed for those.
          */
         struct virtgpu_qnx_context_init init = {.capset_id = CAPSET_VENUS,
                                                 .num_rings = 1};
         strcpy(init.name, "screen");
         ret = devctl(fd, DCMD_VIRTGPU_CONTEXT_INIT, &init, sizeof(init), NULL);
         if (ret) {
            vgs_log_some("context: %s", strerror(ret));
            close(fd);
            fd = -1;
         }
      }
   }
   pthread_mutex_unlock(&lock);
   return ret;
}

int
vgs_fd(void)
{
   return fd;
}

int
vgs_file_token(int file, uint64_t *token)
{
   struct virtgpu_qnx_bound bound;
   const int ret = devctl(file, DCMD_VIRTGPU_BOUND, &bound, sizeof(bound), NULL);
   *token = ret ? 0 : bound.token;
   return ret;
}

struct blob_ref {
   uint64_t token;
   uint32_t handle;
   unsigned refs;
};
static struct blob_ref *blobs;
static size_t blob_count, blob_cap;

int
vgs_blob_get(uint64_t token, uint32_t *handle)
{
   int ret = vgs_init();
   if (ret)
      return ret;
   pthread_mutex_lock(&lock);
   for (size_t i = 0; i < blob_count; i++) {
      if (blobs[i].token == token) {
         blobs[i].refs++;
         *handle = blobs[i].handle;
         pthread_mutex_unlock(&lock);
         return 0;
      }
   }
   if (blob_count == blob_cap) {
      const size_t cap = blob_cap ? blob_cap * 2 : 64;
      struct blob_ref *b = realloc(blobs, cap * sizeof(*b));
      if (b) {
         blobs = b;
         blob_cap = cap;
      } else {
         ret = ENOMEM;
      }
   }
   struct virtgpu_qnx_import import = {.token = token};
   if (!ret)
      ret = devctl(fd, DCMD_VIRTGPU_IMPORT, &import, sizeof(import), NULL);
   if (!ret) {
      blobs[blob_count++] = (struct blob_ref){token, import.handle, 1};
      *handle = import.handle;
   }
   pthread_mutex_unlock(&lock);
   return ret;
}

void
vgs_blob_put(uint64_t token)
{
   pthread_mutex_lock(&lock);
   for (size_t i = 0; i < blob_count; i++) {
      if (blobs[i].token == token) {
         if (!--blobs[i].refs) {
            struct virtgpu_qnx_handle h = {.handle = blobs[i].handle};
            devctl(fd, DCMD_VIRTGPU_CLOSE, &h, sizeof(h), NULL);
            blobs[i] = blobs[--blob_count];
         }
         break;
      }
   }
   pthread_mutex_unlock(&lock);
}

int
vgs_display_info(struct virtgpu_qnx_display_info *info)
{
   int ret = vgs_init();
   return ret ? ret : devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, info, sizeof(*info), NULL);
}

int
vgs_scanout_formats(uint32_t scanout, struct virtgpu_qnx_scanout_formats *formats)
{
   int ret = vgs_init();
   if (ret)
      return ret;
   memset(formats, 0, sizeof(*formats));
   formats->scanout = scanout;
   return devctl(fd, DCMD_VIRTGPU_SCANOUT_FORMATS, formats, sizeof(*formats), NULL);
}

/* ----- formats ----------------------------------------------------------- */

#define fourcc_code(a, b, c, d)                                              \
   ((uint32_t)(a) | ((uint32_t)(b) << 8) | ((uint32_t)(c) << 16) |          \
    ((uint32_t)(d) << 24))

/* Screen's formats name a native-endian word, high bits first:
 * SCREEN_FORMAT_RGBA8888 is A in bits 31..24, so B, G, R, A in memory, as
 * DRM's ARGB8888 and Vulkan's B8G8R8A8.
 */
static const struct {
   int screen;
   uint32_t fourcc;
   VkFormat vk;
   unsigned bpp;
} formats[] = {
   {SCREEN_FORMAT_RGBA8888, fourcc_code('A', 'R', '2', '4'), VK_FORMAT_B8G8R8A8_UNORM, 4},
   {SCREEN_FORMAT_RGBX8888, fourcc_code('X', 'R', '2', '4'), VK_FORMAT_B8G8R8A8_UNORM, 4},
   {SCREEN_FORMAT_BGRA8888, fourcc_code('A', 'B', '2', '4'), VK_FORMAT_R8G8B8A8_UNORM, 4},
   {SCREEN_FORMAT_BGRX8888, fourcc_code('X', 'B', '2', '4'), VK_FORMAT_R8G8B8A8_UNORM, 4},
   {SCREEN_FORMAT_RGBA1010102, fourcc_code('A', 'R', '3', '0'), VK_FORMAT_A2R10G10B10_UNORM_PACK32, 4},
   {SCREEN_FORMAT_RGBX1010102, fourcc_code('X', 'R', '3', '0'), VK_FORMAT_A2R10G10B10_UNORM_PACK32, 4},
   {SCREEN_FORMAT_BGRA1010102, fourcc_code('A', 'B', '3', '0'), VK_FORMAT_A2B10G10R10_UNORM_PACK32, 4},
   {SCREEN_FORMAT_BGRX1010102, fourcc_code('X', 'B', '3', '0'), VK_FORMAT_A2B10G10R10_UNORM_PACK32, 4},
   {SCREEN_FORMAT_RGB565, fourcc_code('R', 'G', '1', '6'), VK_FORMAT_R5G6B5_UNORM_PACK16, 2},
   {SCREEN_FORMAT_BYTE, fourcc_code('R', '8', ' ', ' '), VK_FORMAT_R8_UNORM, 1},
};

static int
format_index(int screen_format)
{
   for (unsigned i = 0; i < ARRAY_SIZE(formats); i++) {
      if (formats[i].screen == screen_format)
         return (int)i;
   }
   return -1;
}

uint32_t
vgs_fourcc(int screen_format)
{
   const int i = format_index(screen_format);
   return i < 0 ? 0 : formats[i].fourcc;
}

unsigned
vgs_bpp(int screen_format)
{
   const int i = format_index(screen_format);
   return i < 0 ? 0 : formats[i].bpp;
}

/* ----- the Vulkan device ------------------------------------------------- */

static struct {
   VkInstance instance;
   VkPhysicalDevice physical;
   VkDevice device;
   VkPhysicalDeviceMemoryProperties memory;
   uint32_t queue_family; /* a graphics one */
   uint32_t max_size;     /* of an image, either way */
   bool dynamic_rendering;
   PFN_vkGetInstanceProcAddr gipa;
#define VK_FN(name) PFN_vk##name name
   VK_FN(GetDeviceProcAddr);
   VK_FN(DestroyInstance);
   VK_FN(EnumeratePhysicalDevices);
   VK_FN(GetPhysicalDeviceProperties);
   VK_FN(GetPhysicalDeviceMemoryProperties);
   VK_FN(GetPhysicalDeviceFormatProperties2);
   VK_FN(GetPhysicalDeviceImageFormatProperties2);
   VK_FN(GetPhysicalDeviceQueueFamilyProperties);
   VK_FN(GetPhysicalDeviceFeatures2);
   VK_FN(CreateDevice);
   VK_FN(CreateImage);
   VK_FN(DestroyImage);
   VK_FN(GetImageMemoryRequirements);
   VK_FN(GetImageSubresourceLayout);
   VK_FN(GetImageDrmFormatModifierPropertiesEXT);
   VK_FN(AllocateMemory);
   VK_FN(FreeMemory);
   VK_FN(BindImageMemory);
   VK_FN(GetMemoryFdKHR);
#undef VK_FN
} vk;

/* Starts the Vulkan device: Mesa's Venus driver, loaded directly (QNX's
 * loader finds drivers through Screen, which is starting).
 */
static bool
vk_start(void)
{
   const char *path = getenv("VIRTGPU_SCREEN_VULKAN");
   static void *lib;
   if (!lib)
      lib = dlopen(path ? path : "libvulkan_virtio.so", RTLD_NOW | RTLD_LOCAL);
   if (!lib) {
      vgs_log_some("%s: %s", path ? path : "libvulkan_virtio.so", dlerror());
      return false;
   }
   PFN_vkGetInstanceProcAddr gipa =
      (PFN_vkGetInstanceProcAddr)dlsym(lib, "vk_icdGetInstanceProcAddr");
   VkResult (*negotiate)(uint32_t *) =
      (VkResult(*)(uint32_t *))dlsym(lib, "vk_icdNegotiateLoaderICDInterfaceVersion");
   if (!gipa) {
      vgs_log_some("the Vulkan driver lacks vk_icdGetInstanceProcAddr");
      return false;
   }
   vk.gipa = gipa;
   if (negotiate) {
      uint32_t version = 5;
      negotiate(&version);
   }

   PFN_vkCreateInstance create_instance =
      (PFN_vkCreateInstance)gipa(NULL, "vkCreateInstance");
   const VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "screen",
      .apiVersion = VK_API_VERSION_1_3,
   };
   const VkInstanceCreateInfo instance_info = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &app,
   };
   VkResult r = create_instance(&instance_info, NULL, &vk.instance);
   if (r != VK_SUCCESS) {
      vgs_log_some("vkCreateInstance: %d", r);
      vk.instance = VK_NULL_HANDLE;
      return false;
   }
#define LOAD(name) vk.name = (PFN_vk##name)gipa(vk.instance, "vk" #name)
   LOAD(GetDeviceProcAddr);
   LOAD(DestroyInstance);
   LOAD(EnumeratePhysicalDevices);
   LOAD(GetPhysicalDeviceProperties);
   LOAD(GetPhysicalDeviceMemoryProperties);
   LOAD(GetPhysicalDeviceFormatProperties2);
   LOAD(GetPhysicalDeviceImageFormatProperties2);
   LOAD(GetPhysicalDeviceQueueFamilyProperties);
   LOAD(GetPhysicalDeviceFeatures2);
   LOAD(CreateDevice);
#undef LOAD

   uint32_t count = 1;
   r = vk.EnumeratePhysicalDevices(vk.instance, &count, &vk.physical);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || !count) {
      vgs_log_some("no Vulkan device");
      return false;
   }
   VkPhysicalDeviceProperties properties;
   vk.GetPhysicalDeviceProperties(vk.physical, &properties);
   vk.max_size = properties.limits.maxImageDimension2D;
   vk.GetPhysicalDeviceMemoryProperties(vk.physical, &vk.memory);
   for (uint32_t i = 0; i < vk.memory.memoryTypeCount; i++)
      vgs_trace("memory type %u: flags 0x%x, heap %u", i, vk.memory.memoryTypes[i].propertyFlags,
                vk.memory.memoryTypes[i].heapIndex);

   /* A graphics queue and dynamic rendering, for the blitter (blit.c). */
   VkQueueFamilyProperties families[16];
   uint32_t family_count = ARRAY_SIZE(families);
   vk.GetPhysicalDeviceQueueFamilyProperties(vk.physical, &family_count, families);
   vk.queue_family = 0;
   for (uint32_t i = family_count; i-- > 0;) {
      if (families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT)
         vk.queue_family = i;
   }
   VkPhysicalDeviceVulkan13Features features13 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
   };
   VkPhysicalDeviceFeatures2 features = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
      .pNext = &features13,
   };
   vk.GetPhysicalDeviceFeatures2(vk.physical, &features);
   vk.dynamic_rendering = features13.dynamicRendering;
   const VkPhysicalDeviceVulkan13Features enable13 = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
      .dynamicRendering = vk.dynamic_rendering,
   };

   const float priority = 1.0f;
   const VkDeviceQueueCreateInfo queue = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
      .queueFamilyIndex = vk.queue_family,
      .queueCount = 1,
      .pQueuePriorities = &priority,
   };
   /* Memory exported as dma-bufs: on QNX, files of devg-virtgpu's blobs
    * (DCMD_VIRTGPU_BIND), which Screen gives its clients.
    */
   const char *exts[] = {
      VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME,
      VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME,
      VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME,
   };
   const VkDeviceCreateInfo device_info = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .pNext = &enable13,
      .queueCreateInfoCount = 1,
      .pQueueCreateInfos = &queue,
      .enabledExtensionCount = ARRAY_SIZE(exts),
      .ppEnabledExtensionNames = exts,
   };
   r = vk.CreateDevice(vk.physical, &device_info, NULL, &vk.device);
   if (r != VK_SUCCESS) {
      vgs_log_some("vkCreateDevice: %d", r);
      vk.device = VK_NULL_HANDLE;
      return false;
   }
#define LOAD(name) vk.name = (PFN_vk##name)vk.GetDeviceProcAddr(vk.device, "vk" #name)
   LOAD(CreateImage);
   LOAD(DestroyImage);
   LOAD(GetImageMemoryRequirements);
   LOAD(GetImageSubresourceLayout);
   LOAD(GetImageDrmFormatModifierPropertiesEXT);
   LOAD(AllocateMemory);
   LOAD(FreeMemory);
   LOAD(BindImageMemory);
   LOAD(GetMemoryFdKHR);
#undef LOAD
   return true;
}

/* The Vulkan device, started the first time it's asked for, and the next time
 * if it couldn't be (the host may have had no memory for it then).  Must
 * hold the lock.
 */
static bool
vk_init_locked(void)
{
   if (vk.device || vk_start())
      return true;
   if (vk.instance && vk.DestroyInstance)
      vk.DestroyInstance(vk.instance, NULL);
   vk.instance = VK_NULL_HANDLE;
   return false;
}

/* The image usage Screen's buffers are made for: anything Screen's
 * clients and composition do with them.
 */
#define IMAGE_USAGE                                                          \
   (VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |       \
    VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT)

static bool
modifier_ok(VkFormat format, uint64_t modifier)
{
   const VkPhysicalDeviceImageDrmFormatModifierInfoEXT modifier_info = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_DRM_FORMAT_MODIFIER_INFO_EXT,
      .drmFormatModifier = modifier,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
   };
   const VkPhysicalDeviceExternalImageFormatInfo external_info = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO,
      .pNext = &modifier_info,
      .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
   };
   const VkPhysicalDeviceImageFormatInfo2 info = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
      .pNext = &external_info,
      .format = format,
      .type = VK_IMAGE_TYPE_2D,
      .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
      .usage = IMAGE_USAGE,
   };
   VkExternalImageFormatProperties external_props = {
      .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES,
   };
   VkImageFormatProperties2 props = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2,
      .pNext = &external_props,
   };
   return vk.GetPhysicalDeviceImageFormatProperties2(vk.physical, &info, &props) ==
             VK_SUCCESS &&
          (external_props.externalMemoryProperties.externalMemoryFeatures &
           VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT);
}

/* The layouts to make a buffer in, best first: those the host scans out
 * directly that the GPU renders to, and linear (which the host scans out
 * too) last.  With the CPU using it, linear only.
 */
static unsigned
choose_modifiers(int screen_format, VkFormat format, bool cpu, uint64_t *out,
                 unsigned max)
{
   unsigned n = 0;
   const uint32_t fourcc = vgs_fourcc(screen_format);
   if (!cpu && (tiled || vgs_gpu_blitter) && fourcc &&
       vk.GetImageDrmFormatModifierPropertiesEXT) {
      VkDrmFormatModifierPropertiesEXT props[64];
      VkDrmFormatModifierPropertiesListEXT list = {
         .sType = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT,
         .drmFormatModifierCount = ARRAY_SIZE(props),
         .pDrmFormatModifierProperties = props,
      };
      VkFormatProperties2 format_props = {
         .sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2,
         .pNext = &list,
      };
      vk.GetPhysicalDeviceFormatProperties2(vk.physical, format, &format_props);
      const VkFormatFeatureFlags needed =
         VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT |
         VK_FORMAT_FEATURE_TRANSFER_SRC_BIT | VK_FORMAT_FEATURE_TRANSFER_DST_BIT;

      /* The first display's: Screen's buffers mostly go to it. */
      struct virtgpu_qnx_scanout_formats scanout;
      if (!vgs_scanout_formats(0, &scanout)) {
         for (uint32_t i = 0; i < scanout.count && n + 1 < max; i++) {
            const struct virtgpu_qnx_scanout_format *f = &scanout.formats[i];
            if (f->fourcc != fourcc || f->modifier == 0)
               continue;
            for (uint32_t j = 0; j < list.drmFormatModifierCount && j < ARRAY_SIZE(props); j++) {
               if (props[j].drmFormatModifier == f->modifier &&
                   props[j].drmFormatModifierPlaneCount == 1 &&
                   (props[j].drmFormatModifierTilingFeatures & needed) == needed &&
                   modifier_ok(format, f->modifier))
                  out[n++] = f->modifier;
            }
         }
      }
   }
   out[n++] = 0; /* DRM_FORMAT_MOD_LINEAR */
   return n;
}

static uint32_t
memory_type(uint32_t bits, VkMemoryPropertyFlags want, VkMemoryPropertyFlags prefer)
{
   uint32_t best = UINT32_MAX;
   for (uint32_t i = 0; i < vk.memory.memoryTypeCount; i++) {
      const VkMemoryPropertyFlags f = vk.memory.memoryTypes[i].propertyFlags;
      if (!(bits & (1u << i)) || (f & want) != want)
         continue;
      if ((f & prefer) == prefer)
         return i;
      if (best == UINT32_MAX)
         best = i;
   }
   return best;
}

bool
vgs_vk_get(struct vgs_vk *out)
{
   if (vgs_init())
      return false;
   pthread_mutex_lock(&lock);
   const bool ready = vk_init_locked();
   pthread_mutex_unlock(&lock);
   if (!ready)
      return false;
   *out = (struct vgs_vk){
      .instance = vk.instance,
      .physical = vk.physical,
      .device = vk.device,
      .queue_family = vk.queue_family,
      .dynamic_rendering = vk.dynamic_rendering,
      .get_instance_proc_addr = vk.gipa,
      .get_device_proc_addr = vk.GetDeviceProcAddr,
   };
   return true;
}

/* The images made, by token, for the blitter (under lock). */
static struct vgs_image **images;
static size_t image_count, image_cap;

const struct vgs_image *
vgs_image_find(uint64_t token)
{
   const struct vgs_image *found = NULL;
   pthread_mutex_lock(&lock);
   for (size_t i = 0; i < image_count && !found; i++) {
      if (images[i]->token == token)
         found = images[i];
   }
   pthread_mutex_unlock(&lock);
   return found;
}

bool (*vgs_image_release_hook)(const struct vgs_image *img);

static void
image_register(struct vgs_image *img)
{
   pthread_mutex_lock(&lock);
   if (image_count == image_cap) {
      const size_t cap = image_cap ? image_cap * 2 : 64;
      struct vgs_image **p = realloc(images, cap * sizeof(*p));
      if (p) {
         images = p;
         image_cap = cap;
      }
   }
   if (image_count < image_cap)
      images[image_count++] = img;
   else
      vgs_log_some("no memory to list a buffer: the GPU doesn't composite it");
   pthread_mutex_unlock(&lock);
}

static void
image_unregister(const struct vgs_image *img)
{
   pthread_mutex_lock(&lock);
   for (size_t i = 0; i < image_count; i++) {
      if (images[i] == img) {
         images[i] = images[--image_count];
         break;
      }
   }
   pthread_mutex_unlock(&lock);
}

int
vgs_image_create(int width, int height, int screen_format, int usage,
                 struct vgs_image *img)
{
   return vgs_image_create_in(width, height, screen_format, usage, NULL, img);
}

int
vgs_image_create_in(int width, int height, int screen_format, int usage,
                    const uint64_t *modifier, struct vgs_image *img)
{
   *img = (struct vgs_image){.fd = -1, .file = -1};
   const int fi = format_index(screen_format);
   if (fi < 0 || width <= 0 || height <= 0)
      return ENOTSUP;
   int ret = vgs_init();
   if (ret)
      return ret;

   pthread_mutex_lock(&lock);
   const bool ready = vk_init_locked();
   pthread_mutex_unlock(&lock);
   if (!ready)
      return ENODEV;

   if ((uint32_t)width > vk.max_size || (uint32_t)height > vk.max_size) {
      vgs_log_some("a buffer of %dx%d is more than the GPU takes (%u)", width, height,
                   vk.max_size);
      return EINVAL;
   }
   const VkFormat format = formats[fi].vk;
   const bool cpu = usage & (SCREEN_USAGE_READ | SCREEN_USAGE_WRITE);
   uint64_t modifiers[16];
   const unsigned modifier_count =
      modifier ? (modifiers[0] = *modifier, 1)
               : choose_modifiers(screen_format, format, cpu, modifiers, ARRAY_SIZE(modifiers));

   const VkImageDrmFormatModifierListCreateInfoEXT modifier_list = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_LIST_CREATE_INFO_EXT,
      .drmFormatModifierCount = modifier_count,
      .pDrmFormatModifiers = modifiers,
   };
   const VkExternalMemoryImageCreateInfo external = {
      .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
      .pNext = &modifier_list,
      .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
   };
   const VkImageCreateInfo image_info = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .pNext = &external,
      .imageType = VK_IMAGE_TYPE_2D,
      .format = format,
      .extent = {(uint32_t)width, (uint32_t)height, 1},
      .mipLevels = 1,
      .arrayLayers = 1,
      .samples = VK_SAMPLE_COUNT_1_BIT,
      .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
      .usage = IMAGE_USAGE,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
      .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
   };
   VkImage image;
   VkResult r = vk.CreateImage(vk.device, &image_info, NULL, &image);
   if (r != VK_SUCCESS) {
      vgs_log_some("vkCreateImage(%dx%d, format %d): %d", width, height, screen_format, r);
      return ENOMEM;
   }

   VkMemoryRequirements req;
   vk.GetImageMemoryRequirements(vk.device, image, &req);
   if (req.size > INT_MAX) { /* (win_image_t's size is an int) */
      vgs_log_some("a buffer of %dx%d takes too much memory", width, height);
      vk.DestroyImage(vk.device, image, NULL);
      return ENOMEM;
   }
   /* Host visible, for Screen to map.  Where the CPU may use it (or Screen
    * composite it on the CPU), cached: the guest maps it as the host does,
    * and a mapping the host has cached is one the host's GPU snoops, so the
    * CPU's writes reach it without flushes, and its reads are fast (from
    * memory the host maps write-combined, the CPU reads at a tenth of the
    * speed or less).  Else (Screen composites with our blitter, on the GPU)
    * in the GPU's memory, mapped write-combined.
    */
   const bool for_cpu = cpu || !(tiled || vgs_gpu_blitter);
   const uint32_t type =
      for_cpu ? memory_type(req.memoryTypeBits,
                            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                               VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                            VK_MEMORY_PROPERTY_HOST_CACHED_BIT)
              : memory_type(req.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
   if (type == UINT32_MAX) {
      vk.DestroyImage(vk.device, image, NULL);
      vgs_log_some("no host visible memory for an image");
      return ENOMEM;
   }
   const VkMemoryDedicatedAllocateInfo dedicated = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
      .image = image,
   };
   const VkExportMemoryAllocateInfo export_info = {
      .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
      .pNext = &dedicated,
      .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
   };
   const VkDeviceSize size = req.size;
   const VkMemoryAllocateInfo alloc_info = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .pNext = &export_info,
      .allocationSize = size,
      .memoryTypeIndex = type,
   };
   VkDeviceMemory memory = VK_NULL_HANDLE;
   r = vk.AllocateMemory(vk.device, &alloc_info, NULL, &memory);
   if (r == VK_SUCCESS)
      r = vk.BindImageMemory(vk.device, image, memory, 0);
   if (r != VK_SUCCESS) {
      vgs_log_some("allocating an image's memory (%" PRIu64 " bytes): %d",
                   (uint64_t)size, r);
      vk.FreeMemory(vk.device, memory, NULL);
      vk.DestroyImage(vk.device, image, NULL);
      return ENOMEM;
   }

   VkImageDrmFormatModifierPropertiesEXT chosen = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_PROPERTIES_EXT,
   };
   if (vk.GetImageDrmFormatModifierPropertiesEXT)
      vk.GetImageDrmFormatModifierPropertiesEXT(vk.device, image, &chosen);
   const VkImageSubresource plane = {.aspectMask = VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT};
   VkSubresourceLayout layout;
   vk.GetImageSubresourceLayout(vk.device, image, &plane, &layout);

   /* The memory's file (its dma-buf), for Screen's clients, and our own
    * blob of it, by its token.
    */
   const VkMemoryGetFdInfoKHR fd_info = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
      .memory = memory,
      .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
   };
   int file = -1;
   uint64_t token = 0;
   uint32_t handle = 0;
   r = vk.GetMemoryFdKHR(vk.device, &fd_info, &file);
   if (r != VK_SUCCESS || (ret = vgs_file_token(file, &token)) ||
       (ret = vgs_blob_get(token, &handle))) {
      vgs_log_some("sharing an image's memory: %d / %s", r, strerror(ret ? ret : EIO));
      if (file >= 0)
         close(file);
      vk.FreeMemory(vk.device, memory, NULL);
      vk.DestroyImage(vk.device, image, NULL);
      return ret ? ret : EIO;
   }

   *img = (struct vgs_image){
      .token = token,
      .handle = handle,
      .size = size,
      .offset = layout.offset,
      .stride = (uint32_t)layout.rowPitch,
      .modifier = chosen.drmFormatModifier,
      .fd = -1,
      .file = file,
      .width = (uint32_t)width,
      .height = (uint32_t)height,
      .vk_format = (uint32_t)format,
      .vk_image = (uint64_t)(uintptr_t)image,
      .vk_memory = (uint64_t)(uintptr_t)memory,
   };

   /* Screen's mapping, through its own blob: shared memory it can pass on
    * to clients.
    */
   struct virtgpu_qnx_map map = {.handle = handle};
   ret = devctl(fd, DCMD_VIRTGPU_MAP, &map, sizeof(map), NULL);
   if (!ret && map.size < size)
      ret = EIO;
   if (!ret) {
      img->fd = shm_open_handle((shm_handle_t)map.shm_handle, O_RDWR);
      if (img->fd < 0)
         ret = errno;
   }
   /* Mapped as the host has it: a cached mapping of memory the host's GPU
    * doesn't snoop would keep the CPU's writes from it.  (PROT_NOCACHE is
    * write-combining on x86.)
    */
   img->cached = (map.map_info & VIRTGPU_QNX_MAP_CACHE_MASK) == VIRTGPU_QNX_MAP_CACHE_CACHED;
   vgs_trace("  image memory: type %u, map cache %u", type, map.map_info);
   if (!ret) {
      img->vaddr = mmap(NULL, map.size, PROT_READ | PROT_WRITE | (img->cached ? 0 : PROT_NOCACHE),
                        MAP_SHARED, img->fd, 0);
      if (img->vaddr == MAP_FAILED) {
         img->vaddr = NULL;
         ret = errno;
      } else {
         img->map_size = map.size;
      }
   }
   if (!ret) {
      off_t phys;
      size_t contig;
      if (!mem_offset(img->vaddr, NOFD, (size_t)req.size, &phys, &contig) &&
          contig >= req.size) {
         img->phys_contig = true;
         img->paddr = (uint64_t)phys;
      }
   }
   if (ret) {
      vgs_log_some("mapping a buffer: %s", strerror(ret));
      vgs_image_destroy(img);
      return ret;
   }
   image_register(img);
   return 0;
}

void
vgs_image_destroy(struct vgs_image *img)
{
   /* (the blitter may still use it) */
   image_unregister(img);
   const bool idle = !img->vk_image || !vgs_image_release_hook || vgs_image_release_hook(img);
   if (!idle)
      vgs_log_some("a buffer's memory is left allocated: the GPU doesn't finish with it");
   if (img->vaddr)
      munmap(img->vaddr, img->map_size);
   if (img->fd >= 0)
      close(img->fd);
   if (img->file >= 0)
      close(img->file);
   if (img->token)
      vgs_blob_put(img->token);
   if (idle && img->vk_memory)
      vk.FreeMemory(vk.device, (VkDeviceMemory)(uintptr_t)img->vk_memory, NULL);
   if (idle && img->vk_image)
      vk.DestroyImage(vk.device, (VkImage)(uintptr_t)img->vk_image, NULL);
   *img = (struct vgs_image){.fd = -1, .file = -1};
}
