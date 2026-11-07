/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Shows an animation on the first display through VK_KHR_display, and
 * reports how evenly frames reach it:
 *
 *   vkdisplay [-m] [-s] [-t seconds] [-n images] [-r frames] [-z frames]
 *
 * -m presents with VK_PRESENT_MODE_MAILBOX_KHR instead of FIFO; -s shows it
 * in a QNX Screen window covering the first display instead
 * (VK_QNX_screen_surface: with Screen running, and QNX's own loader, or
 * another that has the extension); -t stops after that long (default: run
 * until killed); -n asks for that many swapchain images (default: the
 * minimum).  -r makes the swapchain again every that many frames, to time
 * that; with -s, -z resizes the window every that many frames, to sizes of
 * all sorts, as a drag of the host's window would.
 *
 * A bar sweeps across the screen by a fixed step per frame and a row of
 * cells counts frames in binary, so tearing, dropped or repeated frames
 * show.  Each second it prints the frame rate and the spread of the
 * intervals at which frames were shown (from VK_KHR_present_wait when the
 * device has it).  When the display's preferred mode changes (resize the
 * host window, or move it to another monitor), it follows: the swapchain
 * reports VK_SUBOPTIMAL_KHR and is made again in the new mode.
 *
 * Exits 0 and prints "vkdisplay: ok" when it stops by -t.  See vkload.h
 * for VKTEST_ICD.
 */

#include <dlfcn.h>
#include <math.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define VK_NO_PROTOTYPES
#define VK_USE_PLATFORM_SCREEN_QNX /* (types only: libscreen is loaded at run time) */
#include <vulkan/vulkan.h>

#define INSTANCE_FUNCS(X) \
   X(vkCreateInstance) \
   X(vkEnumeratePhysicalDevices) \
   X(vkGetPhysicalDeviceProperties) \
   X(vkGetPhysicalDeviceQueueFamilyProperties) \
   X(vkEnumerateDeviceExtensionProperties) \
   X(vkGetPhysicalDeviceDisplayPropertiesKHR) \
   X(vkGetPhysicalDeviceDisplayPlanePropertiesKHR) \
   X(vkGetDisplayPlaneSupportedDisplaysKHR) \
   X(vkGetDisplayModePropertiesKHR) \
   X(vkCreateDisplayPlaneSurfaceKHR) \
   X(vkGetPhysicalDeviceSurfaceSupportKHR) \
   X(vkGetPhysicalDeviceSurfaceCapabilitiesKHR) \
   X(vkGetPhysicalDeviceSurfaceFormatsKHR) \
   X(vkDestroySurfaceKHR) \
   X(vkCreateDevice) \
   X(vkGetDeviceProcAddr) \
   X(vkDestroyInstance)
#define DEVICE_FUNCS(X) \
   X(vkGetDeviceQueue) \
   X(vkCreateSwapchainKHR) \
   X(vkGetSwapchainImagesKHR) \
   X(vkAcquireNextImageKHR) \
   X(vkQueuePresentKHR) \
   X(vkDestroySwapchainKHR) \
   X(vkCreateImageView) \
   X(vkDestroyImageView) \
   X(vkCreateRenderPass) \
   X(vkDestroyRenderPass) \
   X(vkCreateFramebuffer) \
   X(vkDestroyFramebuffer) \
   X(vkCreateCommandPool) \
   X(vkDestroyCommandPool) \
   X(vkAllocateCommandBuffers) \
   X(vkResetCommandBuffer) \
   X(vkBeginCommandBuffer) \
   X(vkCmdBeginRenderPass) \
   X(vkCmdClearAttachments) \
   X(vkCmdEndRenderPass) \
   X(vkEndCommandBuffer) \
   X(vkCreateSemaphore) \
   X(vkDestroySemaphore) \
   X(vkCreateFence) \
   X(vkDestroyFence) \
   X(vkWaitForFences) \
   X(vkResetFences) \
   X(vkQueueSubmit) \
   X(vkDeviceWaitIdle) \
   X(vkDestroyDevice)

#include "vkload.h"

static PFN_vkWaitForPresentKHR wait_for_present;

