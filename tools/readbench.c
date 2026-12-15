/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * readbench FILE SIZE COUNT [SPAN]: COUNT random reads of SIZE bytes (at
 * multiples of SIZE, within the first SPAN bytes, default all of FILE),
 * from a fixed seed: their latency and throughput.
 */

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

static double
now(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return t.tv_sec + t.tv_nsec * 1e-9;
}

int
main(int argc, char **argv)
{
   if (argc < 4) {
      fprintf(stderr, "usage: %s FILE SIZE COUNT [SPAN]\n", argv[0]);
      return 2;
   }
   const int fd = open(argv[1], O_RDONLY);
   if (fd < 0) {
      perror(argv[1]);
      return 1;
   }
   const size_t size = strtoul(argv[2], NULL, 0);
   const size_t count = strtoul(argv[3], NULL, 0);
   const off_t span = argc > 4 ? (off_t)strtoull(argv[4], NULL, 0)
                               : lseek(fd, 0, SEEK_END);
   if (!size || !count || span < 0 || (size_t)span < size) {
      fprintf(stderr, "%s: no reads of %zu bytes to do in %jd\n", argv[1], size,
              (intmax_t)span);
      return 1;
   }
   void *buf;
   const int err = posix_memalign(&buf, 4096, size);
   if (err) {
      fprintf(stderr, "a buffer of %zu bytes: %s\n", size, strerror(err));
      return 1;
   }

   srand(2);
   const double start = now();
   for (size_t i = 0; i < count; i++) {
      const off_t at = (((off_t)rand() << 20 ^ rand()) % (off_t)(span / size)) *
                       (off_t)size;
      const ssize_t n = pread(fd, buf, size, at);
      if (n != (ssize_t)size) {
         fprintf(stderr, "%s: read of %zu at %jd: %s\n", argv[1], size,
                 (intmax_t)at, n < 0 ? strerror(errno) : "came short");
         return 1;
      }
   }
   const double took = now() - start;
   printf("%s: %zu KiB reads: %.0f us each, %.0f MB/s\n", argv[1], size >> 10,
          took * 1e6 / count, count * (double)size / took / 1e6);
   return 0;
}
