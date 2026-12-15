/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * libWFDvirtgpu.so: an OpenWF Display driver for Screen on devg-virtgpu's
 * displays (wfd-dlls = libWFDvirtgpu.so in graphics.conf).
 *
 * - A port for each of devg-virtgpu's scanouts, its modes the display's
 *   (the host window's size first, preferred); a pipeline for each port
 *   (virtio-gpu has one plane), which takes sources the size of the mode.
 * - A source is a Screen buffer of screen-virtgpu.so's (or made here,
 *   wfdCreateWFDEGLImagesQNX): a blob the driver imports by its token
 *   once.  Committing flips the bound source onto the scanout and waits
 *   until the host has shown it: the host's presentation of the frame
 *   (where QEMU's display ties flips to it) is the vsync, so Screen draws
 *   in step with the host's display.  Once that commit returns, the
 *   source shown before is out of use.
 * - A display coming or going is a port attach event.  A new size of the
 *   host's window is not: Screen keeps its mode, the flips show the part
 *   of the display the window has room for, and screen-wm fits Screen's
 *   windows to it (docs/screen.md).
 */

#include <devctl.h>
#include <errno.h>
#include <inttypes.h>
#include <unistd.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define WFD_WFDEXT_PROTOTYPES
#include <WF/wfd.h>
#include <WF/wfdext.h>
#include <screen/screen.h>

#include "virtgpu_screen.h"

#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define MAX_PORTS VIRTGPU_QNX_MAX_SCANOUTS
#define MAX_EVENTS 8
#define MAX_PENDING 16

/* Handles: a kind in the top byte, an index + 1 below. */
enum kind { K_DEVICE = 1, K_PORT, K_MODE, K_PIPELINE, K_SOURCE, K_EVENT };
#define HANDLE(kind, index) ((WFDHandle)((kind) << 24 | ((index) + 1)))
#define KIND(h) ((h) >> 24)
#define INDEX(h) ((int)((h) & 0xffffff) - 1)

struct source {
   bool used;
   const win_image_t *img; /* Screen's, until it destroys the source */
   /* what of it flips need: Screen can have destroyed a source bound */
   int width, height, format, stride;
   uint32_t offset;
   uint64_t modifier;
   uint64_t token;
   uint32_t handle; /* the connection's blob */
   unsigned refs;   /* the handle's, and bindings' */
   bool destroyed;
};

struct port {
   bool created;
   struct virtgpu_qnx_display display;
   /* Every mode the port has had, for handles that keep meaning the same
    * mode as the host's list changes (its order with it: the preferred
    * mode is first): a mode handle is an index into known.
    */
   struct virtgpu_qnx_mode known[64];
   int known_count;
   int mode; /* the one set (index into known), -1 until set */
   WFDPowerMode power;
   WFDfloat background[3];
   WFDboolean fill;
   int pipeline; /* bound, -1 for none */
   uint64_t seq; /* of the last flip */
};

struct pipeline {
   bool created;
   int port;      /* bound, -1 for none */
   int pending;   /* the source bound since the last commit, -1 for none */
   bool pending_set;
   WFDTransition transition;
   int current;   /* the source shown, -1 for none */
   WFDint source_rect[4];
   WFDint dest_rect[4];
   WFDint global_alpha;
   WFDbitfield transparency;
};

struct event {
   bool used;
   WFDEventType type;
   WFDint port_id;
   WFDboolean attached;
   /* events not yet taken */
   struct pending_event {
      WFDEventType type;
      WFDint port_id;
      WFDboolean attached;
   } pending[MAX_PENDING];
   unsigned pending_count;
   bool filtered[16]; /* by WFDEventType - WFD_EVENT_INVALID */
};

static struct {
   pthread_mutex_t lock;
   bool created;
   WFDErrorCode error;
   uint32_t generation;
   unsigned count; /* scanouts */
   struct port ports[MAX_PORTS];
   struct pipeline pipelines[MAX_PORTS];
   struct source *sources; /* as many as were in use at once, at most */
   int source_count;
   struct event events[MAX_EVENTS];
} dev = {.lock = PTHREAD_MUTEX_INITIALIZER};

static uint64_t
now_ns(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

static void
set_error(WFDErrorCode e)
{
   if (dev.error == WFD_ERROR_NONE)
      dev.error = e;
}

/* ----- ports and their modes --------------------------------------------- */

/* Reads the displays again; true if they changed.  Must hold the lock. */
static bool
refresh_ports_locked(void)
{
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   if (!info || vgs_display_info(info)) {
      free(info);
      return false;
   }
   const bool changed = info->generation != dev.generation;
   dev.generation = info->generation;
   dev.count = info->count < MAX_PORTS ? info->count : MAX_PORTS;
   for (unsigned i = 0; i < dev.count; i++) {
      struct port *p = &dev.ports[i];
      const bool was = p->display.flags & VIRTGPU_QNX_DISPLAY_ENABLED;
      p->display = info->displays[i];
      if (p->display.mode_count > VIRTGPU_QNX_MAX_MODES)
         p->display.mode_count = VIRTGPU_QNX_MAX_MODES;
      if (changed && was != !!(p->display.flags & VIRTGPU_QNX_DISPLAY_ENABLED)) {
         /* a mode set for what was there doesn't hold now */
         p->mode = -1;
      }
   }
   free(info);
   return changed;
}

static struct port *
get_port(WFDPort h)
{
   const int i = INDEX(h);
   if (KIND(h) != K_PORT || i < 0 || i >= (int)dev.count || !dev.ports[i].created) {
      set_error(WFD_ERROR_BAD_HANDLE);
      return NULL;
   }
   return &dev.ports[i];
}

static bool
port_attached(const struct port *p)
{
   return p->display.flags & VIRTGPU_QNX_DISPLAY_ENABLED;
}

/* A mode's index in known (added if new). */
static int
mode_id(struct port *p, const struct virtgpu_qnx_mode *m)
{
   for (int i = 0; i < p->known_count; i++) {
      if (p->known[i].width == m->width && p->known[i].height == m->height &&
          p->known[i].refresh_mhz == m->refresh_mhz)
         return i;
   }
   if (p->known_count == (int)(sizeof(p->known) / sizeof(p->known[0])))
      p->known_count--; /* (the last goes: 64 modes are plenty) */
   p->known[p->known_count] = *m;
   return p->known_count++;
}

/*
 * The mode Screen is to run in: the largest the display takes (the host's
 * box covering each of its monitors, either way round, which QEMU lists),
 * so that Screen's display — whose size Screen keeps as it starts with —
 * covers the host's window wherever it goes, unscaled; screen-wm sets the
 * display's viewport to the window's part of it.  The preferred mode (the
 * window's size) when there is none larger.
 */
static const struct virtgpu_qnx_mode *
mode_largest(const struct port *p)
{
   const struct virtgpu_qnx_mode *best = NULL;
   for (uint32_t i = 0; i < p->display.mode_count && i < VIRTGPU_QNX_MAX_MODES; i++) {
      const struct virtgpu_qnx_mode *m = &p->display.modes[i];
      if (!best || (m->width >= best->width && m->height >= best->height &&
                    (m->width > best->width || m->height > best->height)))
         best = m;
   }
   return best;
}

static bool
mode_preferred(const struct port *p, const struct virtgpu_qnx_mode *m)
{
   const struct virtgpu_qnx_mode *first = mode_largest(p);
   return first && first->width == m->width && first->height == m->height &&
          first->refresh_mhz == m->refresh_mhz;
}

/* The mode shown: the one set, or the one to run in. */
static const struct virtgpu_qnx_mode *
port_mode(const struct port *p)
{
   if (p->mode >= 0)
      return &p->known[p->mode];
   return mode_largest(p);
}

/* ----- the device -------------------------------------------------------- */

WFD_API_CALL WFDint WFD_APIENTRY
wfdEnumerateDevices(WFDint *ids, WFDint count, const WFDint *filter)
{
   vgs_trace("%s", __func__);
   if (vgs_init())
      return 0;
   if (ids && count > 0)
      ids[0] = 1;
   return 1;
}

WFD_API_CALL WFDDevice WFD_APIENTRY
wfdCreateDevice(WFDint id, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   if ((id != WFD_DEFAULT_DEVICE_ID && id != 1) || vgs_init())
      return WFD_INVALID_HANDLE;
   pthread_mutex_lock(&dev.lock);
   if (dev.created) {
      pthread_mutex_unlock(&dev.lock);
      return WFD_INVALID_HANDLE; /* one at a time */
   }
   dev.created = true;
   dev.error = WFD_ERROR_NONE;
   for (unsigned i = 0; i < MAX_PORTS; i++) {
      dev.ports[i] = (struct port){.mode = -1, .power = WFD_POWER_MODE_ON,
                                   .fill = WFD_TRUE, .pipeline = -1};
      dev.pipelines[i] = (struct pipeline){.port = -1, .pending = -1, .current = -1,
                                           .global_alpha = 255};
   }
   dev.generation = 0;
   refresh_ports_locked();
   pthread_mutex_unlock(&dev.lock);
   return HANDLE(K_DEVICE, 0);
}

static void release_source_locked(int s);

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdDestroyDevice(WFDDevice device)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   if (!dev.created) {
      pthread_mutex_unlock(&dev.lock);
      return WFD_ERROR_BAD_DEVICE;
   }
   for (unsigned i = 0; i < dev.count; i++) {
      if (dev.ports[i].created && port_attached(&dev.ports[i])) {
         struct virtgpu_qnx_handle h = {.handle = i};
         devctl(vgs_fd(), DCMD_VIRTGPU_RELEASE_SCANOUT, &h, sizeof(h), NULL);
      }
   }
   for (int s = 0; s < dev.source_count; s++) {
      if (dev.sources[s].used) {
         dev.sources[s].refs = 1;
         release_source_locked(s);
      }
   }
   for (unsigned e = 0; e < MAX_EVENTS; e++)
      dev.events[e].used = false;
   dev.created = false;
   pthread_mutex_unlock(&dev.lock);
   return WFD_ERROR_NONE;
}

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdGetError(WFDDevice device)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   const WFDErrorCode e = dev.error;
   dev.error = WFD_ERROR_NONE;
   pthread_mutex_unlock(&dev.lock);
   return e;
}

