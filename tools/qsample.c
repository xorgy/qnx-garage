/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * qsample PID TID PERIOD_US SECONDS: samples a thread of a process, every
 * PERIOD_US microseconds for SECONDS seconds, for where it spends its time
 * (QNX has no sampling profiler to hand).  Each sample stops the process
 * for a moment (through procfs, as a debugger does: a running thread's
 * registers are only current then), reads the thread's state, instruction
 * pointer and the top of its stack, and lets it run again.  Each is a line:
 *
 *   <CLOCK_MONOTONIC ns> <state> <ip> <128 stack words, hex>
 *
 * The stack words hold the return addresses of the calls under way: a
 * script on the host can tell them from the rest by the process' memory map
 * (pidin -p PID mem) and symbolize them.
 */

#include <devctl.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/procfs.h>
#include <time.h>
#include <unistd.h>

#define STACK_WORDS 128

static uint64_t
now_ns(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

int
main(int argc, char **argv)
{
   if (argc != 5) {
      fprintf(stderr, "usage: %s PID TID PERIOD_US SECONDS\n", argv[0]);
      return 2;
   }
   const pid_t pid = (pid_t)atoi(argv[1]);
   const pthread_t tid = (pthread_t)atoi(argv[2]);
   const uint64_t period = strtoull(argv[3], NULL, 0) * 1000u;
   const uint64_t end = now_ns() + strtoull(argv[4], NULL, 0) * 1000000000u;

   char path[64];
   snprintf(path, sizeof(path), "/proc/%d/as", (int)pid);
   const int fd = open(path, O_RDWR);
   if (fd < 0) {
      perror(path);
      return 1;
   }

   unsigned long n = 0;
   for (uint64_t next = now_ns(); next < end; next += period) {
      uint64_t t;
      while ((t = now_ns()) < next) {
         const struct timespec d = {0, (long)(next - t)};
         nanosleep(&d, NULL);
      }
      procfs_status st;
      int r = devctl(fd, DCMD_PROC_STOP, &st, sizeof(st), NULL);
      if (r) {
         fprintf(stderr, "stop: %s\n", strerror(r));
         break;
      }
      memset(&st, 0, sizeof(st));
      st.tid = tid;
      r = devctl(fd, DCMD_PROC_TIDSTATUS, &st, sizeof(st), NULL);
      uint64_t stack[STACK_WORDS] = {0};
      if (!r)
         pread(fd, stack, sizeof(stack), (off_t)st.sp);
      procfs_run run;
      memset(&run, 0, sizeof(run));
      devctl(fd, DCMD_PROC_RUN, &run, sizeof(run), NULL);
      if (r) {
         fprintf(stderr, "thread %d: %s\n", (int)tid, strerror(r));
         break;
      }
      printf("%" PRIu64 " %u %" PRIx64, t, (unsigned)st.state, (uint64_t)st.ip);
      for (int i = 0; i < STACK_WORDS; i++)
         printf(" %" PRIx64, stack[i]);
      printf("\n");
      n++;
   }
   fprintf(stderr, "%lu samples\n", n);
   return 0;
}
