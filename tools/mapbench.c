/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * mapbench [GIB [N]]: what a user-space pager's system calls cost.
 * Reserves GIB GiB of address space inaccessible, then maps 64 KiB slots
 * of a shared memory pool at N random chunks of it (timing the mmap()s as
 * the mappings grow in number), then times mprotect().
 */
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec * 1e-9; }
int main(int argc, char **argv) {
   size_t gib = argc > 1 ? strtoul(argv[1], 0, 0) : 120, n = argc > 2 ? strtoul(argv[2], 0, 0) : 200000;
   size_t size = gib << 30, chunk = 64 << 10, slots = 4096;
   double t0 = now();
   char *base = mmap(0, size, PROT_NONE, MAP_PRIVATE | MAP_ANON | MAP_LAZY, -1, 0);
   if (base == MAP_FAILED) { perror("reserve"); return 1; }
   printf("reserved %zu GiB in %.3f ms\n", gib, (now() - t0) * 1e3);
   int shm = shm_open(SHM_ANON, O_RDWR | O_CREAT, 0600);
   ftruncate(shm, slots * chunk);
   srand(1);
   size_t chunks = size / chunk;
   t0 = now();
   double t_last = t0;
   for (size_t i = 1; i <= n; i++) {
      size_t c = ((size_t)rand() << 16 ^ rand()) % chunks;
      if (mmap(base + c * chunk, chunk, PROT_READ, MAP_SHARED | MAP_FIXED, shm, (i % slots) * chunk) == MAP_FAILED) { perror("map"); return 1; }
      base[c * chunk] += 0; /* touch it */
      if ((i & (i - 1)) == 0 && i >= 1024) {
         double t = now();
         printf("%7zu mappings: %.1f us per map+touch (last %zu)\n", i, (t - t_last) * 1e6 / (i / 2), i / 2);
         t_last = t;
      }
   }
   t0 = now();
   for (int i = 0; i < 10000; i++) {
      size_t c = ((size_t)rand() << 16 ^ rand()) % chunks;
      mprotect(base + c * chunk, chunk, PROT_NONE);
   }
   printf("mprotect: %.1f us\n", (now() - t0) * 1e6 / 10000);
   return 0;
}
