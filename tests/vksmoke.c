/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Smoke test of a Vulkan driver without any window system: lists the
 * physical devices, then runs a compute shader on the first one and checks
 * every element it wrote.  Exits 0 and prints "vksmoke: ok" on success.
 *
 * See vkload.h for VKTEST_ICD.
 */

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>

#include "compute.comp.spv.h"

#define INSTANCE_FUNCS(X) \
   X(vkCreateInstance) \
   X(vkEnumeratePhysicalDevices) \
   X(vkGetPhysicalDeviceProperties2) \
   X(vkGetPhysicalDeviceMemoryProperties) \
   X(vkGetPhysicalDeviceQueueFamilyProperties) \
   X(vkCreateDevice) \
   X(vkGetDeviceProcAddr) \
   X(vkDestroyInstance)
#define DEVICE_FUNCS(X) \
   X(vkGetDeviceQueue) \
   X(vkCreateBuffer) \
   X(vkGetBufferMemoryRequirements) \
   X(vkAllocateMemory) \
   X(vkBindBufferMemory) \
   X(vkMapMemory) \
   X(vkCreateShaderModule) \
   X(vkCreateDescriptorSetLayout) \
   X(vkCreatePipelineLayout) \
   X(vkCreateComputePipelines) \
   X(vkCreateDescriptorPool) \
   X(vkAllocateDescriptorSets) \
   X(vkUpdateDescriptorSets) \
   X(vkCreateCommandPool) \
   X(vkAllocateCommandBuffers) \
   X(vkBeginCommandBuffer) \
   X(vkCmdBindPipeline) \
   X(vkCmdBindDescriptorSets) \
   X(vkCmdPushConstants) \
   X(vkCmdDispatch) \
   X(vkCmdPipelineBarrier) \
   X(vkEndCommandBuffer) \
   X(vkCreateFence) \
   X(vkQueueSubmit) \
   X(vkWaitForFences) \
   X(vkDestroyFence) \
   X(vkDestroyCommandPool) \
   X(vkDestroyDescriptorPool) \
   X(vkDestroyPipeline) \
   X(vkDestroyPipelineLayout) \
   X(vkDestroyDescriptorSetLayout) \
   X(vkDestroyShaderModule) \
   X(vkUnmapMemory) \
   X(vkFreeMemory) \
   X(vkDestroyBuffer) \
   X(vkDestroyDevice)

#include "vkload.h"

#define N (1u << 20)
#define SEED 0x5eed1234u