#define CHECK(expr)                                                          \
   do {                                                                      \
      VkResult r_ = (expr);                                                  \
      if (r_ != VK_SUCCESS) {                                                \
         fprintf(stderr, "%s:%d: %s: %d\n", __FILE__, __LINE__, #expr, r_);  \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

#define FRAMES_IN_FLIGHT 2
#define MAX_IMAGES 8

static uint64_t
now_ns(void)
{
   struct timespec ts;
   clock_gettime(CLOCK_MONOTONIC, &ts);
   return (uint64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

struct ctx {
   VkInstance instance;
   VkPhysicalDevice pdev;
   VkDevice dev;
   VkQueue queue;
   uint32_t family;
   bool present_wait;
   VkPresentModeKHR present_mode;
   uint32_t want_images;
   bool quiet; /* about swapchains */

   /* -s */
   bool screen;
   screen_context_t screen_ctx;
   screen_window_t screen_win;
   VkExtent2D screen_size;

   VkCommandPool pool;
   VkCommandBuffer cmd[FRAMES_IN_FLIGHT];
   VkFence fence[FRAMES_IN_FLIGHT];
   VkSemaphore acquired[FRAMES_IN_FLIGHT];

   /* per swapchain */
   VkSurfaceKHR surface;
   VkSwapchainKHR swapchain;
   VkExtent2D extent;
   uint32_t refresh_mhz;
   VkFormat format;
   VkRenderPass pass;
   uint32_t image_count;
   VkImageView views[MAX_IMAGES];
   VkFramebuffer fbs[MAX_IMAGES];
   VkSemaphore rendered[MAX_IMAGES];
};

static bool
has_extension(VkPhysicalDevice pdev, const char *name)
{
   uint32_t count = 0;
   vkEnumerateDeviceExtensionProperties(pdev, NULL, &count, NULL);
   VkExtensionProperties *props = calloc(count, sizeof(*props));
   vkEnumerateDeviceExtensionProperties(pdev, NULL, &count, props);
   bool found = false;
   for (uint32_t i = 0; i < count && !found; i++)
      found = !strcmp(props[i].extensionName, name);
   free(props);
   return found;
}

/* -z: libscreen's screen_set_window_property_iv */
static int (*screen_set_window_size)(screen_window_t, int, const int *);

/* -s: a window covering the first display, for the swapchains. */

static void
screen_init(struct ctx *c)
{
   void *lib = dlopen("libscreen.so.1", RTLD_NOW);
   if (!lib) {
      fprintf(stderr, "libscreen.so.1: %s\n", dlerror());
      exit(1);
   }
#define SCREEN_FN(ret, name, ...)                                             \
   ret (*name)(__VA_ARGS__) = (ret(*)(__VA_ARGS__))dlsym(lib, "screen_" #name); \
   if (!name) {                                                               \
      fprintf(stderr, "libscreen has no screen_" #name "\n");                  \
      exit(1);                                                                \
   }
   SCREEN_FN(int, create_context, screen_context_t *, int);
   SCREEN_FN(int, get_context_property_iv, screen_context_t, int, int *);
   SCREEN_FN(int, get_context_property_pv, screen_context_t, int, void **);
   SCREEN_FN(int, get_display_property_iv, screen_display_t, int, int *);
   SCREEN_FN(int, create_window, screen_window_t *, screen_context_t);
   SCREEN_FN(int, set_window_property_iv, screen_window_t, int, const int *);
#undef SCREEN_FN
   screen_set_window_size = set_window_property_iv;

   int count = 0;
   screen_display_t displays[8];
   int size[2] = {0, 0};
   if (create_context(&c->screen_ctx, SCREEN_APPLICATION_CONTEXT) ||
       get_context_property_iv(c->screen_ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &count) ||
       count < 1 || count > 8 ||
       get_context_property_pv(c->screen_ctx, SCREEN_PROPERTY_DISPLAYS, (void **)displays) ||
       get_display_property_iv(displays[0], SCREEN_PROPERTY_SIZE, size) ||
       create_window(&c->screen_win, c->screen_ctx) ||
       set_window_property_iv(c->screen_win, SCREEN_PROPERTY_SIZE, size)) {
      fprintf(stderr, "no Screen window\n");
      exit(1);
   }
   c->screen_size = (VkExtent2D){size[0], size[1]};
   printf("screen: a window of %dx%d\n", size[0], size[1]);
}

static void
init(struct ctx *c)
{
   load_global();
   /* (VK_KHR_display either way: its functions are loaded) */
   const char *exts[] = {VK_KHR_SURFACE_EXTENSION_NAME,
                         VK_KHR_DISPLAY_EXTENSION_NAME,
                         VK_QNX_SCREEN_SURFACE_EXTENSION_NAME};
   const VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "vkdisplay",
      .apiVersion = VK_API_VERSION_1_1,
   };
   CHECK(vkCreateInstance(
      &(VkInstanceCreateInfo){
         .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
         .pApplicationInfo = &app,
         .enabledExtensionCount = c->screen ? 3 : 2,
         .ppEnabledExtensionNames = exts,
      },
      NULL, &c->instance));
   load_instance(c->instance);

   uint32_t count = 1;
   VkResult r = vkEnumeratePhysicalDevices(c->instance, &count, &c->pdev);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || !count) {
      fprintf(stderr, "no physical device\n");
      exit(1);
   }
   VkPhysicalDeviceProperties props;
   vkGetPhysicalDeviceProperties(c->pdev, &props);
   printf("device: %s\n", props.deviceName);

   VkQueueFamilyProperties families[16];
   count = 16;
   vkGetPhysicalDeviceQueueFamilyProperties(c->pdev, &count, families);
   c->family = UINT32_MAX;
   for (uint32_t i = 0; i < count && c->family == UINT32_MAX; i++) {
      if (families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT)
         c->family = i;
   }
   if (c->family == UINT32_MAX) {
      fprintf(stderr, "no graphics queue\n");
      exit(1);
   }

   const char *dev_exts[3] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
   uint32_t dev_ext_count = 1;
   c->present_wait = has_extension(c->pdev, VK_KHR_PRESENT_ID_EXTENSION_NAME) &&
                     has_extension(c->pdev, VK_KHR_PRESENT_WAIT_EXTENSION_NAME);
   VkPhysicalDevicePresentWaitFeaturesKHR wait_feats = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_WAIT_FEATURES_KHR,
      .presentWait = VK_TRUE,
   };
   VkPhysicalDevicePresentIdFeaturesKHR id_feats = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_ID_FEATURES_KHR,
      .pNext = &wait_feats,
      .presentId = VK_TRUE,
   };
   if (c->present_wait) {
      dev_exts[dev_ext_count++] = VK_KHR_PRESENT_ID_EXTENSION_NAME;
      dev_exts[dev_ext_count++] = VK_KHR_PRESENT_WAIT_EXTENSION_NAME;
   }

   const float prio = 1.0f;
   CHECK(vkCreateDevice(
      c->pdev,
      &(VkDeviceCreateInfo){
         .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
         .pNext = c->present_wait ? &id_feats : NULL,
         .queueCreateInfoCount = 1,
         .pQueueCreateInfos =
            &(VkDeviceQueueCreateInfo){
               .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
               .queueFamilyIndex = c->family,
               .queueCount = 1,
               .pQueuePriorities = &prio,
            },
         .enabledExtensionCount = dev_ext_count,
         .ppEnabledExtensionNames = dev_exts,
      },
      NULL, &c->dev));
   load_device(c->dev);
   if (c->present_wait) {
      wait_for_present =
         (PFN_vkWaitForPresentKHR)vkGetDeviceProcAddr(c->dev, "vkWaitForPresentKHR");
      c->present_wait = wait_for_present != NULL;
   }
   vkGetDeviceQueue(c->dev, c->family, 0, &c->queue);

   CHECK(vkCreateCommandPool(
      c->dev,
      &(VkCommandPoolCreateInfo){
         .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
         .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
         .queueFamilyIndex = c->family,
      },
      NULL, &c->pool));
   CHECK(vkAllocateCommandBuffers(
      c->dev,
      &(VkCommandBufferAllocateInfo){
         .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
         .commandPool = c->pool,
         .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
         .commandBufferCount = FRAMES_IN_FLIGHT,
      },
      c->cmd));
   for (int i = 0; i < FRAMES_IN_FLIGHT; i++) {
      CHECK(vkCreateFence(c->dev,
                          &(VkFenceCreateInfo){
                             .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                             .flags = VK_FENCE_CREATE_SIGNALED_BIT,
                          },
                          NULL, &c->fence[i]));
      CHECK(vkCreateSemaphore(
         c->dev,
         &(VkSemaphoreCreateInfo){.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO},
         NULL, &c->acquired[i]));
   }
   printf("present wait: %s\n", c->present_wait ? "yes" : "no");
}

/* A surface on the first display, in its preferred mode. */
static void
create_display_surface(struct ctx *c)
{
   VkDisplayPropertiesKHR display;
   uint32_t count = 1;
   VkResult r = vkGetPhysicalDeviceDisplayPropertiesKHR(c->pdev, &count, &display);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || !count) {
      fprintf(stderr, "no display\n");
      exit(1);
   }

   /* The first mode is the preferred one. */
   VkDisplayModePropertiesKHR mode;
   count = 1;
   r = vkGetDisplayModePropertiesKHR(c->pdev, display.display, &count, &mode);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || !count) {
      fprintf(stderr, "no display mode\n");
      exit(1);
   }

   uint32_t plane_count = 0;
   vkGetPhysicalDeviceDisplayPlanePropertiesKHR(c->pdev, &plane_count, NULL);
   uint32_t plane = UINT32_MAX;
   for (uint32_t p = 0; p < plane_count && plane == UINT32_MAX; p++) {
      VkDisplayKHR displays[8];
      uint32_t n = 8;
      vkGetDisplayPlaneSupportedDisplaysKHR(c->pdev, p, &n, displays);
      for (uint32_t i = 0; i < n; i++) {
         if (displays[i] == display.display)
            plane = p;
      }
   }
   if (plane == UINT32_MAX) {
      fprintf(stderr, "no plane for the display\n");
      exit(1);
   }

   c->extent = mode.parameters.visibleRegion;
   c->refresh_mhz = mode.parameters.refreshRate;
   if (!c->quiet)
      printf("display '%s', %ux%u mm: mode %ux%u @ %u.%03u Hz, plane %u\n",
             display.displayName, display.physicalDimensions.width,
             display.physicalDimensions.height, c->extent.width, c->extent.height,
             c->refresh_mhz / 1000, c->refresh_mhz % 1000, plane);
   fflush(stdout);

   CHECK(vkCreateDisplayPlaneSurfaceKHR(
      c->instance,
      &(VkDisplaySurfaceCreateInfoKHR){
         .sType = VK_STRUCTURE_TYPE_DISPLAY_SURFACE_CREATE_INFO_KHR,
         .displayMode = mode.displayMode,
         .planeIndex = plane,
         .transform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
         .alphaMode = VK_DISPLAY_PLANE_ALPHA_OPAQUE_BIT_KHR,
         .globalAlpha = 1.0f,
         .imageExtent = c->extent,
      },
      NULL, &c->surface));
}

/* -s: a surface on the Screen window. */
static void
create_screen_surface(struct ctx *c)
{
   PFN_vkCreateScreenSurfaceQNX create = (PFN_vkCreateScreenSurfaceQNX)
      get_instance_proc_addr(c->instance, "vkCreateScreenSurfaceQNX");
   if (!create) {
      fprintf(stderr, "no vkCreateScreenSurfaceQNX\n");
      exit(1);
   }
   CHECK(create(c->instance,
                &(VkScreenSurfaceCreateInfoQNX){
                   .sType = VK_STRUCTURE_TYPE_SCREEN_SURFACE_CREATE_INFO_QNX,
                   .context = c->screen_ctx,
                   .window = c->screen_win,
                },
                NULL, &c->surface));
   c->extent = c->screen_size;
   c->refresh_mhz = 0;
}

/* Makes a surface and swapchain in the first display's preferred mode (or
 * of the Screen window's size).
 */
static void
create_swapchain(struct ctx *c)
{
   if (c->screen)
      create_screen_surface(c);
   else
      create_display_surface(c);

   uint32_t count;
   VkBool32 supported = VK_FALSE;
   CHECK(vkGetPhysicalDeviceSurfaceSupportKHR(c->pdev, c->family, c->surface,
                                              &supported));
   if (!supported) {
      fprintf(stderr, "the queue cannot present to the display\n");
      exit(1);
   }

   VkSurfaceCapabilitiesKHR caps;
   CHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(c->pdev, c->surface, &caps));
   /* A window's size is the surface's (as a window manager makes it). */
   if (c->screen && caps.currentExtent.width != UINT32_MAX) {
      c->extent = caps.currentExtent;
      if (!c->quiet)
         printf("screen: the window is %ux%u\n", c->extent.width, c->extent.height);
   }
   VkSurfaceFormatKHR formats[16];
   count = 16;
   CHECK(vkGetPhysicalDeviceSurfaceFormatsKHR(c->pdev, c->surface, &count, formats));
   /* the first sRGB one: the driver lists the best first */
   c->format = formats[0].format;
   for (uint32_t i = count; i-- > 0;) {
      if (formats[i].format == VK_FORMAT_B8G8R8A8_SRGB ||
          formats[i].format == VK_FORMAT_R8G8B8A8_SRGB)
         c->format = formats[i].format;
   }

   uint32_t images = c->want_images ? c->want_images : caps.minImageCount;
   if (images < caps.minImageCount)
      images = caps.minImageCount;
   if (caps.maxImageCount && images > caps.maxImageCount)
      images = caps.maxImageCount;
   if (images > MAX_IMAGES)
      images = MAX_IMAGES;

   CHECK(vkCreateSwapchainKHR(
      c->dev,
      &(VkSwapchainCreateInfoKHR){
         .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
         .surface = c->surface,
         .minImageCount = images,
         .imageFormat = c->format,
         .imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
         .imageExtent = c->extent,
         .imageArrayLayers = 1,
         .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
         .imageSharingMode = VK_SHARING_MODE_EXCLUSIVE,
         .preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
         .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
         .presentMode = c->present_mode,
         .clipped = VK_TRUE,
      },
      NULL, &c->swapchain));

   c->image_count = MAX_IMAGES;
   VkImage imgs[MAX_IMAGES];
   CHECK(vkGetSwapchainImagesKHR(c->dev, c->swapchain, &c->image_count, imgs));
   if (!c->quiet)
      printf("swapchain: %u images, %s, format %d\n", c->image_count,
             c->present_mode == VK_PRESENT_MODE_MAILBOX_KHR ? "mailbox" : "fifo",
             c->format);
   fflush(stdout);

   CHECK(vkCreateRenderPass(
      c->dev,
      &(VkRenderPassCreateInfo){
         .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
         .attachmentCount = 1,
         .pAttachments =
            &(VkAttachmentDescription){
               .format = c->format,
               .samples = VK_SAMPLE_COUNT_1_BIT,
               .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
               .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
               .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
               .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
               .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
               .finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            },
         .subpassCount = 1,
         .pSubpasses =
            &(VkSubpassDescription){
               .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
               .colorAttachmentCount = 1,
               .pColorAttachments =
                  &(VkAttachmentReference){
                     .attachment = 0,
                     .layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                  },
            },
         .dependencyCount = 1,
         .pDependencies =
            &(VkSubpassDependency){
               .srcSubpass = VK_SUBPASS_EXTERNAL,
               .dstSubpass = 0,
               .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
               .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
               .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
            },
      },
      NULL, &c->pass));

   for (uint32_t i = 0; i < c->image_count; i++) {
      CHECK(vkCreateImageView(
         c->dev,
         &(VkImageViewCreateInfo){
            .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            .image = imgs[i],
            .viewType = VK_IMAGE_VIEW_TYPE_2D,
            .format = c->format,
            .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1},
         },
         NULL, &c->views[i]));
      CHECK(vkCreateFramebuffer(c->dev,
                                &(VkFramebufferCreateInfo){
                                   .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
                                   .renderPass = c->pass,
                                   .attachmentCount = 1,
                                   .pAttachments = &c->views[i],
                                   .width = c->extent.width,
                                   .height = c->extent.height,
                                   .layers = 1,
                                },
                                NULL, &c->fbs[i]));
      CHECK(vkCreateSemaphore(
         c->dev,
         &(VkSemaphoreCreateInfo){.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO},
         NULL, &c->rendered[i]));
   }
}

