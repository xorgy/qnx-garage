/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Renders a triangle with red, green, and blue corners into an offscreen
 * image, copies it back, checks it, and writes it as a PPM image:
 *
 *   vktriangle [OUT.ppm]
 *
 * The corners of the image must hold the clear color and the center a
 * blend of the three colors.  Exits 0 and prints "vktriangle: ok" on
 * success.  See vkload.h for VKTEST_ICD.
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>

#include "triangle.frag.spv.h"
#include "triangle.vert.spv.h"

#define INSTANCE_FUNCS(X) \
   X(vkCreateInstance) \
   X(vkEnumeratePhysicalDevices) \
   X(vkGetPhysicalDeviceProperties) \
   X(vkGetPhysicalDeviceMemoryProperties) \
   X(vkGetPhysicalDeviceQueueFamilyProperties) \
   X(vkCreateDevice) \
   X(vkGetDeviceProcAddr) \
   X(vkDestroyInstance)
#define DEVICE_FUNCS(X) \
   X(vkGetDeviceQueue) \
   X(vkCreateImage) \
   X(vkGetImageMemoryRequirements) \
   X(vkBindImageMemory) \
   X(vkCreateImageView) \
   X(vkCreateBuffer) \
   X(vkGetBufferMemoryRequirements) \
   X(vkBindBufferMemory) \
   X(vkAllocateMemory) \
   X(vkMapMemory) \
   X(vkCreateRenderPass) \
   X(vkCreateFramebuffer) \
   X(vkCreateShaderModule) \
   X(vkCreatePipelineLayout) \
   X(vkCreateGraphicsPipelines) \
   X(vkCreateCommandPool) \
   X(vkAllocateCommandBuffers) \
   X(vkBeginCommandBuffer) \
   X(vkCmdBeginRenderPass) \
   X(vkCmdBindPipeline) \
   X(vkCmdDraw) \
   X(vkCmdEndRenderPass) \
   X(vkCmdCopyImageToBuffer) \
   X(vkCmdPipelineBarrier) \
   X(vkEndCommandBuffer) \
   X(vkCreateFence) \
   X(vkQueueSubmit) \
   X(vkWaitForFences) \
   X(vkDeviceWaitIdle) \
   X(vkDestroyFence) \
   X(vkDestroyCommandPool) \
   X(vkDestroyPipeline) \
   X(vkDestroyPipelineLayout) \
   X(vkDestroyShaderModule) \
   X(vkDestroyFramebuffer) \
   X(vkDestroyRenderPass) \
   X(vkDestroyImageView) \
   X(vkDestroyImage) \
   X(vkUnmapMemory) \
   X(vkFreeMemory) \
   X(vkDestroyBuffer) \
   X(vkDestroyDevice)

#include "vkload.h"

#define W 256
#define H 256
#define CLEAR 0.1f
#define CLEAR_U8 26 /* round(0.1 * 255) */

