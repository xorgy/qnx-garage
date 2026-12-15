/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screen-input's keyboards: what keys are (their scan codes, caps and
 * symbols, in the host's layout or a US one), modifiers and locks, and key
 * repeat.  See input.c.
 */

#include <stdio.h>

#include <sys/keycodes.h>

#include "input.h"

/* An evdev key: its USB HID usage (Screen's scan code), and its cap and
 * symbols in a US layout: unshifted (the cap too) and shifted, or a
 * special key.
 */
struct key {
   uint8_t usage;
   uint32_t cap, shifted;
   uint32_t numlock; /* keypad keys: with Num Lock on */
};

#define K(code, usage, cap, shifted) [code] = {usage, cap, shifted, 0}
#define KP(code, usage, cap, num) [code] = {usage, cap, cap, num}
#define FN(code, usage, n)                                                   \
   [code] = {usage, KEYCODE_PC_KEYS + 0xbd + (n), KEYCODE_PC_KEYS + 0xbd + (n), 0}
static const struct key keys[256] = {
   K(1, 0x29, KEYCODE_ESCAPE, KEYCODE_ESCAPE),
   K(2, 0x1e, '1', '!'), K(3, 0x1f, '2', '@'), K(4, 0x20, '3', '#'), K(5, 0x21, '4', '$'),
   K(6, 0x22, '5', '%'), K(7, 0x23, '6', '^'), K(8, 0x24, '7', '&'), K(9, 0x25, '8', '*'),
   K(10, 0x26, '9', '('), K(11, 0x27, '0', ')'), K(12, 0x2d, '-', '_'), K(13, 0x2e, '=', '+'),
   K(14, 0x2a, KEYCODE_BACKSPACE, KEYCODE_BACKSPACE), K(15, 0x2b, KEYCODE_TAB, KEYCODE_BACK_TAB),
   K(16, 0x14, 'q', 'Q'), K(17, 0x1a, 'w', 'W'), K(18, 0x08, 'e', 'E'), K(19, 0x15, 'r', 'R'),
   K(20, 0x17, 't', 'T'), K(21, 0x1c, 'y', 'Y'), K(22, 0x18, 'u', 'U'), K(23, 0x0c, 'i', 'I'),
   K(24, 0x12, 'o', 'O'), K(25, 0x13, 'p', 'P'), K(26, 0x2f, '[', '{'), K(27, 0x30, ']', '}'),
   K(28, 0x28, KEYCODE_RETURN, KEYCODE_RETURN), K(29, 0xe0, KEYCODE_LEFT_CTRL, KEYCODE_LEFT_CTRL),
   K(30, 0x04, 'a', 'A'), K(31, 0x16, 's', 'S'), K(32, 0x07, 'd', 'D'), K(33, 0x09, 'f', 'F'),
   K(34, 0x0a, 'g', 'G'), K(35, 0x0b, 'h', 'H'), K(36, 0x0d, 'j', 'J'), K(37, 0x0e, 'k', 'K'),
   K(38, 0x0f, 'l', 'L'), K(39, 0x33, ';', ':'), K(40, 0x34, '\'', '"'), K(41, 0x35, '`', '~'),
   K(42, 0xe1, KEYCODE_LEFT_SHIFT, KEYCODE_LEFT_SHIFT), K(43, 0x31, '\\', '|'),
   K(44, 0x1d, 'z', 'Z'), K(45, 0x1b, 'x', 'X'), K(46, 0x06, 'c', 'C'), K(47, 0x19, 'v', 'V'),
   K(48, 0x05, 'b', 'B'), K(49, 0x11, 'n', 'N'), K(50, 0x10, 'm', 'M'), K(51, 0x36, ',', '<'),
   K(52, 0x37, '.', '>'), K(53, 0x38, '/', '?'),
   K(54, 0xe5, KEYCODE_RIGHT_SHIFT, KEYCODE_RIGHT_SHIFT),
   K(55, 0x55, KEYCODE_KP_MULTIPLY, KEYCODE_KP_MULTIPLY),
   K(56, 0xe2, KEYCODE_LEFT_ALT, KEYCODE_LEFT_ALT), K(57, 0x2c, ' ', ' '),
   K(58, 0x39, KEYCODE_CAPS_LOCK, KEYCODE_CAPS_LOCK),
   FN(59, 0x3a, 1), FN(60, 0x3b, 2), FN(61, 0x3c, 3), FN(62, 0x3d, 4), FN(63, 0x3e, 5),
   FN(64, 0x3f, 6), FN(65, 0x40, 7), FN(66, 0x41, 8), FN(67, 0x42, 9), FN(68, 0x43, 10),
   K(69, 0x53, KEYCODE_NUM_LOCK, KEYCODE_NUM_LOCK),
   K(70, 0x47, KEYCODE_SCROLL_LOCK, KEYCODE_SCROLL_LOCK),
   KP(71, 0x5f, KEYCODE_KP_HOME, '7'), KP(72, 0x60, KEYCODE_KP_UP, '8'),
   KP(73, 0x61, KEYCODE_KP_PG_UP, '9'), K(74, 0x56, KEYCODE_KP_MINUS, KEYCODE_KP_MINUS),
   KP(75, 0x5c, KEYCODE_KP_LEFT, '4'), KP(76, 0x5d, KEYCODE_KP_FIVE, '5'),
   KP(77, 0x5e, KEYCODE_KP_RIGHT, '6'), K(78, 0x57, KEYCODE_KP_PLUS, KEYCODE_KP_PLUS),
   KP(79, 0x59, KEYCODE_KP_END, '1'), KP(80, 0x5a, KEYCODE_KP_DOWN, '2'),
   KP(81, 0x5b, KEYCODE_KP_PG_DOWN, '3'), KP(82, 0x62, KEYCODE_KP_INSERT, '0'),
   KP(83, 0x63, KEYCODE_KP_DELETE, '.'),
   K(85, 0x94, 0, 0), /* zenkaku/hankaku */
   K(86, 0x64, '\\', '|'), /* (the 102nd key) */
   FN(87, 0x44, 11), FN(88, 0x45, 12),
   K(89, 0x87, '\\', '_'), /* ro */
   K(92, 0x8a, 0, 0), K(93, 0x88, 0, 0), K(94, 0x8b, 0, 0), /* henkan, kana, muhenkan */
   K(96, 0x58, KEYCODE_KP_ENTER, KEYCODE_KP_ENTER),
   K(97, 0xe4, KEYCODE_RIGHT_CTRL, KEYCODE_RIGHT_CTRL),
   K(98, 0x54, KEYCODE_KP_DIVIDE, KEYCODE_KP_DIVIDE), K(99, 0x46, KEYCODE_PRINT, KEYCODE_SYSREQ),
   K(100, 0xe6, KEYCODE_RIGHT_ALT, KEYCODE_RIGHT_ALT),
   K(102, 0x4a, KEYCODE_HOME, KEYCODE_HOME), K(103, 0x52, KEYCODE_UP, KEYCODE_UP),
   K(104, 0x4b, KEYCODE_PG_UP, KEYCODE_PG_UP), K(105, 0x50, KEYCODE_LEFT, KEYCODE_LEFT),
   K(106, 0x4f, KEYCODE_RIGHT, KEYCODE_RIGHT), K(107, 0x4d, KEYCODE_END, KEYCODE_END),
   K(108, 0x51, KEYCODE_DOWN, KEYCODE_DOWN), K(109, 0x4e, KEYCODE_PG_DOWN, KEYCODE_PG_DOWN),
   K(110, 0x49, KEYCODE_INSERT, KEYCODE_INSERT), K(111, 0x4c, KEYCODE_DELETE, KEYCODE_DELETE),
   K(113, 0x7f, KEYCODE_MUTE, KEYCODE_MUTE), K(114, 0x81, KEYCODE_VOLUME_DOWN, KEYCODE_VOLUME_DOWN),
   K(115, 0x80, KEYCODE_VOLUME_UP, KEYCODE_VOLUME_UP), K(116, 0x66, KEYCODE_POWER, KEYCODE_POWER),
   K(117, 0x67, '=', '='), K(119, 0x48, KEYCODE_PAUSE, KEYCODE_BREAK),
   K(121, 0x85, ',', ','), /* the keypad's comma */
   K(122, 0x90, 0, 0), K(123, 0x91, 0, 0), /* hangeul, hanja */
   K(124, 0x89, '\\', '|'), /* yen */
   K(125, 0xe3, KEYCODE_LEFT_HYPER, KEYCODE_LEFT_HYPER),
   K(126, 0xe7, KEYCODE_RIGHT_HYPER, KEYCODE_RIGHT_HYPER),
   K(127, 0x65, KEYCODE_MENU, KEYCODE_MENU),
   FN(183, 0x68, 13), FN(184, 0x69, 14), FN(185, 0x6a, 15), FN(186, 0x6b, 16),
   FN(187, 0x6c, 17), FN(188, 0x6d, 18), FN(189, 0x6e, 19), FN(190, 0x6f, 20),
   FN(191, 0x70, 21), FN(192, 0x71, 22), FN(193, 0x72, 23), FN(194, 0x73, 24),
};
#undef K
#undef KP
#undef FN

