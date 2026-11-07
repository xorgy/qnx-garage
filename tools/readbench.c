/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * readbench FILE SIZE COUNT [SPAN]: COUNT random reads of SIZE bytes (at
 * multiples of SIZE, within the first SPAN bytes, default all of FILE),
 * from a fixed seed: their latency and throughput.
 */
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec * 1e-9; }
int main(int argc, char **argv) {
   if (argc < 4) { fprintf(stderr, "usage: %s FILE SIZE COUNT [SPAN]\n", argv[0]); return 2; }
   int fd = open(argv[1], O_RDONLY);
   if (fd < 0) { perror(argv[1]); return 1; }
   size_t sz = strtoul(argv[2], 0, 0), n = strtoul(argv[3], 0, 0);
   off_t span = argc > 4 ? strtoull(argv[4], 0, 0) : lseek(fd, 0, SEEK_END);
   char *buf = aligned_alloc(4096, sz);
   srand(2);
   double t0 = now();
   for (size_t i = 0; i < n; i++) {
      off_t at = (((off_t)rand() << 20 ^ rand()) % (span / sz)) * sz;
      if (pread(fd, buf, sz, at) != (ssize_t)sz) { perror("pread"); return 1; }
   }
   double t = now() - t0;
   printf("%s: %zu KiB reads: %.0f us each, %.0f MB/s\n", argv[1], sz >> 10, t * 1e6 / n, n * sz / t / 1e6);
   return 0;
}
