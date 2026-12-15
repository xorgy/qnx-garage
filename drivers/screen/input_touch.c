/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screen-input's touch screens (Screen's multitouch events) and touchpads
 * (scrolling and zooming with two fingers).  See input.c.
 */

#include <math.h>
#include <stdio.h>

#include <sys/keycodes.h>

#include "input.h"

void
touch_event(const struct device *d, int type, int id, const struct slot *t)
{
   const int flags = SCREEN_FLAG_POSITION_VALID;
   const int position[2] = {t->x, t->y}, size[2] = {1, 1};
   const int touch_type = SCREEN_TOUCH_FINGER, pressure = 1, orientation = 0;
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_FLAGS, &flags);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_ID, &id);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_POSITION, position);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_SIZE, size);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_TYPE, &touch_type);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_PRESSURE, &pressure);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_ORIENTATION, &orientation);
   inject(touch_ev, d, type);
   if (verbose)
      printf("touch %d: %s (%d, %d)\n", id,
             type == SCREEN_EVENT_MTOUCH_TOUCH ? "down" :
             type == SCREEN_EVENT_MTOUCH_MOVE ? "move" : "up", t->x, t->y);
}

/* A touchpad's two fingers moving together scroll: a wheel step per this
 * many millimeters (QEMU's are its console's pixels: as many as it takes
 * for a wheel's click from the host's smooth scrolling).  Spreading or
 * closing them zooms: a step (with Ctrl) per this much of a doubling of
 * how far apart they are.
 */
#define SCROLL_MM 10.0
#define ZOOM_STEP 0.25

static void
touchpad_report(struct device *d)
{
   int down[2], n = 0;
   for (int i = 0; i < MAX_SLOTS && n < 3; i++) {
      if (d->slots[i].id >= 0) {
         if (n < 2)
            down[n] = i;
         n++;
      }
   }
   if (n != 2) {
      d->pair = false;
      return;
   }
   const struct slot *a = &d->slots[down[0]], *b = &d->slots[down[1]];
   const double units = d->units_per_mm > 0 ? d->units_per_mm : 10;
   const double center[2] = {(a->x + b->x) / 2.0 / units, (a->y + b->y) / 2.0 / units};
   const double spread = hypot(b->x - a->x, b->y - a->y) / units;
   /* (another finger in one's place starts anew: its place isn't a move) */
   if (d->pair && d->pair_ids[0] == a->id && d->pair_ids[1] == b->id) {
      /* (a wheel step down scrolls the view down: fingers moving up) */
      d->scroll[0] += (d->center[0] - center[0]) / SCROLL_MM;
      d->scroll[1] += (d->center[1] - center[1]) / SCROLL_MM;
      if (d->spread > 0 && spread > 0)
         d->zoom += log2(spread / d->spread) / ZOOM_STEP;
      const int h = (int)d->scroll[0], v = (int)d->scroll[1], z = (int)d->zoom;
      if (z) {
         /* (spreading zooms in, as Ctrl and the wheel away from you do) */
         d->zoom -= z;
         d->scroll[0] = d->scroll[1] = 0;
         const int held = modifiers;
         modifiers |= KEYMOD_CTRL;
         pointer_event(d, -z, 0);
         modifiers = held;
      } else if (h || v) {
         d->scroll[0] -= h;
         d->scroll[1] -= v;
         pointer_event(d, v, h);
      }
   } else {
      d->scroll[0] = d->scroll[1] = d->zoom = 0;
   }
   d->pair = true;
   d->pair_ids[0] = a->id;
   d->pair_ids[1] = b->id;
   d->center[0] = center[0];
   d->center[1] = center[1];
   d->spread = spread;
}

void
contact_event(struct device *d, const struct vinput_qnx_event *e)
{
   const int value = (int)e->value;
   const bool dropped = e->type == EV_SYN && e->code == SYN_DROPPED;
   if (e->type == EV_ABS && e->code == ABS_MT_SLOT) {
      d->slot = value >= 0 && value < MAX_SLOTS ? value : -1;
      static unsigned refused;
      if (d->slot < 0 && log_now(&refused))
         fprintf(stderr, "screen-input: %s: contact %d is past the %d taken (%u so far)\n",
                 d->name, value, MAX_SLOTS, refused);
   } else if (e->type == EV_ABS && d->slot >= 0) {
      struct slot *t = &d->slots[d->slot];
      switch (e->code) {
      case ABS_MT_TRACKING_ID:
         /* (a contact Screen hasn't heard of yet needs no release) */
         if (value < 0) {
            if (t->id >= 0 && d->kind == TOUCH && !t->began)
               touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, d->slot, t);
            t->id = -1;
            t->began = false;
         } else if (t->id != value) {
            if (t->id >= 0 && d->kind == TOUCH && !t->began)
               touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, d->slot, t);
            t->id = value;
            t->began = true;
         }
         break;
      case ABS_MT_POSITION_X:
      case ABS_MT_POSITION_Y: {
         const int i = e->code - ABS_MT_POSITION_X;
         int v = value;
         if (d->kind == TOUCH) {
            int size[2];
            shown(size);
            v = scale(d, i, value, size);
         }
         if (i == 0)
            t->x = v;
         else
            t->y = v;
         t->moved = true;
         break;
      }
      }
   } else if (e->type == EV_SYN && e->code == SYN_REPORT) {
      if (d->kind == TOUCHPAD) {
         touchpad_report(d);
      } else {
         for (int i = 0; i < MAX_SLOTS; i++) {
            struct slot *t = &d->slots[i];
            if (t->id >= 0 && t->began)
               touch_event(d, SCREEN_EVENT_MTOUCH_TOUCH, i, t);
            else if (t->id >= 0 && t->moved)
               touch_event(d, SCREEN_EVENT_MTOUCH_MOVE, i, t);
            t->began = t->moved = false;
         }
      }
   } else if (dropped) {
      /* Events were lost: let go of every contact. */
      for (int i = 0; i < MAX_SLOTS; i++) {
         if (d->slots[i].id >= 0 && d->kind == TOUCH && !d->slots[i].began)
            touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, i, &d->slots[i]);
         d->slots[i].id = -1;
         d->slots[i].began = d->slots[i].moved = false;
      }
      d->pair = false;
   }
}