static void
destroy_swapchain(struct ctx *c)
{
   /* Only the frames in flight may use it (no need to idle the device);
    * the swapchain waits for its presents itself.
    */
   vkWaitForFences(c->dev, FRAMES_IN_FLIGHT, c->fence, VK_TRUE, UINT64_MAX);
   vkDestroySwapchainKHR(c->dev, c->swapchain, NULL);
   for (uint32_t i = 0; i < c->image_count; i++) {
      vkDestroySemaphore(c->dev, c->rendered[i], NULL);
      vkDestroyFramebuffer(c->dev, c->fbs[i], NULL);
      vkDestroyImageView(c->dev, c->views[i], NULL);
   }
   vkDestroyRenderPass(c->dev, c->pass, NULL);
   vkDestroySurfaceKHR(c->instance, c->surface, NULL);
}

/* Moves to the display's preferred mode now.  The new swapchain comes
 * first, so that the old one's last image stays on the display until the
 * new one replaces it, and the old one goes once the new one has presented,
 * so that its teardown doesn't delay that.
 */
static double create_ms, destroy_ms;
static struct ctx retired;
static bool have_retired;

static void
destroy_retired(void)
{
   if (have_retired) {
      const uint64_t t0 = now_ns();
      destroy_swapchain(&retired);
      destroy_ms += (now_ns() - t0) / 1e6;
      have_retired = false;
   }
}

