/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Screen's blitter for devg-virtgpu (blit-config = virtgpu, and the
 * framebuffer class's usage = virtgpu), in screen-virtgpu.so with the
 * allocator: composition on the host's GPU, through the Vulkan (Venus)
 * device the allocator makes Screen's buffers with.
 *
 * A blit or fill is a quad drawn into the destination buffer (dynamic
 * rendering), sampling the source with each of Screen's transparency
 * modes, scaling, rotation, flips and global alpha (shaders/blit.*).
 * Screen queues them and asks for them to be flushed (submitted) and
 * finished (waited for); a batch acquires each buffer it uses from the
 * foreign queue (their clients' devices and the display) and releases it
 * there at its end.  Buffers that aren't ours (another allocator's, or
 * memory clients attached) go to Screen's CPU blitter, screen-sw.so,
 * after what's queued here.
 */

#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <screen/blit.h>
#include <screen/screen.h>

#include "virtgpu_screen.h"

#include "blit.frag.spv.h"
#include "blit.vert.spv.h"

#define EXPORT __attribute__((visibility("default")))
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))

/* (blit.frag) */
enum {
   FLAG_FILL = 1,
   FLAG_OPAQUE = 2,
   FLAG_PREMULT = 4,
   FLAG_BLEND = 8,
   FLAG_TEST = 16,
   FLAG_TEST_REVERSED = 32,
   FLAG_COLOR_KEY = 64,
};

struct push {
   float dst[4];
   float uv[8];
   float color[4];
   float alpha;
   uint32_t flags;
};

/* How a pipeline writes. */
enum kind {
   KIND_COPY,      /* replaces */
   KIND_BLEND,     /* premultiplied source over */
   KIND_ALPHA_ONE, /* only alpha, replaced (by 1: SOURCE_OVER_OPAQUE) */
   KIND_COUNT,
};

/* ----- what's shared: the device and its pipelines ---------------------- */

static struct {
   pthread_once_t once;
   bool ok;
   struct vgs_vk vk;
   VkQueue queue;
   pthread_mutex_t queue_lock;
#define VK_FN(name) PFN_vk##name name
   VK_FN(GetDeviceQueue);
   VK_FN(CreateCommandPool);
   VK_FN(DestroyCommandPool);
   VK_FN(AllocateCommandBuffers);
   VK_FN(BeginCommandBuffer);
   VK_FN(EndCommandBuffer);
   VK_FN(ResetCommandBuffer);
   VK_FN(CreateFence);
   VK_FN(DestroyFence);
   VK_FN(WaitForFences);
   VK_FN(ResetFences);
   VK_FN(QueueSubmit);
   VK_FN(CreateImageView);
   VK_FN(DestroyImageView);
   VK_FN(CreateImage);
   VK_FN(DestroyImage);
   VK_FN(GetImageMemoryRequirements);
   VK_FN(AllocateMemory);
   VK_FN(FreeMemory);
   VK_FN(BindImageMemory);
   VK_FN(CreateSampler);
   VK_FN(CreateDescriptorSetLayout);
   VK_FN(CreatePipelineLayout);
   VK_FN(CreateDescriptorPool);
   VK_FN(DestroyDescriptorPool);
   VK_FN(AllocateDescriptorSets);
   VK_FN(FreeDescriptorSets);
   VK_FN(UpdateDescriptorSets);
   VK_FN(CreateShaderModule);
   VK_FN(CreateGraphicsPipelines);
   VK_FN(CmdPipelineBarrier);
   VK_FN(CmdBeginRendering);
   VK_FN(CmdEndRendering);
   VK_FN(CmdBindPipeline);
   VK_FN(CmdBindDescriptorSets);
   VK_FN(CmdPushConstants);
   VK_FN(CmdSetViewport);
   VK_FN(CmdSetScissor);
   VK_FN(CmdDraw);
#undef VK_FN
   VkSampler sampler;
   VkDescriptorSetLayout set_layout;
   VkPipelineLayout layout;
   VkShaderModule vert, frag;

   /* pipelines, by destination format and kind */
   pthread_mutex_t pipeline_lock;
   struct {
      VkFormat format;
      VkPipeline pipelines[KIND_COUNT];
   } formats[8];
   unsigned format_count;

   /* screen-sw.so, for what isn't ours */
   win_blit_module_t sw;
   bool have_sw;

   /* every handle (for vgs_image_release_hook) */
   pthread_mutex_t handles_lock;
   struct handle *handles;
} g = {
   .once = PTHREAD_ONCE_INIT,
   .queue_lock = PTHREAD_MUTEX_INITIALIZER,
   .pipeline_lock = PTHREAD_MUTEX_INITIALIZER,
   .handles_lock = PTHREAD_MUTEX_INITIALIZER,
};

/* How long a batch may take the GPU: past it, the GPU hangs, and Screen goes
 * on without the batch.  (Linux resets a GPU that hangs, which ends the batch
 * with an error, in less.)
 */
#define GPU_WAIT_NS 15000000000ull
/* And once it hangs, until a batch is done. */
#define GPU_STUCK_WAIT_NS 20000000ull

#define BATCHES 4
#define MAX_USED 64

