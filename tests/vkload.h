/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Loads Vulkan entry points for the tests.  Before including this, define
 * INSTANCE_FUNCS(X) and DEVICE_FUNCS(X) to list the functions used.
 *
 * The functions come from libvulkan.so.1, the loader.  With VKTEST_ICD set
 * to a driver library, the driver is loaded directly through
 * vk_icdGetInstanceProcAddr instead, without a loader (QNX's own loader
 * only finds drivers through a running Screen server).
 */

#ifndef VKLOAD_H
#define VKLOAD_H

#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

#define DECLARE(name) static PFN_##name name;
INSTANCE_FUNCS(DECLARE)
DEVICE_FUNCS(DECLARE)
#undef DECLARE

static PFN_vkGetInstanceProcAddr get_instance_proc_addr;

static void *
must_resolve(void *fn, const char *name)
{
   if (!fn) {
      fprintf(stderr, "cannot resolve %s\n", name);
      exit(1);
   }
   return fn;
}

static void
load_global(void)
{
   const char *icd = getenv("VKTEST_ICD");
   void *lib = dlopen(icd ? icd : "libvulkan.so.1", RTLD_NOW | RTLD_LOCAL);
   if (!lib) {
      fprintf(stderr, "%s\n", dlerror());
      exit(1);
   }
   const char *gipa = icd ? "vk_icdGetInstanceProcAddr" : "vkGetInstanceProcAddr";
   get_instance_proc_addr =
      (PFN_vkGetInstanceProcAddr)must_resolve(dlsym(lib, gipa), gipa);
   vkCreateInstance = (PFN_vkCreateInstance)must_resolve(
      (void *)get_instance_proc_addr(NULL, "vkCreateInstance"),
      "vkCreateInstance");
}

static void
load_instance(VkInstance instance)
{
#define LOAD(name)                                                           \
   name = (PFN_##name)must_resolve(                                          \
      (void *)get_instance_proc_addr(instance, #name), #name);
   INSTANCE_FUNCS(LOAD)
#undef LOAD
}

static void
load_device(VkDevice dev)
{
#define LOAD(name)                                                           \
   name = (PFN_##name)must_resolve((void *)vkGetDeviceProcAddr(dev, #name),  \
                                   #name);
   DEVICE_FUNCS(LOAD)
#undef LOAD
}

#endif