static void
recreate_swapchain(struct ctx *c)
{
   destroy_retired();
   retired = *c;
   have_retired = true;
   const uint64_t t0 = now_ns();
   create_swapchain(c);
   create_ms += (now_ns() - t0) / 1e6;
}

static void
record(struct ctx *c, VkCommandBuffer cmd, uint32_t image, uint64_t frame)
{
   const uint32_t w = c->extent.width, h = c->extent.height;
   CHECK(vkResetCommandBuffer(cmd, 0));
   CHECK(vkBeginCommandBuffer(
      cmd, &(VkCommandBufferBeginInfo){
              .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
              .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
           }));
   /* The background cycles slowly through hues. */
   const float t = (float)frame / 240.0f;
   const VkClearValue bg = {.color.float32 = {
                               0.10f + 0.08f * sinf(t * 6.2832f),
                               0.10f + 0.08f * sinf(t * 6.2832f + 2.094f),
                               0.15f + 0.08f * sinf(t * 6.2832f + 4.189f),
                               1.0f,
                            }};
   vkCmdBeginRenderPass(cmd,
                        &(VkRenderPassBeginInfo){
                           .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                           .renderPass = c->pass,
                           .framebuffer = c->fbs[image],
                           .renderArea = {.extent = c->extent},
                           .clearValueCount = 1,
                           .pClearValues = &bg,
                        },
                        VK_SUBPASS_CONTENTS_INLINE);

