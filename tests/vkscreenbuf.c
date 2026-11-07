/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests VK_QNX_external_memory_screen_buffer: makes a QNX Screen buffer
 * (a pixmap's, for Vulkan and the CPU), draws a pattern in it with the CPU,
 * imports it as an image's memory, copies that to a buffer the CPU reads
 * (the GPU sees what the CPU drew) and clears it (the CPU sees what the
 * GPU drew, in the Screen buffer).  Exits 0 and prints "vkscreenbuf: ok"
 * if all of that holds.  Needs Screen running; see vkload.h for the loader
 * (QNX's own finds Venus through Screen).
 */

#include <dlfcn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define VK_NO_PROTOTYPES
#define VK_USE_PLATFORM_SCREEN_QNX
#include <vulkan/vulkan.h>

#define INSTANCE_FUNCS(X) \
   X(vkCreateInstance) \
   X(vkEnumeratePhysicalDevices) \
   X(vkGetPhysicalDeviceQueueFamilyProperties) \
   X(vkGetPhysicalDeviceMemoryProperties) \
   X(vkGetPhysicalDeviceImageFormatProperties2) \
   X(vkCreateDevice) \
   X(vkGetDeviceProcAddr) \
   X(vkDestroyInstance)
#define DEVICE_FUNCS(X) \
   X(vkGetDeviceQueue) \
   X(vkGetScreenBufferPropertiesQNX) \
   X(vkCreateImage) \
   X(vkDestroyImage) \
   X(vkCreateBuffer) \
   X(vkDestroyBuffer) \
   X(vkGetBufferMemoryRequirements) \
   X(vkAllocateMemory) \
   X(vkFreeMemory) \
   X(vkBindImageMemory) \
   X(vkBindBufferMemory) \
   X(vkMapMemory) \
   X(vkCreateCommandPool) \
   X(vkDestroyCommandPool) \
   X(vkAllocateCommandBuffers) \
   X(vkBeginCommandBuffer) \
   X(vkEndCommandBuffer) \
   X(vkCmdPipelineBarrier) \
   X(vkCmdClearColorImage) \
   X(vkCmdCopyImageToBuffer) \
   X(vkQueueSubmit) \
   X(vkQueueWaitIdle) \
   X(vkDestroyDevice)

#include "vkload.h"

#define CHECK(expr)                                                          \
   do {                                                                      \
      VkResult r_ = (expr);                                                  \
      if (r_ != VK_SUCCESS) {                                                \
         fprintf(stderr, "%s:%d: %s: %d\n", __FILE__, __LINE__, #expr, r_);  \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

#define W 64
#define H 32

static uint32_t
pattern(int x, int y)
{
   return 0xff000000u | (uint32_t)(x * 4) << 16 | (uint32_t)(y * 8) << 8 | 0x5a;
}

int
main(void)
{
   /* libscreen, at run time (as the driver has it) */
   void *lib = dlopen("libscreen.so.1", RTLD_NOW);
   if (!lib) {
      fprintf(stderr, "libscreen.so.1: %s\n", dlerror());
      return 1;
   }
#define SCREEN_FN(ret, name, ...)                                             \
   ret (*name)(__VA_ARGS__) = (ret(*)(__VA_ARGS__))dlsym(lib, "screen_" #name); \
   if (!name) {                                                               \
      fprintf(stderr, "no screen_" #name "\n");                               \
      return 1;                                                               \
   }
   SCREEN_FN(int, create_context, screen_context_t *, int);
   SCREEN_FN(int, create_pixmap, screen_pixmap_t *, screen_context_t);
   SCREEN_FN(int, set_pixmap_property_iv, screen_pixmap_t, int, const int *);
   SCREEN_FN(int, create_pixmap_buffer, screen_pixmap_t);
   SCREEN_FN(int, get_pixmap_property_pv, screen_pixmap_t, int, void **);
   SCREEN_FN(int, get_buffer_property_pv, screen_buffer_t, int, void **);
   SCREEN_FN(int, get_buffer_property_iv, screen_buffer_t, int, int *);
#undef SCREEN_FN

   screen_context_t ctx;
   screen_pixmap_t pixmap;
   screen_buffer_t buffer;
   const int format = SCREEN_FORMAT_RGBA8888, size[2] = {W, H};
   const int usage = SCREEN_USAGE_VULKAN | SCREEN_USAGE_READ | SCREEN_USAGE_WRITE;
   if (create_context(&ctx, SCREEN_APPLICATION_CONTEXT) || create_pixmap(&pixmap, ctx) ||
       set_pixmap_property_iv(pixmap, SCREEN_PROPERTY_FORMAT, &format) ||
       set_pixmap_property_iv(pixmap, SCREEN_PROPERTY_USAGE, &usage) ||
       set_pixmap_property_iv(pixmap, SCREEN_PROPERTY_BUFFER_SIZE, size) ||
       create_pixmap_buffer(pixmap) ||
       get_pixmap_property_pv(pixmap, SCREEN_PROPERTY_RENDER_BUFFERS, (void **)&buffer)) {
      fprintf(stderr, "no Screen buffer (is Screen running?)\n");
      return 1;
   }
   uint8_t *ptr = NULL;
   int stride = 0;
   get_buffer_property_pv(buffer, SCREEN_PROPERTY_POINTER, (void **)&ptr);
   get_buffer_property_iv(buffer, SCREEN_PROPERTY_STRIDE, &stride);
   for (int y = 0; y < H; y++)
      for (int x = 0; x < W; x++)
         ((uint32_t *)(ptr + y * stride))[x] = pattern(x, y);

   load_global();
   const VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "vkscreenbuf",
      .apiVersion = VK_API_VERSION_1_1,
   };
   VkInstance instance;
   CHECK(vkCreateInstance(&(VkInstanceCreateInfo){
                             .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                             .pApplicationInfo = &app,
                          },
                          NULL, &instance));
   load_instance(instance);
   VkPhysicalDevice pdev;
   uint32_t count = 1;
   const VkResult r = vkEnumeratePhysicalDevices(instance, &count, &pdev);
   if ((r != VK_SUCCESS && r != VK_INCOMPLETE) || !count) {
      fprintf(stderr, "no physical device\n");
      return 1;
   }

   const char *exts[] = {VK_QNX_EXTERNAL_MEMORY_SCREEN_BUFFER_EXTENSION_NAME,
                         VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME};
   VkPhysicalDeviceExternalMemoryScreenBufferFeaturesQNX features = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_MEMORY_SCREEN_BUFFER_FEATURES_QNX,
      .screenBufferImport = VK_TRUE,
   };
   const float priority = 1.0f;
   VkDevice dev;
   CHECK(vkCreateDevice(pdev,
                        &(VkDeviceCreateInfo){
                           .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
                           .pNext = &features,
                           .queueCreateInfoCount = 1,
                           .pQueueCreateInfos =
                              &(VkDeviceQueueCreateInfo){
                                 .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                                 .queueCount = 1,
                                 .pQueuePriorities = &priority,
                              },
                           .enabledExtensionCount = 2,
                           .ppEnabledExtensionNames = exts,
                        },
                        NULL, &dev));
   load_device(dev);
   VkQueue queue;
   vkGetDeviceQueue(dev, 0, 0, &queue);

   /* The buffer's properties, and an image of it. */
   VkScreenBufferFormatPropertiesQNX format_props = {
      .sType = VK_STRUCTURE_TYPE_SCREEN_BUFFER_FORMAT_PROPERTIES_QNX,
   };
   VkScreenBufferPropertiesQNX props = {
      .sType = VK_STRUCTURE_TYPE_SCREEN_BUFFER_PROPERTIES_QNX,
      .pNext = &format_props,
   };
   CHECK(vkGetScreenBufferPropertiesQNX(dev, buffer, &props));
   printf("screen buffer: %llu bytes, memory types 0x%x, format %d, usage 0x%llx, "
          "features 0x%x\n",
          (unsigned long long)props.allocationSize, props.memoryTypeBits,
          format_props.format, (unsigned long long)format_props.screenUsage,
          format_props.formatFeatures);

   VkPhysicalDeviceExternalImageFormatInfo ext_info = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO,
      .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_SCREEN_BUFFER_BIT_QNX,
   };
   VkExternalImageFormatProperties ext_props = {
      .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES,
   };
   VkImageFormatProperties2 image_props = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2,
      .pNext = &ext_props,
   };
   const VkImageUsageFlags image_usage =
      VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
   CHECK(vkGetPhysicalDeviceImageFormatProperties2(
      pdev,
      &(VkPhysicalDeviceImageFormatInfo2){
         .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
         .pNext = &ext_info,
         .format = format_props.format,
         .type = VK_IMAGE_TYPE_2D,
         .tiling = VK_IMAGE_TILING_OPTIMAL,
         .usage = image_usage,
      },
      &image_props));
   printf("image of it: features 0x%x\n",
          ext_props.externalMemoryProperties.externalMemoryFeatures);

   VkImage image;
   CHECK(vkCreateImage(dev,
                       &(VkImageCreateInfo){
                          .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                          .pNext =
                             &(VkExternalMemoryImageCreateInfo){
                                .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
                                .handleTypes =
                                   VK_EXTERNAL_MEMORY_HANDLE_TYPE_SCREEN_BUFFER_BIT_QNX,
                             },
                          .imageType = VK_IMAGE_TYPE_2D,
                          .format = format_props.format,
                          .extent = {W, H, 1},
                          .mipLevels = 1,
                          .arrayLayers = 1,
                          .samples = VK_SAMPLE_COUNT_1_BIT,
                          .tiling = VK_IMAGE_TILING_OPTIMAL,
                          .usage = image_usage,
                          .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
                       },
                       NULL, &image));
   VkDeviceMemory image_memory;
   CHECK(vkAllocateMemory(
      dev,
      &(VkMemoryAllocateInfo){
         .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
         .pNext =
            &(VkImportScreenBufferInfoQNX){
               .sType = VK_STRUCTURE_TYPE_IMPORT_SCREEN_BUFFER_INFO_QNX,
               .pNext =
                  &(VkMemoryDedicatedAllocateInfo){
                     .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
                     .image = image,
                  },
               .buffer = buffer,
            },
         .allocationSize = props.allocationSize,
         .memoryTypeIndex = (uint32_t)__builtin_ctz(props.memoryTypeBits),
      },
      NULL, &image_memory));
   CHECK(vkBindImageMemory(dev, image, image_memory, 0));

   /* A buffer the CPU reads. */
   VkBuffer readback;
   CHECK(vkCreateBuffer(dev,
                        &(VkBufferCreateInfo){
                           .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
                           .size = W * H * 4,
                           .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                        },
                        NULL, &readback));
   VkMemoryRequirements reqs;
   vkGetBufferMemoryRequirements(dev, readback, &reqs);
   VkPhysicalDeviceMemoryProperties mem_props;
   vkGetPhysicalDeviceMemoryProperties(pdev, &mem_props);
   uint32_t type = 0;
   const VkMemoryPropertyFlags want =
      VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
   while (type < mem_props.memoryTypeCount &&
          !((reqs.memoryTypeBits & (1u << type)) &&
            (mem_props.memoryTypes[type].propertyFlags & want) == want))
      type++;
   if (type == mem_props.memoryTypeCount) {
      fprintf(stderr, "no host-visible memory for the readback\n");
      return 1;
   }
   VkDeviceMemory readback_memory;
   CHECK(vkAllocateMemory(dev,
                          &(VkMemoryAllocateInfo){
                             .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                             .allocationSize = reqs.size,
                             .memoryTypeIndex = type,
                          },
                          NULL, &readback_memory));
   CHECK(vkBindBufferMemory(dev, readback, readback_memory, 0));
   uint32_t *read;
   CHECK(vkMapMemory(dev, readback_memory, 0, VK_WHOLE_SIZE, 0, (void **)&read));

   /* Read it, then clear it. */
   VkCommandPool pool;
   CHECK(vkCreateCommandPool(dev,
                             &(VkCommandPoolCreateInfo){
                                .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                             },
                             NULL, &pool));
   VkCommandBuffer cmd;
   CHECK(vkAllocateCommandBuffers(dev,
                                  &(VkCommandBufferAllocateInfo){
                                     .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                                     .commandPool = pool,
                                     .commandBufferCount = 1,
                                  },
                                  &cmd));
   CHECK(vkBeginCommandBuffer(cmd, &(VkCommandBufferBeginInfo){
                                      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                                   }));
   const VkImageSubresourceRange range = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
   /* (from Screen's: keeping what's in it) */
   VkImageMemoryBarrier barrier = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
      .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
      .newLayout = VK_IMAGE_LAYOUT_GENERAL,
      .srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
      .dstQueueFamilyIndex = 0,
      .image = image,
      .subresourceRange = range,
   };
   vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
                        0, 0, NULL, 0, NULL, 1, &barrier);
   vkCmdCopyImageToBuffer(cmd, image, VK_IMAGE_LAYOUT_GENERAL, readback, 1,
                          &(VkBufferImageCopy){
                             .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
                             .imageExtent = {W, H, 1},
                          });
   barrier = (VkImageMemoryBarrier){
      .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
      .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
      .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
      .newLayout = VK_IMAGE_LAYOUT_GENERAL,
      .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
      .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
      .image = image,
      .subresourceRange = range,
   };
   vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0,
                        0, NULL, 0, NULL, 1, &barrier);
   const VkClearColorValue red = {.float32 = {1.0f, 0.0f, 0.0f, 1.0f}};
   vkCmdClearColorImage(cmd, image, VK_IMAGE_LAYOUT_GENERAL, &red, 1, &range);
   /* (to Screen's: the CPU reads it) */
   barrier = (VkImageMemoryBarrier){
      .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
      .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
      .newLayout = VK_IMAGE_LAYOUT_GENERAL,
      .srcQueueFamilyIndex = 0,
      .dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
      .image = image,
      .subresourceRange = range,
   };
   vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT,
                        VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 1, &barrier);
   CHECK(vkEndCommandBuffer(cmd));
   CHECK(vkQueueSubmit(queue, 1,
                       &(VkSubmitInfo){
                          .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
                          .commandBufferCount = 1,
                          .pCommandBuffers = &cmd,
                       },
                       VK_NULL_HANDLE));
   CHECK(vkQueueWaitIdle(queue));

   int failures = 0;
   const int points[][2] = {{0, 0}, {W - 1, H - 1}, {13, 7}, {40, 20}};
   for (unsigned i = 0; i < sizeof(points) / sizeof(points[0]); i++) {
      const int x = points[i][0], y = points[i][1];
      if (read[y * W + x] != pattern(x, y)) {
         printf("  the GPU read (%d,%d) as %08x, not %08x\n", x, y, read[y * W + x],
                pattern(x, y));
         failures++;
      }
      const uint32_t cpu = ((uint32_t *)(ptr + y * stride))[x];
      if (cpu != 0xffff0000u) {
         printf("  the CPU reads the GPU's (%d,%d) as %08x, not ffff0000\n", x, y, cpu);
         failures++;
      }
   }
   vkDestroyImage(dev, image, NULL);
   vkFreeMemory(dev, image_memory, NULL);
   vkDestroyBuffer(dev, readback, NULL);
   vkFreeMemory(dev, readback_memory, NULL);
   vkDestroyCommandPool(dev, pool, NULL);
   vkDestroyDevice(dev, NULL);
   vkDestroyInstance(instance, NULL);
   printf("vkscreenbuf: %s\n", failures ? "FAILED" : "ok");
   return failures ? 1 : 0;
}
