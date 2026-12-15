/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What screen-input and screen-wm share as services of Screen's: waiting
 * for it as they start (at boot, whichever starts first) and when it's
 * restarted, and telling that it went.
 */

#ifndef SERVICE_H
#define SERVICE_H

#include <stdbool.h>

#include <screen/screen.h>

/* Counts something that goes wrong again, and says whether to log it: the
 * 1st, 2nd, 4th, 8th... time.
 */
static inline bool
log_now(unsigned *count)
{
   const unsigned n = ++*count;
   return !(n & (n - 1));
}

/* How long the services wait by default, in seconds (-w). */
#define SERVICE_WAIT_S 60

/*
 * Makes a context of that type in Screen, waiting for Screen to run and to
 * have a display, at most that many seconds (0: forever); name is for the
 * log.  False, having said why, if it isn't there by then.  Whether it had
 * to wait (Screen started just now), in waited, if not NULL.
 */
bool screen_connect(const char *name, int type, int seconds, screen_context_t *ctx,
                    bool *waited);

/* Whether the Screen that the last screen_connect() found has exited (its
 * contexts are then no use): false too where that can't be told.
 */
bool screen_gone(void);

#endif /* SERVICE_H */