   VkClearAttachment white = {
      .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
      .colorAttachment = 0,
      .clearValue.color.float32 = {1, 1, 1, 1},
   };
   VkClearAttachment orange = white;
   orange.clearValue.color = (VkClearColorValue){.float32 = {1.0f, 0.45f, 0.0f, 1}};

   /* A bar sweeping 8 pixels a frame: tears and uneven steps show. */
   const uint32_t bar_w = w / 32 ? w / 32 : 1;
   const uint32_t span = w > bar_w ? w - bar_w : 1;
   const uint32_t period = 2 * span;
   const uint32_t pos = (uint32_t)((frame * 8) % period);
   const uint32_t x = pos < span ? pos : period - pos;
   VkClearRect bar = {.rect = {{(int32_t)x, 0}, {bar_w, h}}, .layerCount = 1};
   vkCmdClearAttachments(cmd, 1, &white, 1, &bar);

   /* The frame number in binary along the top: every frame differs. */
   const uint32_t cell = w / 40 ? w / 40 : 1;
   VkClearRect cells[16];
   uint32_t n = 0;
   for (uint32_t bit = 0; bit < 16; bit++) {
      if (frame & (1ull << bit)) {
         cells[n++] = (VkClearRect){
            .rect = {{(int32_t)(w - (bit + 1) * cell * 5 / 4), (int32_t)cell / 2},
                     {cell, cell}},
            .layerCount = 1,
         };
      }
   }
   if (n && w > 16 * cell * 5 / 4 && h > 2 * cell)
      vkCmdClearAttachments(cmd, 1, &orange, n, cells);