/* An X11 keysym (as QEMU gives them) as Screen's symbol or cap: a
 * character's code point, or one of sys/keycodes.h's KEYCODE_*; 0 if none.
 */
static uint32_t
screen_sym(uint32_t keysym)
{
   if ((keysym >= 0x20 && keysym <= 0x7e) || (keysym >= 0xa0 && keysym <= 0xff))
      return keysym;
   if ((keysym & 0xff000000) == 0x01000000)
      return keysym & 0xffffff;
   if (keysym >= 0xffb0 && keysym <= 0xffb9) /* the keypad's digits */
      return '0' + (keysym - 0xffb0);
   switch (keysym) {
   case 0xffae: return '.'; /* KP_Decimal */
   case 0xffac: return ','; /* KP_Separator */
   case 0xff80: return ' '; /* KP_Space */
   case 0xffbd: return '='; /* KP_Equal */
   /* the keypad without Num Lock: Screen names those keys by their digits */
   case 0xff95: return KEYCODE_KP_HOME;
   case 0xff96: return KEYCODE_KP_LEFT;
   case 0xff97: return KEYCODE_KP_UP;
   case 0xff98: return KEYCODE_KP_RIGHT;
   case 0xff99: return KEYCODE_KP_DOWN;
   case 0xff9a: return KEYCODE_KP_PG_UP;
   case 0xff9b: return KEYCODE_KP_PG_DOWN;
   case 0xff9c: return KEYCODE_KP_END;
   case 0xff9d: return KEYCODE_KP_FIVE;
   case 0xff9e: return KEYCODE_KP_INSERT;
   case 0xff9f: return KEYCODE_KP_DELETE;
   case 0xffeb: return KEYCODE_LEFT_HYPER;  /* Super_L */
   case 0xffec: return KEYCODE_RIGHT_HYPER; /* Super_R */
   case 0xfe20: return KEYCODE_BACK_TAB;    /* ISO_Left_Tab */
   case 0xfe03: return KEYCODE_RIGHT_ALT;   /* ISO_Level3_Shift (AltGr) */
   case 0x1008ff11: return KEYCODE_VOLUME_DOWN;
   case 0x1008ff12: return KEYCODE_MUTE;
   case 0x1008ff13: return KEYCODE_VOLUME_UP;
   case 0x1008ff14: return KEYCODE_PLAY_PAUSE;
   case 0x1008ff15: return KEYCODE_STOP;
   case 0x1008ff2a: return KEYCODE_POWER;
   case 0x1008ff2f: return KEYCODE_SLEEP;
   }
   /* (sys/keycodes.h's are X11's of the 0xffxx block, at 0xf0xx) */
   if ((keysym & 0xffffff00) == 0xff00)
      return KEYCODE_PC_KEYS + (keysym & 0xff);
   return 0;
}