static const char *const extensions[] = {
   "WFD_QNX_vsync",
   "WFD_QNX_egl_images",
   "WFD_QNX_port_mode_info",
   "WFD_QNX_read_source_pixels",
};

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetStrings(WFDDevice device, WFDStringID name, const char **strings, WFDint count)
{
   vgs_trace_detail("%s", __func__);
   static const char *one[1];
   const char *const *list = one;
   WFDint n = 1;
   switch (name) {
   case WFD_VENDOR:
      one[0] = "qnx-garage";
      break;
   case WFD_RENDERER:
      one[0] = "devg-virtgpu";
      break;
   case WFD_VERSION:
      one[0] = "1.0";
      break;
   case WFD_EXTENSIONS:
      list = extensions;
      n = ARRAY_SIZE(extensions);
      break;
   default:
      pthread_mutex_lock(&dev.lock);
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
      pthread_mutex_unlock(&dev.lock);
      return 0;
   }
   if (!strings)
      return n;
   WFDint i;
   for (i = 0; i < n && i < count; i++)
      strings[i] = list[i];
   return i;
}

WFD_API_CALL WFDboolean WFD_APIENTRY
wfdIsExtensionSupported(WFDDevice device, const char *string)
{
   vgs_trace_detail("%s", __func__);
   for (unsigned i = 0; string && i < ARRAY_SIZE(extensions); i++) {
      if (!strcmp(extensions[i], string))
         return WFD_TRUE;
   }
   return WFD_FALSE;
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetDeviceAttribi(WFDDevice device, WFDDeviceAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   if (attrib == WFD_DEVICE_ID)
      return 1;
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_BAD_ATTRIBUTE);
   pthread_mutex_unlock(&dev.lock);
   return 0;
}

WFD_API_CALL void WFD_APIENTRY
wfdSetDeviceAttribi(WFDDevice device, WFDDeviceAttrib attrib, WFDint value)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_BAD_ATTRIBUTE);
   pthread_mutex_unlock(&dev.lock);
}

/* ----- events ------------------------------------------------------------ */

static struct event *
get_event(WFDEvent h)
{
   const int i = INDEX(h);
   if (KIND(h) != K_EVENT || i < 0 || i >= MAX_EVENTS || !dev.events[i].used) {
      set_error(WFD_ERROR_BAD_HANDLE);
      return NULL;
   }
   return &dev.events[i];
}

WFD_API_CALL WFDEvent WFD_APIENTRY
wfdCreateEvent(WFDDevice device, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDEvent h = WFD_INVALID_HANDLE;
   for (int i = 0; i < MAX_EVENTS; i++) {
      if (!dev.events[i].used) {
         dev.events[i] = (struct event){.used = true, .type = WFD_EVENT_NONE};
         h = HANDLE(K_EVENT, i);
         break;
      }
   }
   if (!h)
      set_error(WFD_ERROR_OUT_OF_MEMORY);
   pthread_mutex_unlock(&dev.lock);
   return h;
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroyEvent(WFDDevice device, WFDEvent event)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct event *e = get_event(event);
   if (e)
      e->used = false;
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetEventAttribi(WFDDevice device, WFDEvent event, WFDEventAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDint v = 0;
   struct event *e = get_event(event);
   if (e) {
      switch (attrib) {
      case WFD_EVENT_TYPE:
         v = e->type;
         break;
      case WFD_EVENT_PORT_ATTACH_PORT_ID:
         v = e->port_id;
         break;
      case WFD_EVENT_PORT_ATTACH_STATE:
         v = e->attached;
         break;
      case WFD_EVENT_PIPELINE_BIND_QUEUE_SIZE:
         v = 1;
         break;
      default:
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
      }
   }
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL void WFD_APIENTRY
wfdDeviceEventAsync(WFDDevice device, WFDEvent event, WFDEGLDisplay display, WFDEGLSync sync)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_NOT_SUPPORTED);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdDeviceEventFilter(WFDDevice device, WFDEvent event, const WFDEventType *filter)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct event *e = get_event(event);
   if (e) {
      memset(e->filtered, 0, sizeof(e->filtered));
      if (filter) {
         /* the list names the events wanted: filter out the rest */
         memset(e->filtered, 1, sizeof(e->filtered));
         for (; *filter != WFD_NONE; filter++) {
            const int k = *filter - WFD_EVENT_INVALID;
            if (k >= 0 && k < (int)ARRAY_SIZE(e->filtered))
               e->filtered[k] = false;
         }
      }
   }
   pthread_mutex_unlock(&dev.lock);
}

/* Queues an event to be taken.  With too many waiting already (nothing takes
 * them), it replaces the display's last: how the display is now matters most.
 */