   vkCmdEndRenderPass(cmd);
   CHECK(vkEndCommandBuffer(cmd));
}

struct stats {
   uint64_t start_ns;
   uint64_t last_ns;
   uint32_t count;
   double sum, sum2, min, max;
};

static void
stats_reset(struct stats *s, uint64_t now)
{
   *s = (struct stats){.start_ns = now, .last_ns = s->last_ns, .min = 1e9};
}

static void
stats_add(struct stats *s, uint64_t now)
{
   if (s->last_ns) {
      const double ms = (now - s->last_ns) / 1e6;
      s->count++;
      s->sum += ms;
      s->sum2 += ms * ms;
      if (ms < s->min)
         s->min = ms;
      if (ms > s->max)
         s->max = ms;
   }
   s->last_ns = now;
}

static void
stats_print(const struct stats *s, uint64_t now, const char *what)
{
   if (!s->count)
      return;
   const double mean = s->sum / s->count;
   const double var = s->sum2 / s->count - mean * mean;
   printf("%s: %.2f fps, interval %.3f ms (min %.3f, max %.3f, sd %.3f)\n", what,
          s->count * 1e9 / (now - s->start_ns), mean, s->min, s->max,
          var > 0 ? sqrt(var) : 0.0);
   fflush(stdout);
}