/* Key repeat: the key held, of which keyboard, and when it repeats next. */
int repeat_delay_ms = 600, repeat_rate = 25;
static struct device *repeat_dev;
static int repeat_code;
static uint64_t repeat_next_ns;

/* The modifier (KEYMOD_*) a key of that cap holds, if one. */
static int
modifier_of(uint32_t cap)
{
   switch (cap) {
   case KEYCODE_LEFT_SHIFT:
   case KEYCODE_RIGHT_SHIFT:
      return KEYMOD_SHIFT;
   case KEYCODE_LEFT_CTRL:
   case KEYCODE_RIGHT_CTRL:
      return KEYMOD_CTRL;
   case KEYCODE_LEFT_ALT:
      return KEYMOD_ALT;
   case KEYCODE_RIGHT_ALT:
      return KEYMOD_ALTGR;
   default:
      return 0;
   }
}

/* The keyboards' modifiers and locks, together. */
static void
update_modifiers(const struct device *devices, int n)
{
   int mods = 0;
   for (int i = 0; i < n; i++)
      mods |= devices[i].mods | devices[i].locks;
   modifiers = mods;
}

/* The modifiers the keyboard's held keys hold (of both Shifts, say, either
 * may be let go of first).
 */
static int
held_modifiers(const struct device *d)
{
   int mods = 0;
   for (int code = 0; code < (int)ARRAY_SIZE(keys); code++)
      if (d->down[code / 8] & (1 << (code % 8)))
         mods |= modifier_of(d->down_cap[code]);
   return mods;
}