struct ctx {
   pthread_mutex_t lock;
   VkCommandPool pool;
   VkDescriptorPool descriptors;
   struct {
      VkCommandBuffer cmd;
      VkFence fence;
      bool pending; /* submitted, not known to be done */
   } batches[BATCHES];
   bool stuck;         /* one took too long, and none was done since */
   unsigned current;   /* the batch being recorded, if recording */
   bool recording;
   uint64_t serial;    /* of the batch being recorded */
   struct handle *rendering; /* the destination drawn to now, or NULL */
   struct handle *used[MAX_USED]; /* in the batch: released at its end */
   unsigned used_count;

   /* fills sample nothing, but a set must be bound: a 1x1 image's */
   VkImage dummy;
   VkDeviceMemory dummy_memory;
   VkImageView dummy_view;
   VkDescriptorSet dummy_set;

   win_blit_ctx_t sw;
};

struct handle {
   struct handle *next; /* in g.handles */
   struct ctx *ctx;
   win_image_t *img;
   const struct vgs_image *vgs; /* ours, or NULL (then on the CPU only) */
   VkImage image;
   VkImageView view;
   VkDescriptorSet set;
   VkFormat format;
   uint32_t width, height;
   bool has_alpha;
   uint64_t serial;   /* the batch that acquired it */
   bool written;      /* by the batch, since it was last sampled */
   win_handle_t sw;   /* screen-sw.so's, or NULL */
};

static bool
format_has_alpha(int format)
{
   switch (format) {
   case SCREEN_FORMAT_RGBA4444:
   case SCREEN_FORMAT_RGBA5551:
   case SCREEN_FORMAT_RGBA8888:
   case SCREEN_FORMAT_BGRA8888:
   case SCREEN_FORMAT_RGBA1010102:
   case SCREEN_FORMAT_BGRA1010102:
      return true;
   default:
      return false;
   }
}

static void
load_sw(void)
{
   void *lib = dlopen("screen-sw.so", RTLD_NOW | RTLD_LOCAL);
   void (*getfuncs)(win_blit_module_t *) =
      lib ? (void (*)(win_blit_module_t *))dlsym(lib, "win_blit_module_getfuncs") : NULL;
   if (!getfuncs) {
      vgs_log("blitter: no screen-sw.so (%s): buffers that aren't ours can't be blitted",
              lib ? "no win_blit_module_getfuncs" : dlerror());
      return;
   }
   g.sw.name = "sw";
   g.sw.handle = lib;
   getfuncs(&g.sw);
   g.have_sw = g.sw.funcs.ctx_init && g.sw.funcs.alloc && g.sw.funcs.blit;
}