#define CHECK(expr)                                                          \
   do {                                                                      \
      VkResult r_ = (expr);                                                  \
      if (r_ != VK_SUCCESS) {                                                \
         fprintf(stderr, "vksmoke: %s failed: %d\n", #expr, r_);             \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

static double
now_ms(void)
{
   struct timespec ts;
   clock_gettime(CLOCK_MONOTONIC, &ts);
   return ts.tv_sec * 1e3 + ts.tv_nsec / 1e6;
}

static void
print_device(VkPhysicalDevice pdev)
{
   VkPhysicalDeviceDriverProperties driver = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES,
   };
   VkPhysicalDeviceProperties2 props = {
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
      .pNext = &driver,
   };
   vkGetPhysicalDeviceProperties2(pdev, &props);

   const uint32_t v = props.properties.apiVersion;
   printf("device: %s\n", props.properties.deviceName);
   printf("  api %u.%u.%u, vendor 0x%04x, device 0x%04x, type %d\n",
          VK_API_VERSION_MAJOR(v), VK_API_VERSION_MINOR(v),
          VK_API_VERSION_PATCH(v), props.properties.vendorID,
          props.properties.deviceID, props.properties.deviceType);
   printf("  driver: %s (%s)\n", driver.driverName, driver.driverInfo);

   VkPhysicalDeviceMemoryProperties mem;
   vkGetPhysicalDeviceMemoryProperties(pdev, &mem);
   for (uint32_t i = 0; i < mem.memoryHeapCount; i++) {
      printf("  heap %u: %" PRIu64 " MiB%s\n", i,
             mem.memoryHeaps[i].size >> 20,
             mem.memoryHeaps[i].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT
                ? " device-local"
                : "");
   }
   for (uint32_t i = 0; i < mem.memoryTypeCount; i++) {
      const VkMemoryPropertyFlags f = mem.memoryTypes[i].propertyFlags;
      printf("  type %u: heap %u%s%s%s%s\n", i, mem.memoryTypes[i].heapIndex,
             f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT ? " device-local" : "",
             f & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT ? " host-visible" : "",
             f & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT ? " coherent" : "",
             f & VK_MEMORY_PROPERTY_HOST_CACHED_BIT ? " cached" : "");
   }
}

static uint32_t
find_memory_type(VkPhysicalDevice pdev, uint32_t type_bits,
                 VkMemoryPropertyFlags want)
{
   VkPhysicalDeviceMemoryProperties mem;
   vkGetPhysicalDeviceMemoryProperties(pdev, &mem);
   for (uint32_t i = 0; i < mem.memoryTypeCount; i++) {
      if ((type_bits & (1u << i)) &&
          (mem.memoryTypes[i].propertyFlags & want) == want)
         return i;
   }
   fprintf(stderr, "vksmoke: no memory type with flags 0x%x\n", want);
   exit(1);
}

int
main(void)
{
   const VkApplicationInfo app = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "vksmoke",
      .apiVersion = VK_API_VERSION_1_1,
   };
   const VkInstanceCreateInfo instance_info = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &app,
   };
   load_global();
   VkInstance instance;
   CHECK(vkCreateInstance(&instance_info, NULL, &instance));
   load_instance(instance);

   uint32_t count = 0;
   CHECK(vkEnumeratePhysicalDevices(instance, &count, NULL));
   if (!count) {
      fprintf(stderr, "vksmoke: no physical devices\n");
      return 1;
   }
   VkPhysicalDevice pdevs[8];
   if (count > 8)
      count = 8;
   CHECK(vkEnumeratePhysicalDevices(instance, &count, pdevs));
   for (uint32_t i = 0; i < count; i++)
      print_device(pdevs[i]);
   VkPhysicalDevice pdev = pdevs[0];

   uint32_t family_count = 0;
   vkGetPhysicalDeviceQueueFamilyProperties(pdev, &family_count, NULL);
   VkQueueFamilyProperties families[16];
   if (family_count > 16)
      family_count = 16;
   vkGetPhysicalDeviceQueueFamilyProperties(pdev, &family_count, families);
   uint32_t family = UINT32_MAX;
   for (uint32_t i = 0; i < family_count; i++) {
      if (families[i].queueFlags & VK_QUEUE_COMPUTE_BIT) {
         family = i;
         break;
      }
   }
   if (family == UINT32_MAX) {
      fprintf(stderr, "vksmoke: no compute queue\n");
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
   VkDevice dev;
   CHECK(vkCreateDevice(pdev, &device_info, NULL, &dev));
   load_device(dev);
   VkQueue queue;
   vkGetDeviceQueue(dev, family, 0, &queue);

   const VkBufferCreateInfo buffer_info = {
      .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = N * sizeof(uint32_t),
      .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
   };
   VkBuffer buffer;
   CHECK(vkCreateBuffer(dev, &buffer_info, NULL, &buffer));
   VkMemoryRequirements reqs;
   vkGetBufferMemoryRequirements(dev, buffer, &reqs);
   const VkMemoryAllocateInfo alloc_info = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize = reqs.size,
      .memoryTypeIndex = find_memory_type(
         pdev, reqs.memoryTypeBits,
         VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
            VK_MEMORY_PROPERTY_HOST_COHERENT_BIT),
   };
   VkDeviceMemory memory;
   CHECK(vkAllocateMemory(dev, &alloc_info, NULL, &memory));
   CHECK(vkBindBufferMemory(dev, buffer, memory, 0));
   uint32_t *data;
   CHECK(vkMapMemory(dev, memory, 0, VK_WHOLE_SIZE, 0, (void **)&data));
   memset(data, 0xff, N * sizeof(uint32_t));

   const VkShaderModuleCreateInfo shader_info = {
      .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
      .codeSize = sizeof(compute_comp_spv),
      .pCode = compute_comp_spv,
   };
   VkShaderModule shader;
   CHECK(vkCreateShaderModule(dev, &shader_info, NULL, &shader));

   const VkDescriptorSetLayoutBinding binding = {
      .binding = 0,
      .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
      .descriptorCount = 1,
      .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
   };
   const VkDescriptorSetLayoutCreateInfo set_layout_info = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
      .bindingCount = 1,
      .pBindings = &binding,
   };
   VkDescriptorSetLayout set_layout;
   CHECK(vkCreateDescriptorSetLayout(dev, &set_layout_info, NULL,
                                     &set_layout));
   const VkPushConstantRange push_range = {
      .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
      .size = sizeof(uint32_t),
   };
   const VkPipelineLayoutCreateInfo layout_info = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
      .setLayoutCount = 1,
      .pSetLayouts = &set_layout,
      .pushConstantRangeCount = 1,
      .pPushConstantRanges = &push_range,
   };
   VkPipelineLayout layout;
   CHECK(vkCreatePipelineLayout(dev, &layout_info, NULL, &layout));
   const VkComputePipelineCreateInfo pipeline_info = {
      .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
      .stage = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_COMPUTE_BIT,
         .module = shader,
         .pName = "main",
      },
      .layout = layout,
   };
   VkPipeline pipeline;
   CHECK(vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &pipeline_info,
                                  NULL, &pipeline));

   const VkDescriptorPoolSize pool_size = {
      .type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
      .descriptorCount = 1,
   };
   const VkDescriptorPoolCreateInfo pool_info = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
      .maxSets = 1,
      .poolSizeCount = 1,
      .pPoolSizes = &pool_size,
   };
   VkDescriptorPool pool;
   CHECK(vkCreateDescriptorPool(dev, &pool_info, NULL, &pool));
   const VkDescriptorSetAllocateInfo set_info = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
      .descriptorPool = pool,
      .descriptorSetCount = 1,
      .pSetLayouts = &set_layout,
   };
   VkDescriptorSet set;
   CHECK(vkAllocateDescriptorSets(dev, &set_info, &set));
   const VkDescriptorBufferInfo desc_buffer = {
      .buffer = buffer,
      .range = VK_WHOLE_SIZE,
   };
   const VkWriteDescriptorSet write = {
      .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
      .dstSet = set,
      .descriptorCount = 1,
      .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
      .pBufferInfo = &desc_buffer,
   };
   vkUpdateDescriptorSets(dev, 1, &write, 0, NULL);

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
   vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);
   vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 1,
                           &set, 0, NULL);
   const uint32_t seed = SEED;
   vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_COMPUTE_BIT, 0,
                      sizeof(seed), &seed);
   vkCmdDispatch(cmd, N / 64, 1, 1);
   const VkMemoryBarrier barrier = {
      .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT,
      .dstAccessMask = VK_ACCESS_HOST_READ_BIT,
   };
   vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                        VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &barrier, 0, NULL,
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
   const double t0 = now_ms();
   CHECK(vkQueueSubmit(queue, 1, &submit, fence));
   CHECK(vkWaitForFences(dev, 1, &fence, VK_TRUE, UINT64_MAX));
   const double t1 = now_ms();

   uint32_t bad = 0;
   for (uint32_t i = 0; i < N; i++) {
      const uint32_t want = i * i + SEED;
      if (data[i] != want) {
         if (bad < 5)
            fprintf(stderr, "vksmoke: data[%u] = 0x%08x, want 0x%08x\n", i,
                    data[i], want);
         bad++;
      }
   }
   printf("compute: %u invocations in %.2f ms, %u wrong\n", N, t1 - t0, bad);

   vkDestroyFence(dev, fence, NULL);
   vkDestroyCommandPool(dev, cmd_pool, NULL);
   vkDestroyDescriptorPool(dev, pool, NULL);
   vkDestroyPipeline(dev, pipeline, NULL);
   vkDestroyPipelineLayout(dev, layout, NULL);
   vkDestroyDescriptorSetLayout(dev, set_layout, NULL);
   vkDestroyShaderModule(dev, shader, NULL);
   vkUnmapMemory(dev, memory);
   vkFreeMemory(dev, memory, NULL);
   vkDestroyBuffer(dev, buffer, NULL);
   vkDestroyDevice(dev, NULL);
   vkDestroyInstance(instance, NULL);

   if (bad)
      return 1;
   printf("vksmoke: ok\n");
   return 0;
}