static void
key_inject(const struct device *d, int code, uint32_t cap, uint32_t sym, bool down, bool repeat)
{
   int flags = (down ? SCREEN_FLAG_KEY_DOWN : 0) | (repeat ? SCREEN_FLAG_KEY_REPEAT : 0) |
               SCREEN_FLAG_SCAN_VALID;
   if (cap)
      flags |= SCREEN_FLAG_CAP_VALID;
   if (sym)
      flags |= SCREEN_FLAG_SYM_VALID;
   const int scan = keys[code].usage, cap_i = (int)cap, sym_i = (int)sym;
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_FLAGS, &flags);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SCAN, &scan);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_KEY_CAP, &cap_i);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SYM, &sym_i);
   inject(key_ev, d, SCREEN_EVENT_KEYBOARD);
   if (verbose)
      printf("key %d: scan 0x%02x cap 0x%x sym 0x%x %s, modifiers 0x%x\n", code, scan, cap, sym,
             repeat ? "repeat" : down ? "down" : "up", modifiers);
}

static void
key_event(struct device *d, struct device *devices, int n, int code, int value)
{
   const uint32_t keysym = d->keysym, keycap = d->keycap;
   d->keysym = d->keycap = 0;
   /* (QEMU's keys don't repeat: ours do) */
   if (code < 0 || code >= (int)ARRAY_SIZE(keys) || !keys[code].usage || value == 2)
      return;
   const struct key *k = &keys[code];
   const bool down = value != 0;
   if (!down && !(d->down[code / 8] & (1 << (code % 8))))
      return;

   /* What the key is: as the host's layout has it, where QEMU says; as
    * it was pressed, for a release.
    */
   uint32_t cap = k->cap, sym;
   if (!down) {
      cap = d->down_cap[code];
      sym = d->down_sym[code];
   } else if (d->keysyms && (keysym || keycap)) {
      if (screen_sym(keycap))
         cap = screen_sym(keycap);
      sym = screen_sym(keysym);
   } else {
      /* A US layout's: shifted (letters by Caps Lock too), or Num Lock's. */
      bool shift = modifiers & KEYMOD_SHIFT;
      if (k->cap >= 'a' && k->cap <= 'z' && (modifiers & KEYMOD_CAPS_LOCK))
         shift = !shift;
      sym = shift ? k->shifted : k->cap;
      if (k->numlock && (modifiers & KEYMOD_NUM_LOCK) && !(modifiers & KEYMOD_SHIFT))
         sym = k->numlock;
   }
   const int mod = modifier_of(cap);
   if (down) {
      d->down[code / 8] |= 1 << (code % 8);
      d->down_cap[code] = cap;
      d->down_sym[code] = sym;
   } else {
      d->down[code / 8] &= ~(1 << (code % 8));
   }

   /* The modifiers with the key's: Screen takes a key event's as what's
    * held from then on (its pointer events have them).  (Where QEMU's
    * keyboard says the locks, they follow the host's.)
    */
   if (mod)
      d->mods = held_modifiers(d);
   if (down && !d->locks_said) {
      if (cap == KEYCODE_CAPS_LOCK)
         d->locks ^= KEYMOD_CAPS_LOCK;
      else if (cap == KEYCODE_NUM_LOCK)
         d->locks ^= KEYMOD_NUM_LOCK;
      else if (cap == KEYCODE_SCROLL_LOCK)
         d->locks ^= KEYMOD_SCROLL_LOCK;
   }
   update_modifiers(devices, n);
   key_inject(d, code, cap, sym, down, false);

   /* The newest key held repeats (not a modifier or lock). */
   const bool repeats = !mod && cap != KEYCODE_CAPS_LOCK && cap != KEYCODE_NUM_LOCK &&
                        cap != KEYCODE_SCROLL_LOCK;
   if (down && repeats && repeat_rate > 0) {
      repeat_dev = d;
      repeat_code = code;
      repeat_next_ns = now_ns() + (uint64_t)repeat_delay_ms * 1000000u;
   } else if (!down && repeat_dev == d && repeat_code == code) {
      repeat_dev = NULL;
   }
}

