/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * blobshare: tests devg-virtgpu's shared blobs (DCMD_VIRTGPU_EXPORT,
 * DCMD_VIRTGPU_IMPORT).  Two contexts (opens): the first makes a mappable
 * blob (Venus's host shared memory: no Venus commands needed) and writes a
 * pattern in it, exports it; the second imports it, reads the pattern and
 * writes its own; the first closes its blob, and the second still reads
 * and writes it.  Then the blob's file (DCMD_VIRTGPU_BIND): a child
 * process given it (as an inherited file descriptor) imports the blob by
 * it, and the blob lasts as long as the file.  Exits 0 if all of that
 * holds.
 */

#include <devctl.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#include "virtgpu_qnx.h"

#define CAPSET_VENUS 4
#define SIZE (256u << 10)

static int
check(const char *what, int ret)
{
   if (ret) {
      fprintf(stderr, "%s: %s\n", what, strerror(ret));
      exit(1);
   }
   return ret;
}

static int
context(void)
{
   const int fd = open(VIRTGPU_QNX_PATH, O_RDWR);
   if (fd < 0) {
      perror(VIRTGPU_QNX_PATH);
      exit(1);
   }
   struct virtgpu_qnx_context_init init = {.capset_id = CAPSET_VENUS, .num_rings = 1};
   strcpy(init.name, "blobshare");
   check("context init", devctl(fd, DCMD_VIRTGPU_CONTEXT_INIT, &init, sizeof(init), NULL));
   return fd;
}

static uint32_t *
map(int fd, uint32_t handle)
{
   struct virtgpu_qnx_map m = {.handle = handle};
   check("map", devctl(fd, DCMD_VIRTGPU_MAP, &m, sizeof(m), NULL));
   void *p = mmap_handle(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, (shm_handle_t)m.shm_handle, 0);
   if (p == MAP_FAILED) {
      perror("mmap_handle");
      exit(1);
   }
   return p;
}

static bool
holds(const uint32_t *p, uint32_t seed)
{
   for (uint32_t i = 0; i < SIZE / 4; i += 997)
      if (p[i] != seed + i)
         return false;
   return true;
}

static void
fill(uint32_t *p, uint32_t seed)
{
   for (uint32_t i = 0; i < SIZE / 4; i += 997)
      p[i] = seed + i;
}

int
main(void)
{
   const int a = context(), b = context();

   struct virtgpu_qnx_create_blob blob = {
      .blob_mem = VIRTGPU_QNX_BLOB_MEM_HOST3D,
      /* as Venus makes its host shared memory: mappable only */
      .blob_flags = VIRTGPU_QNX_BLOB_FLAG_USE_MAPPABLE,
      .size = SIZE,
   };
   check("create blob", devctl(a, DCMD_VIRTGPU_CREATE_BLOB, &blob, sizeof(blob), NULL));
   uint32_t *pa = map(a, blob.handle);
   fill(pa, 0x1000);

   struct virtgpu_qnx_export ex = {.handle = blob.handle};
   check("export", devctl(a, DCMD_VIRTGPU_EXPORT, &ex, sizeof(ex), NULL));
   struct virtgpu_qnx_export again = {.handle = blob.handle};
   check("export again", devctl(a, DCMD_VIRTGPU_EXPORT, &again, sizeof(again), NULL));
   printf("blob %u (res %u) exported as %016" PRIx64 "%s\n", blob.handle, blob.res_id, ex.token,
          again.token == ex.token ? ", the same twice" : ", but differently the second time");

   struct virtgpu_qnx_import bad = {.token = ex.token ^ 1};
   const int bad_ret = devctl(b, DCMD_VIRTGPU_IMPORT, &bad, sizeof(bad), NULL);
   printf("a wrong token: %s\n", bad_ret ? strerror(bad_ret) : "imported (wrong)");

   struct virtgpu_qnx_import im = {.token = ex.token};
   check("import", devctl(b, DCMD_VIRTGPU_IMPORT, &im, sizeof(im), NULL));
   struct virtgpu_qnx_import im2 = {.token = ex.token};
   check("import again", devctl(b, DCMD_VIRTGPU_IMPORT, &im2, sizeof(im2), NULL));
   printf("imported: blob %u (res %u, %" PRIu64 " bytes, flags 0x%x)%s\n", im.handle, im.res_id, im.size,
          im.blob_flags, im2.handle == im.handle ? ", the same blob again" : ", another blob (wrong)");

   uint32_t *pb = map(b, im.handle);
   const bool seen = holds(pb, 0x1000);
   fill(pb, 0x2000);
   const bool seen_back = holds(pa, 0x2000);
   printf("the importer reads the exporter's pattern: %s; and the exporter the importer's: %s\n",
          seen ? "yes" : "NO", seen_back ? "yes" : "NO");

   munmap(pa, SIZE);
   struct virtgpu_qnx_handle close_a = {.handle = blob.handle};
   check("close", devctl(a, DCMD_VIRTGPU_CLOSE, &close_a, sizeof(close_a), NULL));
   fill(pb, 0x3000);
   const bool after = holds(pb, 0x3000);
   struct virtgpu_qnx_resource_info info = {.handle = im.handle};
   const int info_ret = devctl(b, DCMD_VIRTGPU_RESOURCE_INFO, &info, sizeof(info), NULL);
   printf("after the exporter closes it, the importer's still works: %s (res %u: %s)\n", after ? "yes" : "NO",
          info.res_id, info_ret ? strerror(info_ret) : "there");

   /* The blob's file. */
   const int file = open(VIRTGPU_QNX_PATH, O_RDWR);
   struct virtgpu_qnx_bound bind = {.token = ex.token};
   check("bind", devctl(file, DCMD_VIRTGPU_BIND, &bind, sizeof(bind), NULL));
   struct virtgpu_qnx_bound bad_bind = {.token = ex.token};
   const int rebind_ret = devctl(file, DCMD_VIRTGPU_BIND, &bad_bind, sizeof(bad_bind), NULL);
   munmap(pb, SIZE);
   struct virtgpu_qnx_handle close_b = {.handle = im.handle};
   check("close", devctl(b, DCMD_VIRTGPU_CLOSE, &close_b, sizeof(close_b), NULL));
   const pid_t child = fork();
   if (!child) {
      /* Only the file: what is it, and its blob. */
      struct virtgpu_qnx_bound bound;
      check("bound", devctl(file, DCMD_VIRTGPU_BOUND, &bound, sizeof(bound), NULL));
      const int c = context();
      struct virtgpu_qnx_import ci = {.token = bound.token};
      check("import by the file", devctl(c, DCMD_VIRTGPU_IMPORT, &ci, sizeof(ci), NULL));
      uint32_t *pc = map(c, ci.handle);
      const bool kept = holds(pc, 0x3000);
      printf("a child, with the file only: res %u, %" PRIu64 " bytes; imported, it reads the pattern: %s\n",
             bound.res_id, bound.size, kept ? "yes" : "NO");
      fflush(stdout);
      _exit(kept && bound.token == ex.token && bound.res_id == blob.res_id ? 0 : 1);
   }
   int status = 1;
   waitpid(child, &status, 0);
   close(file);
   struct virtgpu_qnx_import gone = {.token = ex.token};
   const int gone_ret = devctl(b, DCMD_VIRTGPU_IMPORT, &gone, sizeof(gone), NULL);
   printf("binding twice: %s; after the file is closed too, the blob: %s\n",
          rebind_ret ? strerror(rebind_ret) : "bound (wrong)", gone_ret == ENOENT ? "gone" : "still there (wrong)");

   const bool ok = again.token == ex.token && bad_ret && im2.handle == im.handle && seen && seen_back && after &&
                   !info_ret && rebind_ret && WIFEXITED(status) && !WEXITSTATUS(status) && gone_ret == ENOENT;
   printf("%s\n", ok ? "ok" : "FAILED");
   return ok ? 0 : 1;
}