static void
init_once(void)
{
   if (!vgs_vk_get(&g.vk) || !g.vk.dynamic_rendering) {
      vgs_log("blitter: no Vulkan device%s", g.vk.device ? " with dynamic rendering" : "");
      return;
   }
   const VkDevice dev = g.vk.device;
#define LOAD(name)                                                             \
   g.name = (PFN_vk##name)g.vk.get_device_proc_addr(dev, "vk" #name);         \
   if (!g.name) {                                                             \
      vgs_log("blitter: no vk" #name);                                        \
      return;                                                                 \
   }
   LOAD(GetDeviceQueue);
   LOAD(CreateCommandPool);
   LOAD(DestroyCommandPool);
   LOAD(AllocateCommandBuffers);
   LOAD(BeginCommandBuffer);
   LOAD(EndCommandBuffer);
   LOAD(ResetCommandBuffer);
   LOAD(CreateFence);
   LOAD(DestroyFence);
   LOAD(WaitForFences);
   LOAD(ResetFences);
   LOAD(QueueSubmit);
   LOAD(CreateImageView);
   LOAD(DestroyImageView);
   LOAD(CreateImage);
   LOAD(DestroyImage);
   LOAD(GetImageMemoryRequirements);
   LOAD(AllocateMemory);
   LOAD(FreeMemory);
   LOAD(BindImageMemory);
   LOAD(CreateSampler);
   LOAD(CreateDescriptorSetLayout);
   LOAD(CreatePipelineLayout);
   LOAD(CreateDescriptorPool);
   LOAD(DestroyDescriptorPool);
   LOAD(AllocateDescriptorSets);
   LOAD(FreeDescriptorSets);
   LOAD(UpdateDescriptorSets);
   LOAD(CreateShaderModule);
   LOAD(CreateGraphicsPipelines);
   LOAD(CmdPipelineBarrier);
   LOAD(CmdBeginRendering);
   LOAD(CmdEndRendering);
   LOAD(CmdBindPipeline);
   LOAD(CmdBindDescriptorSets);
   LOAD(CmdPushConstants);
   LOAD(CmdSetViewport);
   LOAD(CmdSetScissor);
   LOAD(CmdDraw);
#undef LOAD
   g.GetDeviceQueue(dev, g.vk.queue_family, 0, &g.queue);

   const VkSamplerCreateInfo sampler = {
      .sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
      .magFilter = VK_FILTER_LINEAR,
      .minFilter = VK_FILTER_LINEAR,
      .mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
      .addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
      .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
      .addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
   };
   const VkDescriptorSetLayoutBinding binding = {
      .binding = 0,
      .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
      .descriptorCount = 1,
      .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT,
   };
   const VkDescriptorSetLayoutCreateInfo set_layout = {
      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
      .bindingCount = 1,
      .pBindings = &binding,
   };
   const VkPushConstantRange range = {
      .stageFlags = VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
      .size = sizeof(struct push),
   };
   if (g.CreateSampler(dev, &sampler, NULL, &g.sampler) ||
       g.CreateDescriptorSetLayout(dev, &set_layout, NULL, &g.set_layout) ||
       g.CreatePipelineLayout(dev,
                              &(VkPipelineLayoutCreateInfo){
                                 .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                                 .setLayoutCount = 1,
                                 .pSetLayouts = &g.set_layout,
                                 .pushConstantRangeCount = 1,
                                 .pPushConstantRanges = &range,
                              },
                              NULL, &g.layout) ||
       g.CreateShaderModule(dev,
                            &(VkShaderModuleCreateInfo){
                               .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                               .codeSize = sizeof(blit_vert_spv),
                               .pCode = blit_vert_spv,
                            },
                            NULL, &g.vert) ||
       g.CreateShaderModule(dev,
                            &(VkShaderModuleCreateInfo){
                               .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                               .codeSize = sizeof(blit_frag_spv),
                               .pCode = blit_frag_spv,
                            },
                            NULL, &g.frag)) {
      vgs_log("blitter: Vulkan objects couldn't be made");
      return;
   }
   load_sw();
   g.ok = true;
}

static VkPipeline
make_pipeline(VkFormat format, enum kind kind)
{
   const VkPipelineShaderStageCreateInfo stages[] = {
      {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_VERTEX_BIT,
         .module = g.vert,
         .pName = "main",
      },
      {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
         .module = g.frag,
         .pName = "main",
      },
   };
   const VkPipelineColorBlendAttachmentState attachment = {
      .blendEnable = kind == KIND_BLEND,
      .srcColorBlendFactor = VK_BLEND_FACTOR_ONE,
      .dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
      .colorBlendOp = VK_BLEND_OP_ADD,
      .srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
      .dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
      .alphaBlendOp = VK_BLEND_OP_ADD,
      .colorWriteMask = kind == KIND_ALPHA_ONE
                           ? VK_COLOR_COMPONENT_A_BIT
                           : VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
                                VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT,
   };
   const VkDynamicState dynamic[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
   const VkPipelineRenderingCreateInfo rendering = {
      .sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
      .colorAttachmentCount = 1,
      .pColorAttachmentFormats = &format,
   };
   const VkGraphicsPipelineCreateInfo info = {
      .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
      .pNext = &rendering,
      .stageCount = ARRAY_SIZE(stages),
      .pStages = stages,
      .pVertexInputState =
         &(VkPipelineVertexInputStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
         },
      .pInputAssemblyState =
         &(VkPipelineInputAssemblyStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
            .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP,
         },
      .pViewportState =
         &(VkPipelineViewportStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
            .viewportCount = 1,
            .scissorCount = 1,
         },
      .pRasterizationState =
         &(VkPipelineRasterizationStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
            .polygonMode = VK_POLYGON_MODE_FILL,
            .cullMode = VK_CULL_MODE_NONE,
            .lineWidth = 1.0f,
         },
      .pMultisampleState =
         &(VkPipelineMultisampleStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
            .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT,
         },
      .pColorBlendState =
         &(VkPipelineColorBlendStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
            .attachmentCount = 1,
            .pAttachments = &attachment,
         },
      .pDynamicState =
         &(VkPipelineDynamicStateCreateInfo){
            .sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
            .dynamicStateCount = ARRAY_SIZE(dynamic),
            .pDynamicStates = dynamic,
         },
      .layout = g.layout,
   };
   VkPipeline pipeline = VK_NULL_HANDLE;
   if (g.CreateGraphicsPipelines(g.vk.device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline))
      vgs_log("blitter: a pipeline for format %d: failed", format);
   return pipeline;
}

static VkPipeline
pipeline_for(VkFormat format, enum kind kind)
{
   pthread_mutex_lock(&g.pipeline_lock);
   unsigned i = 0;
   while (i < g.format_count && g.formats[i].format != format)
      i++;
   VkPipeline p = VK_NULL_HANDLE;
   if (i == g.format_count && i < ARRAY_SIZE(g.formats)) {
      g.formats[i].format = format;
      g.format_count++;
   }
   if (i < g.format_count) {
      if (!g.formats[i].pipelines[kind])
         g.formats[i].pipelines[kind] = make_pipeline(format, kind);
      p = g.formats[i].pipelines[kind];
   }
   pthread_mutex_unlock(&g.pipeline_lock);
   return p;
}

/* ----- batches ------------------------------------------------------------ */

static const VkImageSubresourceRange color_range = {
   .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
   .levelCount = 1,
   .layerCount = 1,
};

static void
end_rendering(struct ctx *c)
{
   if (c->rendering) {
      g.CmdEndRendering(c->batches[c->current].cmd);
      c->rendering = NULL;
   }
}

/* Waits for a batch that was submitted; false if it isn't done (its command
 * buffer, and the buffers it uses, are the GPU's still).  Must hold c->lock.
 */
static bool
wait_batch(struct ctx *c, unsigned i)
{
   if (!c->batches[i].pending)
      return true;
   const VkResult r = g.WaitForFences(g.vk.device, 1, &c->batches[i].fence, VK_TRUE,
                                      c->stuck ? GPU_STUCK_WAIT_NS : GPU_WAIT_NS);
   if (r == VK_TIMEOUT && !c->stuck) {
      vgs_log_some("blitter: the GPU hasn't done a batch in %llu s: going on without",
                   GPU_WAIT_NS / 1000000000ull);
      c->stuck = true;
   }
   if (r != VK_SUCCESS && r != VK_TIMEOUT)
      vgs_log_some("blitter: vkWaitForFences: %d", r);
   /* (a lost device runs nothing more) */
   if (r != VK_SUCCESS && r != VK_ERROR_DEVICE_LOST)
      return false;
   c->batches[i].pending = false;
   c->stuck = false;
   return true;
}

/* Starts recording a batch (waiting for the one that used its command
 * buffer last).  Must hold c->lock.
 */
static bool
begin_batch(struct ctx *c)
{
   if (c->recording)
      return true;
   const unsigned next = (c->current + 1) % BATCHES;
   if (!wait_batch(c, next))
      return false;
   c->current = next;
   VkCommandBuffer cmd = c->batches[c->current].cmd;
   g.ResetCommandBuffer(cmd, 0);
   const VkCommandBufferBeginInfo begin = {
      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
   };
   if (g.BeginCommandBuffer(cmd, &begin))
      return false;
   c->recording = true;
   c->serial++;
   c->used_count = 0;
   return true;
}

/* Submits the batch being recorded, releasing what it used to the foreign
 * queue (the display, and the buffers' clients).  Must hold c->lock.
 */
static void
submit_batch(struct ctx *c)
{
   if (!c->recording)
      return;
   end_rendering(c);
   VkCommandBuffer cmd = c->batches[c->current].cmd;
   VkImageMemoryBarrier barriers[MAX_USED];
   for (unsigned i = 0; i < c->used_count; i++) {
      barriers[i] = (VkImageMemoryBarrier){
         .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_SHADER_READ_BIT,
         .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
         .newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
         .srcQueueFamilyIndex = g.vk.queue_family,
         .dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
         .image = c->used[i]->image,
         .subresourceRange = color_range,
      };
      c->used[i]->written = false;
   }
   if (c->used_count)
      g.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_ALL_GRAPHICS_BIT,
                           VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL,
                           c->used_count, barriers);
   c->used_count = 0;
   c->recording = false;
   if (g.EndCommandBuffer(cmd)) {
      vgs_log_some("blitter: a batch couldn't be recorded");
      return;
   }
   VkFence fence = c->batches[c->current].fence;
   g.ResetFences(g.vk.device, 1, &fence);
   const VkSubmitInfo submit = {
      .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
      .commandBufferCount = 1,
      .pCommandBuffers = &cmd,
   };
   pthread_mutex_lock(&g.queue_lock);
   const VkResult r = g.QueueSubmit(g.queue, 1, &submit, fence);
   pthread_mutex_unlock(&g.queue_lock);
   if (r)
      vgs_log_some("blitter: vkQueueSubmit: %d", r);
   else
      c->batches[c->current].pending = true;
}

/* Submits, and waits for everything submitted; false if not all of it is
 * done.  Must hold c->lock.
 */
static bool
finish_locked(struct ctx *c)
{
   submit_batch(c);
   bool done = true;
   for (unsigned i = 0; i < BATCHES; i++)
      done &= wait_batch(c, i);
   return done;
}

/* Makes h usable by the batch: acquired from the foreign queue the first
 * time, and if it was drawn to since it was last read and is to be read
 * now, its writes made visible.  Must hold c->lock, with a batch begun.
 */
static bool
use(struct ctx *c, struct handle *h, bool read)
{
   VkCommandBuffer cmd = c->batches[c->current].cmd;
   if (h->serial != c->serial) {
      if (c->used_count == MAX_USED) {
         submit_batch(c);
         if (!begin_batch(c))
            return false;
         cmd = c->batches[c->current].cmd;
      }
      end_rendering(c);
      const VkImageMemoryBarrier acquire = {
         .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT |
                          VK_ACCESS_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_SHADER_READ_BIT,
         .oldLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
         .newLayout = VK_IMAGE_LAYOUT_GENERAL,
         .srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
         .dstQueueFamilyIndex = g.vk.queue_family,
         .image = h->image,
         .subresourceRange = color_range,
      };
      g.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                           VK_PIPELINE_STAGE_ALL_GRAPHICS_BIT, 0, 0, NULL, 0, NULL, 1,
                           &acquire);
      h->serial = c->serial;
      h->written = false;
      c->used[c->used_count++] = h;
   } else if (read && h->written) {
      end_rendering(c);
      const VkImageMemoryBarrier barrier = {
         .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
         .dstAccessMask = VK_ACCESS_SHADER_READ_BIT,
         .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
         .newLayout = VK_IMAGE_LAYOUT_GENERAL,
         .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
         .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
         .image = h->image,
         .subresourceRange = color_range,
      };
      g.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                           VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, 0, 0, NULL, 0, NULL, 1,
                           &barrier);
      h->written = false;
   }
   return true;
}