int
key_repeat(void)
{
   if (!repeat_dev)
      return -1;
   const uint64_t t = now_ns(), period = 1000000000u / (unsigned)repeat_rate;
   if (t >= repeat_next_ns) {
      const int code = repeat_code;
      key_inject(repeat_dev, code, repeat_dev->down_cap[code], repeat_dev->down_sym[code], true,
                 true);
      repeat_next_ns += period;
      if (repeat_next_ns <= t)
         repeat_next_ns = t + period;
   }
   return (int)((repeat_next_ns - t + 999999) / 1000000);
}

/* Events were lost: let go of what the keyboard held. */
static void
keys_dropped(struct device *d, struct device *devices, int n)
{
   for (int code = 0; code < (int)ARRAY_SIZE(keys); code++)
      if (d->down[code / 8] & (1 << (code % 8)))
         key_event(d, devices, n, code, 0);
   d->mods = 0;
   update_modifiers(devices, n);
}

void
keyboard_event(struct device *d, struct device *devices, int n,
               const struct vinput_qnx_event *e)
{
   const int value = (int)e->value;
   const bool dropped = e->type == EV_SYN && e->code == SYN_DROPPED;
   if (e->type == EV_MSC && e->code == MSC_QEMU_KEYSYM) {
      d->keysym = (uint32_t)value;
   } else if (e->type == EV_MSC && e->code == MSC_QEMU_KEYCAP) {
      d->keycap = (uint32_t)value;
   } else if (e->type == EV_KEY) {
      key_event(d, devices, n, e->code, value);
   } else if (e->type == EV_LED) {
      static const int locks[] = {[LED_NUML] = KEYMOD_NUM_LOCK,
                                  [LED_CAPSL] = KEYMOD_CAPS_LOCK,
                                  [LED_SCROLLL] = KEYMOD_SCROLL_LOCK};
      if (e->code < ARRAY_SIZE(locks)) {
         d->locks = value ? d->locks | locks[e->code] : d->locks & ~locks[e->code];
         d->locks_said = true;
         update_modifiers(devices, n);
         if (verbose)
            printf("locks: modifiers 0x%x\n", modifiers);
      }
   } else if (dropped) {
      keys_dropped(d, devices, n);
   }
}