static void
queue_event(struct event *e, struct pending_event ev)
{
   if (e->pending_count < MAX_PENDING) {
      e->pending[e->pending_count++] = ev;
      return;
   }
   for (unsigned i = MAX_PENDING; i-- > 0;) {
      if (e->pending[i].port_id == ev.port_id) {
         e->pending[i] = ev;
         return;
      }
   }
   vgs_log_some("display %d's attach event is dropped: %d wait to be taken", ev.port_id - 1,
                MAX_PENDING);
}

/* Queues what the displays changing means to events.  Must hold the lock. */
static void
display_events_locked(void)
{
   bool attached[MAX_PORTS] = {false};
   const unsigned before = dev.count;
   for (unsigned i = 0; i < before; i++)
      attached[i] = port_attached(&dev.ports[i]);
   if (!refresh_ports_locked())
      return;
   /* Only displays coming and going: Screen takes 0.1 s over a display
    * attached again, and a new size of the host's window needs nothing of
    * it (commits show as much of the display as it has room for, and
    * screen-wm learns of it from devg-virtgpu).
    */
   bool any = dev.count != before;
   for (unsigned i = 0; i < dev.count && i < before; i++)
      any |= attached[i] != port_attached(&dev.ports[i]);
   if (!any)
      return;
   for (int ei = 0; ei < MAX_EVENTS; ei++) {
      struct event *e = &dev.events[ei];
      if (!e->used || e->filtered[WFD_EVENT_PORT_ATTACH_DETACH - WFD_EVENT_INVALID])
         continue;
      for (unsigned i = 0; i < dev.count; i++) {
         /* (detached, or attached) */
         queue_event(e, (struct pending_event){
            .type = WFD_EVENT_PORT_ATTACH_DETACH,
            .port_id = (WFDint)i + 1,
            .attached = port_attached(&dev.ports[i]) ? WFD_TRUE : WFD_FALSE,
         });
      }
   }
}

WFD_API_CALL WFDEventType WFD_APIENTRY
wfdDeviceEventWait(WFDDevice device, WFDEvent event, WFDtime timeout)
{
   vgs_trace("%s", __func__);
   const uint64_t start = now_ns();
   for (;;) {
      pthread_mutex_lock(&dev.lock);
      struct event *e = get_event(event);
      if (!e) {
         pthread_mutex_unlock(&dev.lock);
         return WFD_EVENT_INVALID;
      }
      if (!dev.created) {
         e->type = WFD_EVENT_DESTROYED;
         pthread_mutex_unlock(&dev.lock);
         return WFD_EVENT_DESTROYED;
      }
      display_events_locked();
      if (e->pending_count) {
         e->type = e->pending[0].type;
         e->port_id = e->pending[0].port_id;
         e->attached = e->pending[0].attached;
         vgs_trace("  event: port %d %s", e->port_id, e->attached ? "attached" : "detached");
         memmove(&e->pending[0], &e->pending[1], --e->pending_count * sizeof(e->pending[0]));
         const WFDEventType t = e->type;
         pthread_mutex_unlock(&dev.lock);
         return t;
      }
      const uint32_t generation = dev.generation;
      pthread_mutex_unlock(&dev.lock);

      /* Wait for the displays to change, in slices, to see the device go. */
      const uint64_t now = now_ns();
      const uint64_t waited = now - start;
      if (timeout != (WFDtime)WFD_FOREVER && waited >= timeout)
         return WFD_EVENT_NONE;
      uint64_t slice = 500000000ull;
      if (timeout != (WFDtime)WFD_FOREVER && timeout - waited < slice)
         slice = timeout - waited;
      struct virtgpu_qnx_wait_display wait = {.generation = generation, .timeout_ns = slice};
      const int err = devctl(vgs_fd(), DCMD_VIRTGPU_WAIT_DISPLAY, &wait, sizeof(wait), NULL);
      if (err && err != ETIMEDOUT && err != EINTR) {
         /* (devg-virtgpu is gone: at once, each time) */
         vgs_log_some("waiting for the displays to change: %s", strerror(err));
         const struct timespec t = {0, (long)slice};
         nanosleep(&t, NULL);
      }
   }
}

/* ----- ports ------------------------------------------------------------- */

WFD_API_CALL WFDint WFD_APIENTRY
wfdEnumeratePorts(WFDDevice device, WFDint *ids, WFDint count, const WFDint *filter)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   refresh_ports_locked();
   WFDint n = 0;
   for (unsigned i = 0; i < dev.count; i++) {
      if (ids && n < count)
         ids[n] = (WFDint)i + 1;
      n++;
   }
   if (ids && n > count)
      n = count;
   pthread_mutex_unlock(&dev.lock);
   return n;
}

WFD_API_CALL WFDPort WFD_APIENTRY
wfdCreatePort(WFDDevice device, WFDint id, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDPort h = WFD_INVALID_HANDLE;
   const int i = id - 1;
   if (i < 0 || i >= (int)dev.count) {
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
   } else if (dev.ports[i].created) {
      set_error(WFD_ERROR_IN_USE);
   } else {
      dev.ports[i].created = true;
      h = HANDLE(K_PORT, i);
   }
   pthread_mutex_unlock(&dev.lock);
   return h;
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroyPort(WFDDevice device, WFDPort port)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p) {
      const int i = INDEX(port);
      struct virtgpu_qnx_handle h = {.handle = (uint32_t)i};
      devctl(vgs_fd(), DCMD_VIRTGPU_RELEASE_SCANOUT, &h, sizeof(h), NULL);
      if (p->pipeline >= 0)
         dev.pipelines[p->pipeline].port = -1;
      p->created = false;
      p->pipeline = -1;
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPortModes(WFDDevice device, WFDPort port, WFDPortMode *modes, WFDint count)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDint n = 0;
   struct port *p = get_port(port);
   if (p) {
      n = (WFDint)p->display.mode_count;
      if (modes) {
         if (n > count)
            n = count;
         for (WFDint m = 0; m < n; m++)
            modes[m] = HANDLE(K_MODE, INDEX(port) << 8 | mode_id(p, &p->display.modes[m]));
      }
   }
   pthread_mutex_unlock(&dev.lock);
   return n;
}