#define CHECK(expr)                                                          \
   do {                                                                      \
      VkResult r_ = (expr);                                                  \
      if (r_ != VK_SUCCESS) {                                                \
         fprintf(stderr, "vktriangle: %s failed: %d\n", #expr, r_);          \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

static VkPhysicalDevice pdev;
static VkDevice dev;

static uint32_t
memory_type(uint32_t bits, VkMemoryPropertyFlags want)
{
   VkPhysicalDeviceMemoryProperties mem;
   vkGetPhysicalDeviceMemoryProperties(pdev, &mem);
   for (uint32_t i = 0; i < mem.memoryTypeCount; i++) {
      if ((bits & (1u << i)) &&
          (mem.memoryTypes[i].propertyFlags & want) == want)
         return i;
   }
   fprintf(stderr, "vktriangle: no memory type with flags 0x%x\n", want);
   exit(1);
}

static VkDeviceMemory
allocate(VkMemoryRequirements reqs, VkMemoryPropertyFlags want)
{
   const VkMemoryAllocateInfo info = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize = reqs.size,
      .memoryTypeIndex = memory_type(reqs.memoryTypeBits, want),
   };
   VkDeviceMemory memory;
   CHECK(vkAllocateMemory(dev, &info, NULL, &memory));
   return memory;
}

static VkShaderModule
shader(const uint32_t *code, size_t size)
{
   const VkShaderModuleCreateInfo info = {
      .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
      .codeSize = size,
      .pCode = code,
   };
   VkShaderModule module;
   CHECK(vkCreateShaderModule(dev, &info, NULL, &module));
   return module;
}

static int
check_pixel(const uint8_t *px, unsigned x, unsigned y, const char *what,
            int ok)
{
   if (!ok) {
      fprintf(stderr, "vktriangle: %s pixel (%u, %u) is %u %u %u %u\n", what,
              x, y, px[0], px[1], px[2], px[3]);
   }
   return ok ? 0 : 1;
}

int
main(int argc, char **argv)
{
   load_global();
   const VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "vktriangle",
      .apiVersion = VK_API_VERSION_1_1,
   };
   const VkInstanceCreateInfo instance_info = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &app,
   };
   VkInstance instance;
   CHECK(vkCreateInstance(&instance_info, NULL, &instance));
   load_instance(instance);

   uint32_t count = 1;
   VkResult result = vkEnumeratePhysicalDevices(instance, &count, &pdev);
   if ((result != VK_SUCCESS && result != VK_INCOMPLETE) || !count) {
      fprintf(stderr, "vktriangle: no physical devices\n");
      return 1;
   }
   VkPhysicalDeviceProperties props;
   vkGetPhysicalDeviceProperties(pdev, &props);
   printf("device: %s\n", props.deviceName);

   VkQueueFamilyProperties families[16];
   uint32_t family_count = 16;
   vkGetPhysicalDeviceQueueFamilyProperties(pdev, &family_count, families);
   uint32_t family = UINT32_MAX;
   for (uint32_t i = 0; i < family_count && family == UINT32_MAX; i++) {
      if (families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT)
         family = i;
   }
   if (family == UINT32_MAX) {
      fprintf(stderr, "vktriangle: no graphics queue\n");
      return 1;
   }

   const float priority = 1.0f;
   const VkDeviceQueueCreateInfo queue_info = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
      .queueFamilyIndex = family,
      .queueCount = 1,
      .pQueuePriorities = &priority,
   };
   const VkDeviceCreateInfo device_info = {
      .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .queueCreateInfoCount = 1,
      .pQueueCreateInfos = &queue_info,
   };
   CHECK(vkCreateDevice(pdev, &device_info, NULL, &dev));
   load_device(dev);
   VkQueue queue;
   vkGetDeviceQueue(dev, family, 0, &queue);

   /* The render target, in device-local memory. */
   const VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
   const VkImageCreateInfo image_info = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType = VK_IMAGE_TYPE_2D,
      .format = format,
      .extent = {W, H, 1},
      .mipLevels = 1,
      .arrayLayers = 1,
      .samples = VK_SAMPLE_COUNT_1_BIT,
      .tiling = VK_IMAGE_TILING_OPTIMAL,
      .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
               VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
   };
   VkImage image;
   CHECK(vkCreateImage(dev, &image_info, NULL, &image));
   VkMemoryRequirements reqs;
   vkGetImageMemoryRequirements(dev, image, &reqs);
   VkDeviceMemory image_memory =
      allocate(reqs, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
   CHECK(vkBindImageMemory(dev, image, image_memory, 0));
   const VkImageViewCreateInfo view_info = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image = image,
      .viewType = VK_IMAGE_VIEW_TYPE_2D,
      .format = format,
      .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1},
   };
   VkImageView view;
   CHECK(vkCreateImageView(dev, &view_info, NULL, &view));

   /* Where the image is copied to, in host-visible memory. */
   const VkBufferCreateInfo buffer_info = {
      .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = W * H * 4,
      .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT,
   };
   VkBuffer buffer;
   CHECK(vkCreateBuffer(dev, &buffer_info, NULL, &buffer));
   vkGetBufferMemoryRequirements(dev, buffer, &reqs);
   VkDeviceMemory buffer_memory =
      allocate(reqs, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                        VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
   CHECK(vkBindBufferMemory(dev, buffer, buffer_memory, 0));
   uint8_t *pixels;
   CHECK(vkMapMemory(dev, buffer_memory, 0, VK_WHOLE_SIZE, 0,
                     (void **)&pixels));
   memset(pixels, 0xa5, W * H * 4);

   const VkAttachmentDescription attachment = {
      .format = format,
      .samples = VK_SAMPLE_COUNT_1_BIT,
      .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
      .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
      .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
      .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
      .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
      .finalLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
   };
   const VkAttachmentReference color_ref = {
      0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
   const VkSubpassDescription subpass = {
      .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
      .colorAttachmentCount = 1,
      .pColorAttachments = &color_ref,
   };
   /* Make the rendering visible to the copy that follows. */
   const VkSubpassDependency dependency = {
      .srcSubpass = 0,
      .dstSubpass = VK_SUBPASS_EXTERNAL,
      .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
      .dstStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
      .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
      .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
   };
   const VkRenderPassCreateInfo pass_info = {
      .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
      .attachmentCount = 1,
      .pAttachments = &attachment,
      .subpassCount = 1,
      .pSubpasses = &subpass,
      .dependencyCount = 1,
      .pDependencies = &dependency,
   };
   VkRenderPass pass;
   CHECK(vkCreateRenderPass(dev, &pass_info, NULL, &pass));
   const VkFramebufferCreateInfo fb_info = {
      .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
      .renderPass = pass,
      .attachmentCount = 1,
      .pAttachments = &view,
      .width = W,
      .height = H,
      .layers = 1,
   };
   VkFramebuffer fb;
   CHECK(vkCreateFramebuffer(dev, &fb_info, NULL, &fb));

   VkShaderModule vs = shader(triangle_vert_spv, sizeof(triangle_vert_spv));
   VkShaderModule fs = shader(triangle_frag_spv, sizeof(triangle_frag_spv));
   const VkPipelineShaderStageCreateInfo stages[2] = {
      {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_VERTEX_BIT,
         .module = vs,
         .pName = "main",
      },
      {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
         .module = fs,
         .pName = "main",
      },
   };
   const VkPipelineVertexInputStateCreateInfo vertex_input = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
   };
   const VkPipelineInputAssemblyStateCreateInfo input_assembly = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
      .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
   };
   const VkViewport viewport = {0, 0, W, H, 0, 1};
   const VkRect2D scissor = {{0, 0}, {W, H}};
   const VkPipelineViewportStateCreateInfo viewport_state = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
      .viewportCount = 1,
      .pViewports = &viewport,
      .scissorCount = 1,
      .pScissors = &scissor,
   };
   const VkPipelineRasterizationStateCreateInfo raster = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
      .polygonMode = VK_POLYGON_MODE_FILL,
      .cullMode = VK_CULL_MODE_NONE,
      .lineWidth = 1.0f,
   };
   const VkPipelineMultisampleStateCreateInfo multisample = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
      .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
   };
   const VkPipelineColorBlendAttachmentState blend_attachment = {
      .colorWriteMask = 0xf,
   };
   const VkPipelineColorBlendStateCreateInfo blend = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
      .attachmentCount = 1,
      .pAttachments = &blend_attachment,
   };
   const VkPipelineLayoutCreateInfo layout_info = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
   };
   VkPipelineLayout layout;
   CHECK(vkCreatePipelineLayout(dev, &layout_info, NULL, &layout));
   const VkGraphicsPipelineCreateInfo pipeline_info = {
      .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
      .stageCount = 2,
      .pStages = stages,
      .pVertexInputState = &vertex_input,
      .pInputAssemblyState = &input_assembly,
      .pViewportState = &viewport_state,
      .pRasterizationState = &raster,
      .pMultisampleState = &multisample,
      .pColorBlendState = &blend,
      .layout = layout,
      .renderPass = pass,
   };
   VkPipeline pipeline;
   CHECK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &pipeline_info,
                                   NULL, &pipeline));

   const VkCommandPoolCreateInfo cmd_pool_info = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .queueFamilyIndex = family,
   };
   VkCommandPool cmd_pool;
   CHECK(vkCreateCommandPool(dev, &cmd_pool_info, NULL, &cmd_pool));
   const VkCommandBufferAllocateInfo cmd_info = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = cmd_pool,
      .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
      .commandBufferCount = 1,
   };
   VkCommandBuffer cmd;
   CHECK(vkAllocateCommandBuffers(dev, &cmd_info, &cmd));

   const VkCommandBufferBeginInfo begin = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
   };
   CHECK(vkBeginCommandBuffer(cmd, &begin));
   const VkClearValue clear = {.color = {{CLEAR, CLEAR, CLEAR, 1.0f}}};
   const VkRenderPassBeginInfo pass_begin = {
      .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
      .renderPass = pass,
      .framebuffer = fb,
      .renderArea = scissor,
      .clearValueCount = 1,
      .pClearValues = &clear,
   };
   vkCmdBeginRenderPass(cmd, &pass_begin, VK_SUBPASS_CONTENTS_INLINE);
   vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
   vkCmdDraw(cmd, 3, 1, 0, 0);
   vkCmdEndRenderPass(cmd);
   const VkBufferImageCopy copy = {
      .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
      .imageExtent = {W, H, 1},
   };
   vkCmdCopyImageToBuffer(cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                          buffer, 1, &copy);
   const VkMemoryBarrier to_host = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
      .dstAccessMask = VK_ACCESS_HOST_READ_BIT,
   };
   vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT,
                        VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &to_host, 0, NULL,
                        0, NULL);
   CHECK(vkEndCommandBuffer(cmd));

   const VkFenceCreateInfo fence_info = {
      .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
   };
   VkFence fence;
   CHECK(vkCreateFence(dev, &fence_info, NULL, &fence));
   const VkSubmitInfo submit = {
      .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
      .commandBufferCount = 1,
      .pCommandBuffers = &cmd,
   };
   struct timespec t0, t1;
   clock_gettime(CLOCK_MONOTONIC, &t0);
   CHECK(vkQueueSubmit(queue, 1, &submit, fence));
   CHECK(vkWaitForFences(dev, 1, &fence, VK_TRUE, UINT64_MAX));
   clock_gettime(CLOCK_MONOTONIC, &t1);
   printf("rendered %ux%u in %.2f ms\n", W, H,
          (t1.tv_sec - t0.tv_sec) * 1e3 + (t1.tv_nsec - t0.tv_nsec) / 1e6);

   /* The corners are outside the triangle; its colors blend in the center
    * so that their channels add up to one (255).
    */
   int bad = 0;
   const unsigned corners[4][2] = {{0, 0}, {W - 1, 0}, {0, H - 1}, {W - 1, H - 1}};
   for (unsigned i = 0; i < 4; i++) {
      const unsigned x = corners[i][0], y = corners[i][1];
      const uint8_t *px = pixels + (y * W + x) * 4;
      bad += check_pixel(px, x, y, "corner",
                         abs(px[0] - CLEAR_U8) <= 1 &&
                            abs(px[1] - CLEAR_U8) <= 1 &&
                            abs(px[2] - CLEAR_U8) <= 1 && px[3] == 255);
   }
   const uint8_t *center = pixels + ((H / 2) * W + W / 2) * 4;
   const int sum = center[0] + center[1] + center[2];
   bad += check_pixel(center, W / 2, H / 2, "center",
                      sum >= 250 && sum <= 260 && center[0] && center[1] &&
                         center[2] && center[3] == 255);

   if (argc > 1) {
      FILE *f = fopen(argv[1], "wb");
      if (!f) {
         perror(argv[1]);
         return 1;
      }
      fprintf(f, "P6\n%u %u\n255\n", W, H);
      for (unsigned i = 0; i < W * H; i++)
         fwrite(pixels + i * 4, 1, 3, f);
      fclose(f);
      printf("wrote %s\n", argv[1]);
   }

   CHECK(vkDeviceWaitIdle(dev));
   vkDestroyFence(dev, fence, NULL);
   vkDestroyCommandPool(dev, cmd_pool, NULL);
   vkDestroyPipeline(dev, pipeline, NULL);
   vkDestroyPipelineLayout(dev, layout, NULL);
   vkDestroyShaderModule(dev, vs, NULL);
   vkDestroyShaderModule(dev, fs, NULL);
   vkDestroyFramebuffer(dev, fb, NULL);
   vkDestroyRenderPass(dev, pass, NULL);
   vkDestroyImageView(dev, view, NULL);
   vkDestroyImage(dev, image, NULL);
   vkFreeMemory(dev, image_memory, NULL);
   vkUnmapMemory(dev, buffer_memory);
   vkFreeMemory(dev, buffer_memory, NULL);
   vkDestroyBuffer(dev, buffer, NULL);
   vkDestroyDevice(dev, NULL);
   vkDestroyInstance(instance, NULL);

   if (bad)
      return 1;
   printf("vktriangle: ok\n");
   return 0;
}