/* Draws one quad into dst (the batch renders to it, from here). */
static int
draw(struct ctx *c, struct handle *src, struct handle *dst, enum kind kind,
     const struct push *push, const VkRect2D *scissor)
{
   const VkPipeline pipeline = pipeline_for(dst->format, kind);
   if (!pipeline)
      return ENOTSUP;
   if (!begin_batch(c) || (src && !use(c, src, true)) || !use(c, dst, false) ||
       (src && src->serial != c->serial && !use(c, src, true))) /* (a new batch) */
      return EIO;
   VkCommandBuffer cmd = c->batches[c->current].cmd;
   if (c->rendering != dst) {
      end_rendering(c);
      const VkRenderingAttachmentInfo attachment = {
         .sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
         .imageView = dst->view,
         .imageLayout = VK_IMAGE_LAYOUT_GENERAL,
         .loadOp = VK_ATTACHMENT_LOAD_OP_LOAD,
         .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
      };
      const VkRenderingInfo rendering = {
         .sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
         .renderArea = {.extent = {dst->width, dst->height}},
         .layerCount = 1,
         .colorAttachmentCount = 1,
         .pColorAttachments = &attachment,
      };
      g.CmdBeginRendering(cmd, &rendering);
      c->rendering = dst;
      const VkViewport viewport = {
         .width = (float)dst->width,
         .height = (float)dst->height,
         .maxDepth = 1.0f,
      };
      g.CmdSetViewport(cmd, 0, 1, &viewport);
   }
   g.CmdSetScissor(cmd, 0, 1, scissor);
   g.CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
   g.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, g.layout, 0, 1,
                           src ? &src->set : &c->dummy_set, 0, NULL);
   g.CmdPushConstants(cmd, g.layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
                      0, sizeof(*push), push);
   g.CmdDraw(cmd, 4, 1, 0, 0);
   dst->written = true;
   return 0;
}