int
main(int argc, char **argv)
{
   struct ctx c = {.present_mode = VK_PRESENT_MODE_FIFO_KHR};
   double seconds = 0;
   int opt;
   unsigned remake_every = 0, resize_every = 0;
   while ((opt = getopt(argc, argv, "mst:n:r:z:")) != -1) {
      switch (opt) {
      case 'm':
         c.present_mode = VK_PRESENT_MODE_MAILBOX_KHR;
         break;
      case 's':
         c.screen = true;
         break;
      case 't':
         seconds = atof(optarg);
         break;
      case 'r':
         remake_every = atoi(optarg);
         break;
      case 'n':
         c.want_images = atoi(optarg);
         break;
      case 'z':
         resize_every = atoi(optarg);
         break;
      default:
         fprintf(stderr, "usage: %s [-m] [-s] [-t seconds] [-n images] [-r frames] [-z frames]\n",
                 argv[0]);
         return 2;
      }
   }

   if (c.screen)
      screen_init(&c);
   init(&c);
   create_swapchain(&c);

   const uint64_t start = now_ns();
   struct stats second = {0}, total = {0};
   stats_reset(&second, start);
   stats_reset(&total, start);
   uint64_t frame = 0, present_id = 0, recreated = 0;

   for (;;) {
      const uint64_t now = now_ns();
      if (seconds > 0 && now - start >= seconds * 1e9)
         break;

      const uint32_t f = frame % FRAMES_IN_FLIGHT;
      CHECK(vkWaitForFences(c.dev, 1, &c.fence[f], VK_TRUE, UINT64_MAX));

      uint32_t image;
      VkResult r = vkAcquireNextImageKHR(c.dev, c.swapchain, UINT64_MAX,
                                         c.acquired[f], VK_NULL_HANDLE, &image);
      if (r == VK_ERROR_OUT_OF_DATE_KHR) {
         recreate_swapchain(&c);
         recreated++;
         continue;
      }
      if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) {
         fprintf(stderr, "vkAcquireNextImageKHR: %d\n", r);
         return 1;
      }
      bool stale = r == VK_SUBOPTIMAL_KHR;

      CHECK(vkResetFences(c.dev, 1, &c.fence[f]));
      record(&c, c.cmd[f], image, frame);
      const VkPipelineStageFlags stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
      CHECK(vkQueueSubmit(c.queue, 1,
                          &(VkSubmitInfo){
                             .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
                             .waitSemaphoreCount = 1,
                             .pWaitSemaphores = &c.acquired[f],
                             .pWaitDstStageMask = &stage,
                             .commandBufferCount = 1,
                             .pCommandBuffers = &c.cmd[f],
                             .signalSemaphoreCount = 1,
                             .pSignalSemaphores = &c.rendered[image],
                          },
                          c.fence[f]));

      const uint64_t id = ++present_id;
      const VkPresentIdKHR present_ids = {
         .sType = VK_STRUCTURE_TYPE_PRESENT_ID_KHR,
         .swapchainCount = 1,
         .pPresentIds = &id,
      };
      r = vkQueuePresentKHR(c.queue,
                            &(VkPresentInfoKHR){
                               .sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
                               .pNext = c.present_wait ? &present_ids : NULL,
                               .waitSemaphoreCount = 1,
                               .pWaitSemaphores = &c.rendered[image],
                               .swapchainCount = 1,
                               .pSwapchains = &c.swapchain,
                               .pImageIndices = &image,
                            });
      if (r == VK_SUBOPTIMAL_KHR || r == VK_ERROR_OUT_OF_DATE_KHR)
         stale = true;
      else if (r != VK_SUCCESS) {
         fprintf(stderr, "vkQueuePresentKHR: %d\n", r);
         return 1;
      }
      frame++;
      destroy_retired();

      /* When a frame is shown: with present wait, when the previous one
       * has been (so that one stays queued); otherwise, when an image comes
       * free, which FIFO paces the same way.
       */
      if (c.present_wait) {
         if (id > 1 && wait_for_present(c.dev, c.swapchain, id - 1,
                                        1000000000) == VK_SUCCESS) {
            const uint64_t t = now_ns();
            stats_add(&second, t);
            stats_add(&total, t);
         }
      } else {
         const uint64_t t = now_ns();
         stats_add(&second, t);
         stats_add(&total, t);
      }

      const uint64_t t = now_ns();
      if (t - second.start_ns >= 1000000000) {
         stats_print(&second, t, "1s");
         stats_reset(&second, t);
      }

      if (c.screen && resize_every && frame % resize_every == 0) {
         /* odd and even, small and large (as a drag gives) */
         const int size[2] = {
            (int)(c.screen_size.width / 4 + (frame * 7919) % (c.screen_size.width * 3 / 4)),
            (int)(c.screen_size.height / 4 + (frame * 104729) % (c.screen_size.height * 3 / 4)),
         };
         if (screen_set_window_size(c.screen_win, SCREEN_PROPERTY_SIZE, size))
            perror("resizing the window");
      }
      if (remake_every && frame % remake_every == 0) {
         c.quiet = stale = true;
      } else if (stale) {
         printf("display changed: making the swapchain again\n");
      }
      if (stale) {
         recreate_swapchain(&c);
         recreated++;
         /* intervals across the change are not the display's */
         second.last_ns = total.last_ns = 0;
      }
   }

   const uint64_t end = now_ns();
   stats_print(&total, end, "total");
   printf("%llu frames, swapchain made again %llu times\n",
          (unsigned long long)frame, (unsigned long long)recreated);
   if (recreated) {
      printf("making a swapchain: %.2f ms, destroying the old one: %.2f ms\n",
             create_ms / recreated, destroy_ms / recreated);
   }
   destroy_retired();
   destroy_swapchain(&c);
   for (int i = 0; i < FRAMES_IN_FLIGHT; i++) {
      vkDestroySemaphore(c.dev, c.acquired[i], NULL);
      vkDestroyFence(c.dev, c.fence[i], NULL);
   }
   vkDestroyCommandPool(c.dev, c.pool, NULL);
   vkDestroyDevice(c.dev, NULL);
   vkDestroyInstance(c.instance, NULL);
   printf("vkdisplay: ok\n");
   return 0;
}
