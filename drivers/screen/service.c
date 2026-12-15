/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * See service.h.
 */

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/neutrino.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "service.h"

#define SCREEN_PATH "/dev/screen"
#define RETRY_MS 250

/* Screen's process, and an open of its path of our own: a connection to that
 * process, on which messages fail for good once it has exited, whatever
 * serves the path by then.  0 and -1 where they can't tell.
 */
static pid_t screen_pid;
static int screen_fd = -1;

/* Opens Screen's path, for screen_gone(). */
static void
open_screen(void)
{
   if (screen_fd >= 0)
      close(screen_fd);
   screen_pid = 0;
   /* (a directory: opening it to write fails) */
   screen_fd = open(SCREEN_PATH, O_RDONLY | O_CLOEXEC);
   struct _server_info info;
   if (screen_fd >= 0 && ConnectServerInfo(0, screen_fd, &info) == screen_fd && info.pid > 1)
      screen_pid = info.pid;
   struct stat st;
   if (screen_fd >= 0 && fstat(screen_fd, &st)) {
      close(screen_fd); /* (it doesn't answer that while it runs) */
      screen_fd = -1;
   }
}

bool
screen_connect(const char *name, int type, int seconds, screen_context_t *ctx,
               bool *waited)
{
   unsigned tries = 0;
   struct timespec start, now;
   clock_gettime(CLOCK_MONOTONIC, &start);
   for (;;) {
      open_screen();
      const char *why;
      if (screen_create_context(ctx, type)) {
         why = strerror(errno);
      } else {
         int count = 0;
         if (screen_get_context_property_iv(*ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &count)) {
            why = strerror(errno);
         } else if (count < 1) {
            why = "it has no display";
         } else {
            if (!screen_pid && screen_fd < 0)
               open_screen(); /* (it came after the open above) */
            if (waited)
               *waited = tries > 0;
            return true;
         }
         screen_destroy_context(*ctx);
      }
      *ctx = NULL;
      clock_gettime(CLOCK_MONOTONIC, &now);
      if (seconds > 0 && now.tv_sec - start.tv_sec >= seconds) {
         fprintf(stderr, "%s: no Screen in %d s (is it running?): %s\n", name, seconds, why);
         return false;
      }
      if (log_now(&tries))
         fprintf(stderr, "%s: waiting for Screen: %s\n", name, why);
      usleep(RETRY_MS * 1000);
   }
}

bool
screen_gone(void)
{
   if (screen_pid && kill(screen_pid, 0) && errno == ESRCH)
      return true;
   struct stat st;
   return screen_fd >= 0 && fstat(screen_fd, &st) && (errno == EBADF || errno == ESRCH);
}