/* The rectangle (x, y, w, h) of dst clipped to it, as a scissor, and as
 * normalized device coordinates; false if nothing is left.
 */
static bool
dst_rect(const struct handle *dst, int64_t x, int64_t y, int64_t w, int64_t h,
         VkRect2D *scissor, float ndc[4])
{
   const int64_t x0 = x < 0 ? 0 : x, y0 = y < 0 ? 0 : y;
   const int64_t x1 = x + w > dst->width ? dst->width : x + w;
   const int64_t y1 = y + h > dst->height ? dst->height : y + h;
   if (x1 <= x0 || y1 <= y0)
      return false;
   *scissor = (VkRect2D){{(int32_t)x0, (int32_t)y0}, {(uint32_t)(x1 - x0), (uint32_t)(y1 - y0)}};
   ndc[0] = 2.0f * x / dst->width - 1.0f;
   ndc[1] = 2.0f * y / dst->height - 1.0f;
   ndc[2] = 2.0f * (x + w) / dst->width - 1.0f;
   ndc[3] = 2.0f * (y + h) / dst->height - 1.0f;
   return true;
}

/* ----- the module --------------------------------------------------------- */

/* Frees a context that nothing uses, or what was made of one. */
static void
free_ctx(struct ctx *c)
{
   const VkDevice dev = g.vk.device;
   for (unsigned i = 0; i < BATCHES; i++)
      g.DestroyFence(dev, c->batches[i].fence, NULL);
   g.DestroyCommandPool(dev, c->pool, NULL);
   g.DestroyDescriptorPool(dev, c->descriptors, NULL);
   g.DestroyImageView(dev, c->dummy_view, NULL);
   g.DestroyImage(dev, c->dummy, NULL);
   g.FreeMemory(dev, c->dummy_memory, NULL);
   if (c->sw)
      g.sw.funcs.ctx_fini(c->sw);
   pthread_mutex_destroy(&c->lock);
   free(c);
}