static const struct virtgpu_qnx_mode *
get_mode(struct port *p, WFDPort port, WFDPortMode mode, int *index)
{
   const int m = INDEX(mode) & 0xff;
   if (KIND(mode) != K_MODE || INDEX(mode) >> 8 != INDEX(port) || m >= p->known_count) {
      set_error(WFD_ERROR_BAD_HANDLE);
      return NULL;
   }
   if (index)
      *index = m;
   return &p->known[m];
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPortModeAttribi(WFDDevice device, WFDPort port, WFDPortMode mode, WFDPortModeAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDint v = 0;
   struct port *p = get_port(port);
   int index;
   const struct virtgpu_qnx_mode *m = p ? get_mode(p, port, mode, &index) : NULL;
   if (m) {
      switch ((int)attrib) {
      case WFD_PORT_MODE_WIDTH:
         v = (WFDint)m->width;
         break;
      case WFD_PORT_MODE_HEIGHT:
         v = (WFDint)m->height;
         break;
      case WFD_PORT_MODE_REFRESH_RATE:
         v = (WFDint)((m->refresh_mhz + 500) / 1000);
         break;
      case WFD_PORT_MODE_FLIP_MIRROR_SUPPORT:
      case WFD_PORT_MODE_INTERLACED:
         v = WFD_FALSE;
         break;
      case WFD_PORT_MODE_ROTATION_SUPPORT:
         v = WFD_ROTATION_SUPPORT_NONE;
         break;
      case WFD_PORT_MODE_PREFERRED_QNX:
         v = mode_preferred(p, m) ? WFD_TRUE : WFD_FALSE;
         break;
      default:
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
      }
   }
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL WFDfloat WFD_APIENTRY
wfdGetPortModeAttribf(WFDDevice device, WFDPort port, WFDPortMode mode, WFDPortModeAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   if (attrib == WFD_PORT_MODE_REFRESH_RATE) {
      pthread_mutex_lock(&dev.lock);
      WFDfloat v = 0;
      struct port *p = get_port(port);
      const struct virtgpu_qnx_mode *m = p ? get_mode(p, port, mode, NULL) : NULL;
      if (m)
         v = (WFDfloat)m->refresh_mhz / 1000.0f;
      pthread_mutex_unlock(&dev.lock);
      return v;
   }
   return (WFDfloat)wfdGetPortModeAttribi(device, port, mode, attrib);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPortMode(WFDDevice device, WFDPort port, WFDPortMode mode)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   int index;
   if (p && get_mode(p, port, mode, &index))
      p->mode = index;
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDPortMode WFD_APIENTRY
wfdGetCurrentPortMode(WFDDevice device, WFDPort port)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDPortMode h = WFD_INVALID_HANDLE;
   struct port *p = get_port(port);
   if (p && p->display.mode_count)
      h = HANDLE(K_MODE, INDEX(port) << 8 | (p->mode >= 0 ? p->mode : mode_id(p, mode_largest(p))));
   pthread_mutex_unlock(&dev.lock);
   return h;
}

static WFDint
port_attrib_locked(struct port *p, int i, WFDPortConfigAttrib attrib, WFDint count,
                   WFDint *iv, WFDfloat *fv)
{
   WFDint v[4] = {0};
   WFDfloat f[4] = {0};
   int n = 1;
   bool floats = false;
   switch ((int)attrib) {
   case WFD_PORT_ID:
      v[0] = i + 1;
      break;
   case WFD_PORT_TYPE:
      v[0] = WFD_PORT_TYPE_INTERNAL;
      break;
   case WFD_PORT_DETACHABLE:
      v[0] = WFD_TRUE;
      break;
   case WFD_PORT_ATTACHED:
      v[0] = port_attached(p) ? WFD_TRUE : WFD_FALSE;
      break;
   case WFD_PORT_NATIVE_RESOLUTION: {
      /* the mode to run in (see mode_largest()) */
      const struct virtgpu_qnx_mode *native = mode_largest(p);
      n = 2;
      v[0] = native ? (WFDint)native->width : 0;
      v[1] = native ? (WFDint)native->height : 0;
      break;
   }
   case WFD_PORT_PHYSICAL_SIZE:
      n = 2;
      floats = true;
      f[0] = (WFDfloat)p->display.width_mm;
      f[1] = (WFDfloat)p->display.height_mm;
      break;
   case WFD_PORT_FILL_PORT_AREA:
      v[0] = p->fill;
      break;
   case WFD_PORT_BACKGROUND_COLOR:
      n = 3;
      floats = true;
      memcpy(f, p->background, sizeof(p->background));
      break;
   case WFD_PORT_FLIP:
   case WFD_PORT_MIRROR:
   case WFD_PORT_ROTATION:
   case WFD_PORT_PROTECTION_ENABLE:
      v[0] = 0;
      break;
   case WFD_PORT_POWER_MODE:
      v[0] = p->power;
      break;
   case WFD_PORT_GAMMA_RANGE:
      n = 2;
      floats = true;
      f[0] = f[1] = 1.0f;
      break;
   case WFD_PORT_GAMMA:
      floats = true;
      f[0] = 1.0f;
      break;
   case WFD_PORT_PARTIAL_REFRESH_SUPPORT:
   case WFD_PORT_PARTIAL_REFRESH_ENABLE:
      v[0] = WFD_PARTIAL_REFRESH_NONE;
      break;
   case WFD_PORT_PARTIAL_REFRESH_MAXIMUM:
      n = 2;
      break;
   case WFD_PORT_PARTIAL_REFRESH_RECTANGLE:
      n = 4;
      break;
   case WFD_PORT_PIPELINE_ID_COUNT:
      v[0] = 1;
      break;
   case WFD_PORT_BINDABLE_PIPELINE_IDS:
      v[0] = i + 1;
      break;
   default:
      set_error(WFD_ERROR_BAD_ATTRIBUTE);
      return 0;
   }
   if ((iv || fv) && count != n) {
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
      return 0;
   }
   for (int k = 0; k < n && (iv || fv); k++) {
      if (iv)
         iv[k] = floats ? (WFDint)f[k] : v[k];
      else
         fv[k] = floats ? f[k] : (WFDfloat)v[k];
   }
   return floats ? (WFDint)f[0] : v[0];
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPortAttribi(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   const WFDint v = p ? port_attrib_locked(p, INDEX(port), attrib, 1, NULL, NULL) : 0;
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL WFDfloat WFD_APIENTRY
wfdGetPortAttribf(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDfloat v = 0;
   struct port *p = get_port(port);
   if (p)
      port_attrib_locked(p, INDEX(port), attrib, 1, NULL, &v);
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL void WFD_APIENTRY
wfdGetPortAttribiv(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDint count, WFDint *value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p)
      port_attrib_locked(p, INDEX(port), attrib, count, value, NULL);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdGetPortAttribfv(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDint count, WFDfloat *value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p)
      port_attrib_locked(p, INDEX(port), attrib, count, NULL, value);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPortAttribi(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDint value)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p) {
      switch ((int)attrib) {
      case WFD_PORT_POWER_MODE:
         p->power = (WFDPowerMode)value;
         if (value == WFD_POWER_MODE_OFF) {
            struct virtgpu_qnx_handle h = {.handle = (uint32_t)INDEX(port)};
            devctl(vgs_fd(), DCMD_VIRTGPU_RELEASE_SCANOUT, &h, sizeof(h), NULL);
            if (p->pipeline >= 0) {
               struct pipeline *pl = &dev.pipelines[p->pipeline];
               if (pl->current >= 0)
                  release_source_locked(pl->current);
               pl->current = -1;
            }
         }
         break;
      case WFD_PORT_FILL_PORT_AREA:
         p->fill = value ? WFD_TRUE : WFD_FALSE;
         break;
      case WFD_PORT_PARTIAL_REFRESH_ENABLE:
      case WFD_PORT_PROTECTION_ENABLE:
      case WFD_PORT_FLIP:
      case WFD_PORT_MIRROR:
      case WFD_PORT_ROTATION:
         if (value)
            set_error(WFD_ERROR_NOT_SUPPORTED);
         break;
      default:
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
      }
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPortAttribf(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDfloat value)
{
   vgs_trace("%s", __func__);
   if (attrib == WFD_PORT_GAMMA) {
      if (value != 1.0f) {
         pthread_mutex_lock(&dev.lock);
         set_error(WFD_ERROR_NOT_SUPPORTED);
         pthread_mutex_unlock(&dev.lock);
      }
      return;
   }
   wfdSetPortAttribi(device, port, attrib, (WFDint)value);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPortAttribiv(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDint count, const WFDint *value)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p) {
      if (attrib == WFD_PORT_BACKGROUND_COLOR && count == 3) {
         for (int k = 0; k < 3; k++)
            p->background[k] = (WFDfloat)value[k] / 255.0f;
      } else if (attrib == WFD_PORT_BACKGROUND_COLOR && count == 1) {
         for (int k = 0; k < 3; k++)
            p->background[k] = (WFDfloat)((value[0] >> (16 - 8 * k)) & 0xff) / 255.0f;
      } else if (attrib != WFD_PORT_PARTIAL_REFRESH_RECTANGLE) {
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
      }
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPortAttribfv(WFDDevice device, WFDPort port, WFDPortConfigAttrib attrib, WFDint count, const WFDfloat *value)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (p) {
      if (attrib == WFD_PORT_BACKGROUND_COLOR && count == 3)
         memcpy(p->background, value, sizeof(p->background));
      else
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetDisplayDataFormats(WFDDevice device, WFDPort port, WFDDisplayDataFormat *format, WFDint count)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   const bool edid = p && (p->display.flags & VIRTGPU_QNX_DISPLAY_EDID);
   pthread_mutex_unlock(&dev.lock);
   if (!edid)
      return 0;
   if (format && count > 0)
      format[0] = WFD_DISPLAY_DATA_FORMAT_EDID_V1;
   return 1;
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetDisplayData(WFDDevice device, WFDPort port, WFDDisplayDataFormat format, WFDuint8 *data, WFDint count)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   pthread_mutex_unlock(&dev.lock);
   if (!p || format != WFD_DISPLAY_DATA_FORMAT_EDID_V1)
      return 0;
   struct virtgpu_qnx_get_edid edid = {.scanout = (uint32_t)INDEX(port)};
   if (devctl(vgs_fd(), DCMD_VIRTGPU_GET_EDID, &edid, sizeof(edid), NULL))
      return 0;
   WFDint n = edid.size < sizeof(edid.edid) ? (WFDint)edid.size : (WFDint)sizeof(edid.edid);
   if (data) {
      if (n > count)
         n = count;
      memcpy(data, edid.edid, (size_t)n);
   }
   return n;
}

/* ----- pipelines --------------------------------------------------------- */

static struct pipeline *
get_pipeline(WFDPipeline h)
{
   const int i = INDEX(h);
   if (KIND(h) != K_PIPELINE || i < 0 || i >= (int)dev.count || !dev.pipelines[i].created) {
      set_error(WFD_ERROR_BAD_HANDLE);
      return NULL;
   }
   return &dev.pipelines[i];
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdEnumeratePipelines(WFDDevice device, WFDint *ids, WFDint count, const WFDint *filter)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDint n = (WFDint)dev.count;
   if (ids) {
      if (n > count)
         n = count;
      for (WFDint i = 0; i < n; i++)
         ids[i] = i + 1;
   }
   pthread_mutex_unlock(&dev.lock);
   return n;
}

WFD_API_CALL WFDPipeline WFD_APIENTRY
wfdCreatePipeline(WFDDevice device, WFDint id, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDPipeline h = WFD_INVALID_HANDLE;
   const int i = id - 1;
   if (i < 0 || i >= (int)dev.count) {
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
   } else if (dev.pipelines[i].created) {
      set_error(WFD_ERROR_IN_USE);
   } else {
      dev.pipelines[i] = (struct pipeline){.created = true, .port = -1, .pending = -1,
                                           .current = -1, .global_alpha = 255};
      h = HANDLE(K_PIPELINE, i);
   }
   pthread_mutex_unlock(&dev.lock);
   return h;
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroyPipeline(WFDDevice device, WFDPipeline pipeline)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl) {
      if (pl->port >= 0)
         dev.ports[pl->port].pipeline = -1;
      if (pl->current >= 0)
         release_source_locked(pl->current);
      if (pl->pending >= 0)
         release_source_locked(pl->pending);
      pl->created = false;
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdBindPipelineToPort(WFDDevice device, WFDPort port, WFDPipeline pipeline)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   struct pipeline *pl = pipeline ? get_pipeline(pipeline) : NULL;
   if (p && (pl || !pipeline)) {
      if (pl && INDEX(pipeline) != INDEX(port)) {
         set_error(WFD_ERROR_ILLEGAL_ARGUMENT); /* each port has its own */
      } else {
         if (p->pipeline >= 0)
            dev.pipelines[p->pipeline].port = -1;
         p->pipeline = pl ? INDEX(pipeline) : -1;
         if (pl)
            pl->port = INDEX(port);
      }
   }
   pthread_mutex_unlock(&dev.lock);
}

static WFDint
pipeline_attrib_locked(struct pipeline *pl, int i, WFDPipelineConfigAttrib attrib, WFDint count,
                       WFDint *iv, WFDfloat *fv)
{
   WFDint v[4] = {0};
   WFDfloat f[4] = {0};
   int n = 1;
   bool floats = false;
   switch ((int)attrib) {
   case WFD_PIPELINE_ID:
      v[0] = i + 1;
      break;
   case WFD_PIPELINE_PORTID:
      v[0] = pl->port >= 0 ? pl->port + 1 : WFD_INVALID_PORT_ID;
      break;
   case WFD_PIPELINE_LAYER:
      v[0] = 1;
      break;
   case WFD_PIPELINE_SHAREABLE:
   case WFD_PIPELINE_DIRECT_REFRESH:
   case WFD_PIPELINE_FLIP:
   case WFD_PIPELINE_MIRROR:
   case WFD_PIPELINE_ROTATION:
      v[0] = 0;
      break;
   case WFD_PIPELINE_ROTATION_SUPPORT:
      v[0] = WFD_ROTATION_SUPPORT_NONE;
      break;
   case WFD_PIPELINE_MAX_SOURCE_SIZE:
      n = 2;
      v[0] = v[1] = 16384;
      break;
   case WFD_PIPELINE_SOURCE_RECTANGLE:
      n = 4;
      memcpy(v, pl->source_rect, sizeof(v));
      break;
   case WFD_PIPELINE_DESTINATION_RECTANGLE:
      n = 4;
      memcpy(v, pl->dest_rect, sizeof(v));
      break;
   case WFD_PIPELINE_SCALE_RANGE:
      /* The host scales what is flipped to its window: Screen maps its
       * display's viewport (the window's part of it) onto the mode, which
       * is larger, and the flip shows the source as it is.
       */
      n = 2;
      floats = true;
      f[0] = 1.0f / 16.0f;
      f[1] = 16.0f;
      break;
   case WFD_PIPELINE_SCALE_FILTER:
      v[0] = WFD_SCALE_FILTER_NONE;
      break;
   case WFD_PIPELINE_TRANSPARENCY_ENABLE:
      v[0] = (WFDint)pl->transparency;
      break;
   case WFD_PIPELINE_GLOBAL_ALPHA:
      v[0] = pl->global_alpha;
      break;
   default:
      set_error(WFD_ERROR_BAD_ATTRIBUTE);
      return 0;
   }
   if ((iv || fv) && count != n) {
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
      return 0;
   }
   for (int k = 0; k < n && (iv || fv); k++) {
      if (iv)
         iv[k] = floats ? (WFDint)f[k] : v[k];
      else
         fv[k] = floats ? f[k] : (WFDfloat)v[k];
   }
   return floats ? (WFDint)f[0] : v[0];
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPipelineAttribi(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   const WFDint v = pl ? pipeline_attrib_locked(pl, INDEX(pipeline), attrib, 1, NULL, NULL) : 0;
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL WFDfloat WFD_APIENTRY
wfdGetPipelineAttribf(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   WFDfloat v = 0;
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl)
      pipeline_attrib_locked(pl, INDEX(pipeline), attrib, 1, NULL, &v);
   pthread_mutex_unlock(&dev.lock);
   return v;
}

WFD_API_CALL void WFD_APIENTRY
wfdGetPipelineAttribiv(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDint count, WFDint *value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl)
      pipeline_attrib_locked(pl, INDEX(pipeline), attrib, count, value, NULL);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdGetPipelineAttribfv(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDint count, WFDfloat *value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl)
      pipeline_attrib_locked(pl, INDEX(pipeline), attrib, count, NULL, value);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPipelineAttribi(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDint value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl) {
      switch ((int)attrib) {
      case WFD_PIPELINE_TRANSPARENCY_ENABLE:
         /* one plane, opaque: nothing under it to show through */
         pl->transparency = (WFDbitfield)value;
         break;
      case WFD_PIPELINE_GLOBAL_ALPHA:
         pl->global_alpha = value;
         break;
      case WFD_PIPELINE_SCALE_FILTER:
      case WFD_PIPELINE_FLIP:
      case WFD_PIPELINE_MIRROR:
      case WFD_PIPELINE_ROTATION:
         if (value && value != WFD_SCALE_FILTER_NONE)
            set_error(WFD_ERROR_NOT_SUPPORTED);
         break;
      default:
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
      }
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPipelineAttribf(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDfloat value)
{
   vgs_trace_detail("%s", __func__);
   wfdSetPipelineAttribi(device, pipeline, attrib, (WFDint)value);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPipelineAttribiv(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDint count, const WFDint *value)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   if (pl) {
      if (count == 4 && attrib == WFD_PIPELINE_SOURCE_RECTANGLE)
         memcpy(pl->source_rect, value, sizeof(pl->source_rect));
      else if (count == 4 && attrib == WFD_PIPELINE_DESTINATION_RECTANGLE)
         memcpy(pl->dest_rect, value, sizeof(pl->dest_rect));
      else
         set_error(WFD_ERROR_BAD_ATTRIBUTE);
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPipelineAttribfv(WFDDevice device, WFDPipeline pipeline, WFDPipelineConfigAttrib attrib, WFDint count, const WFDfloat *value)
{
   vgs_trace_detail("%s", __func__);
   WFDint v[4];
   if (count != 4) {
      pthread_mutex_lock(&dev.lock);
      set_error(WFD_ERROR_BAD_ATTRIBUTE);
      pthread_mutex_unlock(&dev.lock);
      return;
   }
   for (int k = 0; k < 4; k++)
      v[k] = (WFDint)value[k];
   wfdSetPipelineAttribiv(device, pipeline, attrib, count, v);
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPipelineTransparency(WFDDevice device, WFDPipeline pipeline, WFDbitfield *trans, WFDint count)
{
   vgs_trace_detail("%s", __func__);
   if (trans && count > 0)
      trans[0] = WFD_TRANSPARENCY_NONE;
   return 1;
}

WFD_API_CALL void WFD_APIENTRY
wfdSetPipelineTSColor(WFDDevice device, WFDPipeline pipeline, WFDTSColorFormat format, WFDint count, const void *color)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_NOT_SUPPORTED);
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDint WFD_APIENTRY
wfdGetPipelineLayerOrder(WFDDevice device, WFDPort port, WFDPipeline pipeline)
{
   vgs_trace_detail("%s", __func__);
   return 0;
}

/* ----- sources ----------------------------------------------------------- */

/* The token of a Screen buffer of ours, or 0. */
static uint64_t
image_token(const win_image_t *img)
{
   uint64_t token = vgs_image_token(img);
   if (!token && (img->share_flags & WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD))
      vgs_file_token((int)(intptr_t)img->dvaddr, &token);
   return token;
}

/* A source to use (-1: no memory for more).  Must hold the lock. */
static int
free_source_locked(void)
{
   for (int s = 0; s < dev.source_count; s++) {
      if (!dev.sources[s].used)
         return s;
   }
   const int count = dev.source_count ? dev.source_count * 2 : 64;
   struct source *p = realloc(dev.sources, (size_t)count * sizeof(*p));
   if (!p)
      return -1;
   memset(p + dev.source_count, 0, (size_t)(count - dev.source_count) * sizeof(*p));
   const int s = dev.source_count;
   dev.sources = p;
   dev.source_count = count;
   return s;
}

/* Must hold the lock. */
static void
release_source_locked(int s)
{
   struct source *src = &dev.sources[s];
   if (!src->used || --src->refs)
      return;
   vgs_blob_put(src->token);
   src->used = false;
}

WFD_API_CALL WFDSource WFD_APIENTRY
wfdCreateSourceFromImage(WFDDevice device, WFDPipeline pipeline, WFDEGLImage image, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   const win_image_t *img = image;
   const uint64_t token = img ? image_token(img) : 0;
   const uint32_t fourcc = img ? vgs_fourcc(img->format) : 0;
   pthread_mutex_lock(&dev.lock);
   WFDSource h = WFD_INVALID_HANDLE;
   if (pipeline && !get_pipeline(pipeline)) {
      /* error set */
   } else if (!token || (fourcc != vgs_fourcc(SCREEN_FORMAT_RGBA8888) &&
                         fourcc != vgs_fourcc(SCREEN_FORMAT_RGBX8888) &&
                         fourcc != vgs_fourcc(SCREEN_FORMAT_BGRA8888) &&
                         fourcc != vgs_fourcc(SCREEN_FORMAT_BGRX8888))) {
      /* not a buffer of ours, or not one the scanout shows: Screen
       * composites it into one that is
       */
      vgs_trace("not a source: format %d, token %016" PRIx64, img ? img->format : -1, token);
      set_error(WFD_ERROR_NOT_SUPPORTED);
   } else {
      const int s = free_source_locked();
      uint32_t handle;
      int err;
      if (s < 0) {
         vgs_log_some("no memory for a source");
         set_error(WFD_ERROR_OUT_OF_MEMORY);
      } else if ((err = vgs_blob_get(token, &handle))) {
         vgs_log_some("importing a source's blob: %s", strerror(err));
         set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
      } else {
         dev.sources[s] = (struct source){
            .used = true,
            .img = img,
            .width = img->width,
            .height = img->height,
            .format = img->format,
            .stride = img->strides[0],
            .offset = (uint32_t)img->offset,
            .modifier = img->modifier,
            .token = token,
            .handle = handle,
            .refs = 1,
         };
         h = HANDLE(K_SOURCE, s);
      }
   }
   pthread_mutex_unlock(&dev.lock);
   return h;
}

WFD_API_CALL WFDSource WFD_APIENTRY
wfdCreateSourceFromStream(WFDDevice device, WFDPipeline pipeline, WFDNativeStreamType stream, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_NOT_SUPPORTED);
   pthread_mutex_unlock(&dev.lock);
   return WFD_INVALID_HANDLE;
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroySource(WFDDevice device, WFDSource source)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   const int s = INDEX(source);
   if (KIND(source) != K_SOURCE || s < 0 || s >= dev.source_count || !dev.sources[s].used ||
       dev.sources[s].destroyed) {
      set_error(WFD_ERROR_BAD_HANDLE);
   } else {
      /* bound ones stay until replaced on screen */
      dev.sources[s].destroyed = true;
      release_source_locked(s);
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL WFDMask WFD_APIENTRY
wfdCreateMaskFromImage(WFDDevice device, WFDPipeline pipeline, WFDEGLImage image, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   set_error(WFD_ERROR_NOT_SUPPORTED);
   pthread_mutex_unlock(&dev.lock);
   return WFD_INVALID_HANDLE;
}

WFD_API_CALL WFDMask WFD_APIENTRY
wfdCreateMaskFromStream(WFDDevice device, WFDPipeline pipeline, WFDNativeStreamType stream, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   return wfdCreateMaskFromImage(device, pipeline, NULL, attribs);
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroyMask(WFDDevice device, WFDMask mask)
{
   vgs_trace("%s", __func__);
}

WFD_API_CALL void WFD_APIENTRY
wfdBindSourceToPipeline(WFDDevice device, WFDPipeline pipeline, WFDSource source, WFDTransition transition, const WFDRect *region)
{
   vgs_trace_detail("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct pipeline *pl = get_pipeline(pipeline);
   const int s = source ? INDEX(source) : -1;
   if (pl && source && (KIND(source) != K_SOURCE || s < 0 || s >= dev.source_count ||
                        !dev.sources[s].used || dev.sources[s].destroyed)) {
      set_error(WFD_ERROR_BAD_HANDLE);
   } else if (pl) {
      if (pl->pending >= 0)
         release_source_locked(pl->pending);
      pl->pending = s;
      pl->pending_set = true;
      pl->transition = transition;
      if (s >= 0)
         dev.sources[s].refs++;
   }
   pthread_mutex_unlock(&dev.lock);
}

WFD_API_CALL void WFD_APIENTRY
wfdBindMaskToPipeline(WFDDevice device, WFDPipeline pipeline, WFDMask mask, WFDTransition transition)
{
   vgs_trace("%s", __func__);
   if (mask) {
      pthread_mutex_lock(&dev.lock);
      set_error(WFD_ERROR_NOT_SUPPORTED);
      pthread_mutex_unlock(&dev.lock);
   }
}

/* ----- committing -------------------------------------------------------- */

static uint32_t
virtio_format(uint32_t fourcc)
{
   /* The scanout ignores alpha: X and A are the same to it. */
   if (fourcc == vgs_fourcc(SCREEN_FORMAT_RGBA8888) || fourcc == vgs_fourcc(SCREEN_FORMAT_RGBX8888))
      return VIRTGPU_QNX_FORMAT_B8G8R8X8;
   return VIRTGPU_QNX_FORMAT_R8G8B8X8;
}

/* Shows a pipeline's pending source on its port, and returns the flip's
 * sequence number (0 if nothing was flipped).  Must hold the lock.
 */
static uint64_t
commit_pipeline_locked(int i)
{
   struct pipeline *pl = &dev.pipelines[i];
   if (!pl->created || pl->port < 0 || !pl->pending_set)
      return 0;
   struct port *p = &dev.ports[pl->port];
   pl->pending_set = false;

   if (pl->pending < 0) {
      /* nothing to show: the scanout goes off */
      struct virtgpu_qnx_handle h = {.handle = (uint32_t)pl->port};
      devctl(vgs_fd(), DCMD_VIRTGPU_RELEASE_SCANOUT, &h, sizeof(h), NULL);
      if (pl->current >= 0)
         release_source_locked(pl->current);
      pl->current = -1;
      return 0;
   }

   const struct source *src = &dev.sources[pl->pending];
   /* The source rectangle (all of it, if unset). */
   int x = pl->source_rect[0], y = pl->source_rect[1];
   int w = pl->source_rect[2], h = pl->source_rect[3];
   if (w <= 0 || h <= 0) {
      x = y = 0;
      w = src->width;
      h = src->height;
   }
   /* The whole image, and the part of it shown (the host's GPU drivers can
    * refuse a part of it described as an image of its own).
    */
   if (x < 0 || y < 0 || w > src->width - x || h > src->height - y) {
      x = y = 0;
      w = src->width;
      h = src->height;
   }
   /* Only as much as the host's window has room for, from the top left:
    * Screen's display keeps its size (the largest the host's window can
    * take, when QEMU says), and what it composes for a window smaller than
    * that is at the top left of it, as it is (screen-wm puts the windows
    * covering what's shown there).  A window Screen shows as it is (with
    * the display's viewport set to what's shown: screen-wm does once
    * nothing is composed) is that size already.  The host takes a new size
    * of its window with the first frame of that size, so it must be.
    */
   const struct virtgpu_qnx_display *host = &dev.ports[pl->port].display;
   if (host->mode_count) {
      if ((uint32_t)w > host->modes[0].width)
         w = (int)host->modes[0].width;
      if ((uint32_t)h > host->modes[0].height)
         h = (int)host->modes[0].height;
   }
   struct virtgpu_qnx_flip_rect flip_rect = {
      .flip = {
         .scanout = (uint32_t)pl->port,
         .handle = src->handle,
         .format = virtio_format(vgs_fourcc(src->format)),
         .width = (uint32_t)src->width,
         .height = (uint32_t)src->height,
         .stride = (uint32_t)src->stride,
         .offset = src->offset,
         .modifier = src->modifier,
      },
      .src_x = (uint32_t)x,
      .src_y = (uint32_t)y,
      .src_w = (uint32_t)w,
      .src_h = (uint32_t)h,
   };
   struct virtgpu_qnx_flip *const flip_args = &flip_rect.flip;
   const int ret = devctl(vgs_fd(), DCMD_VIRTGPU_FLIP_RECT, &flip_rect, sizeof(flip_rect), NULL);
   vgs_trace("  display %d shows source %d (%dx%d, stride %d, (%d,%d %dx%d) of it, blob %u)%s: %s",
             pl->port, pl->pending, src->width, src->height, src->stride, x, y, w, h, src->handle,
             pl->transition == WFD_TRANSITION_AT_VSYNC ? " at vsync" : "", ret ? strerror(ret) : "ok");
   if (ret) {
      vgs_log_some("flip on display %d: %s", pl->port, strerror(ret));
      set_error(WFD_ERROR_ILLEGAL_ARGUMENT);
      release_source_locked(pl->pending);
      pl->pending = -1;
      return 0;
   }
   /* The one shown before is out of use now: the flip returns once the
    * device shows the new one.
    */
   if (pl->current >= 0)
      release_source_locked(pl->current);
   pl->current = pl->pending;
   pl->pending = -1;
   p->seq = flip_args->seq;
   /* Waited for, whatever the transition: Screen reuses what the commit
    * replaced once it returns, and the host may read that until it shows
    * the new one.  (Flips never tear: WFD_TRANSITION_IMMEDIATE only comes
    * no sooner than the host can show it.)
    */
   return flip_args->seq;
}

static void
wait_flip(int port, uint64_t seq)
{
   struct virtgpu_qnx_wait_flip wait = {.scanout = (uint32_t)port, .seq = seq,
                                        .timeout_ns = 100000000ull};
   const uint64_t start = now_ns();
   const int ret = devctl(vgs_fd(), DCMD_VIRTGPU_WAIT_FLIP, &wait, sizeof(wait), NULL);
   if (ret)
      vgs_log_some("waiting for display %d to show a flip: %s", port, strerror(ret));
   if (vgs_stats) {
      static uint64_t count, total, quick, prev;
      const uint64_t t = now_ns();
      if (!prev)
         prev = start;
      count++;
      total += t - start;
      quick += t - start < 2000000;
      if (count % 300 == 0) {
         vgs_log("flip waits: %.2f ms on average, %" PRIu64 " of 300 under 2 ms, "
                 "%.1f flips a second (last: %s)",
                 total / 1e6 / 300, quick, 300e9 / (t - prev), ret ? strerror(ret) : "ok");
         total = quick = 0;
         prev = t;
      }
   }
}

WFD_API_CALL void WFD_APIENTRY
wfdDeviceCommit(WFDDevice device, WFDCommitType type, WFDHandle handle)
{
   vgs_trace("%s", __func__);
   uint64_t seqs[MAX_PORTS] = {0};
   pthread_mutex_lock(&dev.lock);
   for (unsigned i = 0; i < dev.count; i++) {
      const struct pipeline *pl = &dev.pipelines[i];
      bool selected = true;
      if (type == WFD_COMMIT_ENTIRE_PORT)
         selected = KIND(handle) == K_PORT && pl->port == INDEX(handle);
      else if (type == WFD_COMMIT_PIPELINE)
         selected = KIND(handle) == K_PIPELINE && (int)i == INDEX(handle);
      if (selected && pl->port >= 0)
         seqs[pl->port] = commit_pipeline_locked((int)i);
   }
   pthread_mutex_unlock(&dev.lock);

   /* Once the host shows it (at its vsync). */
   for (unsigned port = 0; port < MAX_PORTS; port++) {
      if (seqs[port])
         wait_flip((int)port, seqs[port]);
   }
}

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdWaitForVSyncQNX(WFDDevice device, WFDPort port)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   struct port *p = get_port(port);
   if (!p) {
      pthread_mutex_unlock(&dev.lock);
      return WFD_ERROR_BAD_HANDLE;
   }
   const uint64_t seq = p->seq;
   const struct virtgpu_qnx_mode *m = port_mode(p);
   const uint32_t refresh = m && m->refresh_mhz >= 1000 ? m->refresh_mhz : 60000;
   pthread_mutex_unlock(&dev.lock);

   /* The last flip's showing, if it's still to come; else the host shows
    * nothing new, and a frame's time stands in.
    */
   struct virtgpu_qnx_wait_flip wait = {.scanout = (uint32_t)INDEX(port), .seq = seq,
                                        .timeout_ns = 0};
   if (seq && devctl(vgs_fd(), DCMD_VIRTGPU_WAIT_FLIP, &wait, sizeof(wait), NULL) == ETIMEDOUT) {
      wait_flip(INDEX(port), seq);
   } else {
      const uint64_t ns = 1000000000000ull / refresh;
      const struct timespec t = {(time_t)(ns / 1000000000u), (long)(ns % 1000000000u)};
      nanosleep(&t, NULL);
   }
   return WFD_ERROR_NONE;
}

/* ----- Screen's images --------------------------------------------------- */

struct made_image {
   win_image_t img; /* first: the handle Screen has is this */
   struct vgs_image vgs;
};

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdCreateWFDEGLImagesQNX(WFDDevice device, WFDint width, WFDint height, WFDint format,
                         WFDint usage, WFDint count, WFDEGLImage *images)
{
   vgs_trace("%s", __func__);
   for (WFDint i = 0; i < count; i++) {
      struct made_image *m = calloc(1, sizeof(*m));
      const int err = m ? vgs_image_create(width, height, format, usage, &m->vgs) : ENOMEM;
      if (err) {
         free(m);
         wfdDestroyWFDEGLImagesQNX(device, i, images);
         return err == ENOTSUP ? WFD_ERROR_NOT_SUPPORTED : WFD_ERROR_OUT_OF_MEMORY;
      }
      m->img = (win_image_t){
         .width = width,
         .height = height,
         .format = format,
         .usage = usage,
         .flags = (m->vgs.phys_contig ? WIN_IMAGE_FLAG_PHYS_CONTIG : 0) |
                  (m->vgs.cached ? 0 : WIN_IMAGE_FLAG_PROT_NOCACHE),
         .fd = m->vgs.fd,
         .offset = (off64_t)m->vgs.offset,
         .size = (int)m->vgs.size,
         .paddr = (off64_t)m->vgs.paddr,
         .strides = {(int)m->vgs.stride, (int)m->vgs.stride},
         .vaddr = (uint8_t *)m->vgs.vaddr + m->vgs.offset,
         .dvaddr = (void *)(intptr_t)m->vgs.file,
         .share_flags = WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD,
         .modifier = m->vgs.modifier,
      };
      vgs_set_image_token(&m->img, m->vgs.token);
      images[i] = &m->img;
   }
   return WFD_ERROR_NONE;
}

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdDestroyWFDEGLImagesQNX(WFDDevice device, WFDint count, WFDEGLImage *images)
{
   vgs_trace("%s", __func__);
   for (WFDint i = 0; i < count; i++) {
      struct made_image *m = (struct made_image *)images[i];
      if (m) {
         vgs_image_destroy(&m->vgs);
         free(m);
         images[i] = NULL;
      }
   }
   return WFD_ERROR_NONE;
}

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdReadPixelsFromSourceQNX(WFDDevice device, WFDSource source, WFDint x, WFDint y,
                           WFDint width, WFDint height, WFDint format, void *data)
{
   vgs_trace("%s", __func__);
   pthread_mutex_lock(&dev.lock);
   const int s = INDEX(source);
   const bool ok = KIND(source) == K_SOURCE && s >= 0 && s < dev.source_count &&
                   dev.sources[s].used && !dev.sources[s].destroyed;
   const win_image_t *img = ok ? dev.sources[s].img : NULL;
   pthread_mutex_unlock(&dev.lock);
   if (!img)
      return WFD_ERROR_BAD_HANDLE;
   const unsigned bpp = vgs_bpp(img->format);
   if (img->modifier || format != img->format || !img->vaddr || x < 0 || y < 0 ||
       width > img->width - x || height > img->height - y)
      return WFD_ERROR_NOT_SUPPORTED;
   for (WFDint row = 0; row < height; row++)
      memcpy((uint8_t *)data + (size_t)row * width * bpp,
             (const uint8_t *)img->vaddr + (size_t)(y + row) * img->strides[0] + (size_t)x * bpp,
             (size_t)width * bpp);
   return WFD_ERROR_NONE;
}

/* ----- write-back: none --------------------------------------------------- */

WFD_API_CALL WFDDestinationQNX WFD_APIENTRY
wfdCreateDestinationFromImageQNX(WFDDevice device, WFDPort port, WFDEGLImage image, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   return WFD_INVALID_HANDLE;
}

WFD_API_CALL WFDDestinationQNX WFD_APIENTRY
wfdCreateDestinationFromStreamQNX(WFDDevice device, WFDPort port, WFDNativeStreamType stream, const WFDint *attribs)
{
   vgs_trace("%s", __func__);
   return WFD_INVALID_HANDLE;
}

WFD_API_CALL __errno_t WFD_APIENTRY
wfdCreateDestinationFromImagesQNX(WFDDevice device, WFDint count, const WFDEGLImage *images,
                                  const _Intptrt *attribs, WFDDestinationQNX *destination)
{
   vgs_trace("%s", __func__);
   return ENOTSUP;
}

WFD_API_CALL void WFD_APIENTRY
wfdDestroyDestinationQNX(WFDDevice device, WFDDestinationQNX destination)
{
   vgs_trace("%s", __func__);
}

WFD_API_CALL WFDErrorCode WFD_APIENTRY
wfdBindDestinationToPortQNX(WFDDevice device, WFDPort port, WFDDestinationQNX destination, WFDTransition transition)
{
   vgs_trace("%s", __func__);
   return WFD_ERROR_NOT_SUPPORTED;
}

WFD_API_CALL __errno_t WFD_APIENTRY
wfdAcquireDestinationImageQNX(WFDDevice device, WFDDestinationQNX destination,
                              const _Intptrt *attribs, WFDint *index)
{
   vgs_trace("%s", __func__);
   return ENOTSUP;
}

WFD_API_CALL __errno_t WFD_APIENTRY
wfdReleaseDestinationImageQNX(WFDDevice device, WFDDestinationQNX destination, WFDint index)
{
   vgs_trace("%s", __func__);
   return ENOTSUP;
}