static int
blit_ctx_init(win_blit_ctx_t *out)
{
   pthread_once(&g.once, init_once);
   if (!g.ok)
      return ENODEV;
   struct ctx *c = calloc(1, sizeof(*c));
   if (!c)
      return ENOMEM;
   pthread_mutex_init(&c->lock, NULL);
   const VkDevice dev = g.vk.device;
   const VkDescriptorPoolSize size = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1024};
   VkCommandBuffer cmds[BATCHES];
   VkResult r = g.CreateCommandPool(
      dev,
      &(VkCommandPoolCreateInfo){
         .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
         .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
         .queueFamilyIndex = g.vk.queue_family,
      },
      NULL, &c->pool);
   if (!r)
      r = g.CreateDescriptorPool(
         dev,
         &(VkDescriptorPoolCreateInfo){
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            .flags = VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT,
            .maxSets = size.descriptorCount,
            .poolSizeCount = 1,
            .pPoolSizes = &size,
         },
         NULL, &c->descriptors);
   if (!r)
      r = g.AllocateCommandBuffers(dev,
                                   &(VkCommandBufferAllocateInfo){
                                      .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                                      .commandPool = c->pool,
                                      .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                                      .commandBufferCount = BATCHES,
                                   },
                                   cmds);
   for (unsigned i = 0; !r && i < BATCHES; i++) {
      c->batches[i].cmd = cmds[i];
      r = g.CreateFence(dev, &(VkFenceCreateInfo){.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO},
                        NULL, &c->batches[i].fence);
   }

   /* the dummy image fills bind (never sampled) */
   if (!r)
      r = g.CreateImage(dev,
                        &(VkImageCreateInfo){
                           .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                           .imageType = VK_IMAGE_TYPE_2D,
                           .format = VK_FORMAT_B8G8R8A8_UNORM,
                           .extent = {1, 1, 1},
                           .mipLevels = 1,
                           .arrayLayers = 1,
                           .samples = VK_SAMPLE_COUNT_1_BIT,
                           .tiling = VK_IMAGE_TILING_OPTIMAL,
                           .usage = VK_IMAGE_USAGE_SAMPLED_BIT,
                        },
                        NULL, &c->dummy);
   if (!r) {
      VkMemoryRequirements req;
      g.GetImageMemoryRequirements(dev, c->dummy, &req);
      r = g.AllocateMemory(dev,
                           &(VkMemoryAllocateInfo){
                              .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                              .allocationSize = req.size,
                              .memoryTypeIndex = (uint32_t)__builtin_ctz(req.memoryTypeBits),
                           },
                           NULL, &c->dummy_memory);
      if (!r)
         r = g.BindImageMemory(dev, c->dummy, c->dummy_memory, 0);
   }
   if (!r)
      r = g.CreateImageView(dev,
                            &(VkImageViewCreateInfo){
                               .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                               .image = c->dummy,
                               .viewType = VK_IMAGE_VIEW_TYPE_2D,
                               .format = VK_FORMAT_B8G8R8A8_UNORM,
                               .subresourceRange = color_range,
                            },
                            NULL, &c->dummy_view);
   if (!r)
      r = g.AllocateDescriptorSets(dev,
                                   &(VkDescriptorSetAllocateInfo){
                                      .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                      .descriptorPool = c->descriptors,
                                      .descriptorSetCount = 1,
                                      .pSetLayouts = &g.set_layout,
                                   },
                                   &c->dummy_set);
   if (!r) {
      const VkDescriptorImageInfo image = {g.sampler, c->dummy_view, VK_IMAGE_LAYOUT_GENERAL};
      g.UpdateDescriptorSets(dev, 1,
                             &(VkWriteDescriptorSet){
                                .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                                .dstSet = c->dummy_set,
                                .descriptorCount = 1,
                                .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                                .pImageInfo = &image,
                             },
                             0, NULL);
   }
   if (r) {
      vgs_log_some("blitter: a context couldn't be made: %d", r);
      free_ctx(c);
      return ENOMEM;
   }
   if (g.have_sw && g.sw.funcs.ctx_init(&c->sw))
      c->sw = NULL;
   c->current = BATCHES - 1;
   vgs_gpu_blitter = true;
   vgs_trace("blitter: a context");
   *out = (win_blit_ctx_t)c;
   return 0;
}

static void
blit_ctx_fini(win_blit_ctx_t ctx)
{
   struct ctx *c = (struct ctx *)ctx;
   pthread_mutex_lock(&c->lock);
   const bool done = finish_locked(c);
   pthread_mutex_unlock(&c->lock);
   if (done)
      free_ctx(c);
   else
      vgs_log_some("blitter: a context is left as it is: the GPU doesn't finish with it");
}

/* Stops using a buffer that goes (vgs_image_release_hook); false if the GPU
 * may use it still.
 */
static bool
release_image(const struct vgs_image *img)
{
   bool idle = true;
   pthread_mutex_lock(&g.handles_lock);
   for (struct handle *h = g.handles; h; h = h->next) {
      if (h->vgs != img)
         continue;
      pthread_mutex_lock(&h->ctx->lock);
      if (finish_locked(h->ctx)) {
         g.DestroyImageView(g.vk.device, h->view, NULL);
         g.FreeDescriptorSets(g.vk.device, h->ctx->descriptors, 1, &h->set);
      } else {
         idle = false;
      }
      h->vgs = NULL;
      h->image = VK_NULL_HANDLE;
      h->view = VK_NULL_HANDLE;
      h->set = VK_NULL_HANDLE;
      pthread_mutex_unlock(&h->ctx->lock);
   }
   pthread_mutex_unlock(&g.handles_lock);
   return idle;
}

static win_handle_t
blit_alloc(win_blit_ctx_t ctx, win_image_t *img)
{
   struct ctx *c = (struct ctx *)ctx;
   struct handle *h = calloc(1, sizeof(*h));
   if (!h) {
      errno = ENOMEM;
      return NULL;
   }
   h->ctx = c;
   h->img = img;
   h->width = (uint32_t)img->width;
   h->height = (uint32_t)img->height;
   h->has_alpha = format_has_alpha(img->format);

   /* Ours: drawn on the GPU. */
   const uint64_t token = vgs_image_token(img);
   const struct vgs_image *vgs = token ? vgs_image_find(token) : NULL;
   if (vgs && vgs->vk_image) {
      const VkDevice dev = g.vk.device;
      h->image = (VkImage)(uintptr_t)vgs->vk_image;
      h->format = (VkFormat)vgs->vk_format;
      VkResult r = g.CreateImageView(dev,
                                     &(VkImageViewCreateInfo){
                                        .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                                        .image = h->image,
                                        .viewType = VK_IMAGE_VIEW_TYPE_2D,
                                        .format = h->format,
                                        .subresourceRange = color_range,
                                     },
                                     NULL, &h->view);
      pthread_mutex_lock(&c->lock);
      if (!r)
         r = g.AllocateDescriptorSets(dev,
                                      &(VkDescriptorSetAllocateInfo){
                                         .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                                         .descriptorPool = c->descriptors,
                                         .descriptorSetCount = 1,
                                         .pSetLayouts = &g.set_layout,
                                      },
                                      &h->set);
      pthread_mutex_unlock(&c->lock);
      if (!r) {
         const VkDescriptorImageInfo image = {g.sampler, h->view, VK_IMAGE_LAYOUT_GENERAL};
         g.UpdateDescriptorSets(dev, 1,
                                &(VkWriteDescriptorSet){
                                   .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                                   .dstSet = h->set,
                                   .descriptorCount = 1,
                                   .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                                   .pImageInfo = &image,
                                },
                                0, NULL);
         h->vgs = vgs;
      } else {
         vgs_log_some("blitter: a buffer of %dx%d can't be drawn by the GPU: %d", img->width,
                      img->height, r);
         if (h->view)
            g.DestroyImageView(dev, h->view, NULL);
         h->image = VK_NULL_HANDLE;
         h->view = VK_NULL_HANDLE;
      }
   }
   /* And on the CPU, for what the GPU can't draw (a buffer that isn't ours
    * with one that is): a linear one's mapped, as all of ours are.
    */
   if (c->sw && img->vaddr && (!vgs || !vgs->modifier))
      h->sw = g.sw.funcs.alloc(c->sw, img);
   if (!h->vgs && !h->sw) {
      free(h);
      errno = ENOTSUP;
      return NULL;
   }
   vgs_trace("blitter: %dx%d format %d, %s", img->width, img->height, img->format,
             h->vgs ? "on the GPU" : "on the CPU");

   pthread_mutex_lock(&g.handles_lock);
   h->next = g.handles;
   g.handles = h;
   pthread_mutex_unlock(&g.handles_lock);
   return h;
}

static void
blit_free(win_blit_ctx_t ctx, win_handle_t handle)
{
   struct ctx *c = (struct ctx *)ctx;
   struct handle *h = handle;
   pthread_mutex_lock(&g.handles_lock);
   for (struct handle **p = &g.handles; *p; p = &(*p)->next) {
      if (*p == h) {
         *p = h->next;
         break;
      }
   }
   pthread_mutex_unlock(&g.handles_lock);

   pthread_mutex_lock(&c->lock);
   /* (batches may use it; those that don't end keep its view and set) */
   const bool done = !h->image || finish_locked(c);
   if (done && h->view)
      g.DestroyImageView(g.vk.device, h->view, NULL);
   if (done && h->set)
      g.FreeDescriptorSets(g.vk.device, c->descriptors, 1, &h->set);
   pthread_mutex_unlock(&c->lock);
   if (h->sw)
      g.sw.funcs.free(c->sw, h->sw);
   free(h);
}

/* What the GPU can't do goes to screen-sw.so, after what's queued here. */
static bool
on_cpu(struct handle *a, struct handle *b)
{
   return !a->image || (b && (!b->image || a == b));
}

static int
blit_fill(win_blit_ctx_t ctx, win_handle_t dst_handle, const win_rect_t *rect,
          unsigned int color, unsigned char alpha)
{
   struct ctx *c = (struct ctx *)ctx;
   struct handle *dst = dst_handle;
   pthread_mutex_lock(&c->lock);
   int ret;
   if (on_cpu(dst, NULL)) {
      finish_locked(c);
      ret = dst->sw ? g.sw.funcs.fill(c->sw, dst->sw, rect, color, alpha) : ENOTSUP;
   } else {
      struct push p = {
         .color = {((color >> 16) & 0xff) / 255.0f, ((color >> 8) & 0xff) / 255.0f,
                   (color & 0xff) / 255.0f, (color >> 24) / 255.0f},
         .alpha = alpha / 255.0f,
         .flags = FLAG_FILL | (alpha < 255 ? FLAG_BLEND : 0),
      };
      VkRect2D scissor;
      ret = 0;
      /* (Screen's are of the corners just outside, at the bottom right,
       * whatever blit.h says)
       */
      if (dst_rect(dst, rect->x1, rect->y1, (int64_t)rect->x2 - rect->x1,
                   (int64_t)rect->y2 - rect->y1, &scissor, p.dst))
         ret = draw(c, NULL, dst, alpha < 255 ? KIND_BLEND : KIND_COPY, &p, &scissor);
   }
   vgs_trace("blitter: fill (%d,%d)-(%d,%d) of %ux%u with 0x%08x, alpha %u%s: %d", rect->x1,
             rect->y1, rect->x2, rect->y2, dst->width, dst->height, color, alpha,
             dst->image ? "" : " (CPU)", ret);
   pthread_mutex_unlock(&c->lock);
   return ret;
}

static int
blit_blit(win_blit_ctx_t ctx, win_handle_t src_handle, win_handle_t dst_handle,
          const win_blit_t *a)
{
   struct ctx *c = (struct ctx *)ctx;
   struct handle *src = src_handle, *dst = dst_handle;
   pthread_mutex_lock(&c->lock);
   int ret;
   if (on_cpu(src, dst)) {
      finish_locked(c);
      ret = src->sw && dst->sw ? g.sw.funcs.blit(c->sw, src->sw, dst->sw, a) : ENOTSUP;
      pthread_mutex_unlock(&c->lock);
      return ret;
   }

   /* The source's corners, clockwise from the top left, mirrored and
    * flipped; the destination's corner k shows the source's k - r, for r
    * quarter turns clockwise.
    */
   const float u0 = (float)a->sx / src->width, u1 = (float)(a->sx + a->sw) / src->width;
   const float v0 = (float)a->sy / src->height, v1 = (float)(a->sy + a->sh) / src->height;
   float corners[4][2] = {{u0, v0}, {u1, v0}, {u1, v1}, {u0, v1}};
   float t[2];
#define SWAP(i, j)                                                             \
   (memcpy(t, corners[i], sizeof(t)), memcpy(corners[i], corners[j], sizeof(t)), \
    memcpy(corners[j], t, sizeof(t)))
   if (a->mirror) {
      SWAP(0, 1);
      SWAP(3, 2);
   }
   if (a->flip) {
      SWAP(0, 3);
      SWAP(1, 2);
   }
#undef SWAP
   const int r = ((a->rotation / 90) % 4 + 4) % 4;
   struct push p = {.alpha = a->global_alpha / 255.0f};
   /* (the quad's corners: top left, top right, bottom left, bottom right) */
   static const int quad[4] = {0, 1, 3, 2};
   for (int i = 0; i < 4; i++) {
      const float *uv = corners[(quad[i] - r + 4) % 4];
      p.uv[2 * i] = uv[0];
      p.uv[2 * i + 1] = uv[1];
   }

   bool blend = false, opaque_alpha = false;
   switch (a->transp) {
   case SCREEN_TRANSPARENCY_NONE:
      p.flags |= FLAG_OPAQUE;
      break;
   case SCREEN_TRANSPARENCY_TEST:
      p.flags |= FLAG_TEST;
      break;
   case SCREEN_TRANSPARENCY_REVERSED_TEST:
      p.flags |= FLAG_TEST_REVERSED;
      break;
   case SCREEN_TRANSPARENCY_SOURCE_COLOR:
      p.flags |= FLAG_COLOR_KEY;
      break;
   case SCREEN_TRANSPARENCY_SOURCE_OVER_OPAQUE:
      opaque_alpha = true;
      /* fall through */
   case SCREEN_TRANSPARENCY_SOURCE_OVER:
      blend = true;
      break;
   default: /* SCREEN_TRANSPARENCY_SOURCE */
      break;
   }
   if (!src->has_alpha)
      p.flags |= FLAG_OPAQUE;
   /* An opaque source covers what's under it, unless made transparent. */
   if (p.flags & FLAG_OPAQUE)
      blend = false;
   if (a->global_alpha < 255)
      blend = true;
   if (blend)
      p.flags |= FLAG_BLEND | (a->premult_alpha ? FLAG_PREMULT : 0);

   VkRect2D scissor;
   ret = 0;
   if (dst_rect(dst, a->dx, a->dy, a->dw, a->dh, &scissor, p.dst)) {
      ret = draw(c, src, dst, blend ? KIND_BLEND : KIND_COPY, &p, &scissor);
      if (!ret && opaque_alpha) {
         struct push one = p;
         one.flags = FLAG_FILL;
         one.color[3] = 1.0f;
         ret = draw(c, NULL, dst, KIND_ALPHA_ONE, &one, &scissor);
      }
   }
   vgs_trace("blitter: blit (%d,%d %dx%d) of %ux%u to (%d,%d %dx%d) of %ux%u, transparency %d, "
             "alpha %d, rotation %d, flags 0x%x: %d",
             a->sx, a->sy, a->sw, a->sh, src->width, src->height, a->dx, a->dy, a->dw, a->dh,
             dst->width, dst->height, a->transp, a->global_alpha, a->rotation, p.flags, ret);
   pthread_mutex_unlock(&c->lock);
   return ret;
}

static void
blit_flush(win_blit_ctx_t ctx)
{
   struct ctx *c = (struct ctx *)ctx;
   pthread_mutex_lock(&c->lock);
   submit_batch(c);
   pthread_mutex_unlock(&c->lock);
   if (c->sw && g.sw.funcs.flush)
      g.sw.funcs.flush(c->sw);
}

static void
blit_finish(win_blit_ctx_t ctx)
{
   struct ctx *c = (struct ctx *)ctx;
   pthread_mutex_lock(&c->lock);
   finish_locked(c);
   pthread_mutex_unlock(&c->lock);
   if (c->sw && g.sw.funcs.finish)
      g.sw.funcs.finish(c->sw);
}

EXPORT void
win_blit_module_getfuncs(win_blit_module_t *module)
{
   module->funcs.ctx_init = blit_ctx_init;
   module->funcs.ctx_fini = blit_ctx_fini;
   module->funcs.alloc = blit_alloc;
   module->funcs.free = blit_free;
   module->funcs.fill = blit_fill;
   module->funcs.blit = blit_blit;
   module->funcs.flush = blit_flush;
   module->funcs.finish = blit_finish;
   module->funcs.prefx = NULL;
   vgs_image_release_hook = release_image;
}

/* It needs none of Screen's GPU modules (gpu-dlls). */
EXPORT bool
win_blit_module_requires_gpu(void)
{
   return false;
}
