/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */

#ifndef VGQ_LOG_H
#define VGQ_LOG_H

#include <stdio.h>

/* 0: errors, 1: also information, 2: also every device command. */
extern int log_verbosity;

/* The program's name, before each message. */
#ifndef LOG_NAME
#define LOG_NAME "devg-virtgpu"
#endif

#define log_err(fmt, ...) fprintf(stderr, LOG_NAME ": " fmt "\n", ##__VA_ARGS__)
/* For what can go on and on (a client's mistakes, or the device's): logs the
 * 1st, 2nd, 4th, 8th... time it happens here, with the count.
 */
#define log_err_counted(fmt, ...)                                            \
   do {                                                                      \
      static unsigned count_;                                                \
      const unsigned n_ = __atomic_add_fetch(&count_, 1, __ATOMIC_RELAXED);  \
      if (!(n_ & (n_ - 1)))                                                  \
         fprintf(stderr, LOG_NAME ": " fmt " (%u so far)\n",                 \
                 ##__VA_ARGS__, n_);                                         \
   } while (0)
#define log_info(fmt, ...)                                                   \
   do {                                                                      \
      if (log_verbosity >= 1)                                                \
         fprintf(stderr, LOG_NAME ": " fmt "\n", ##__VA_ARGS__);          \
   } while (0)
#define log_dbg(fmt, ...)                                                    \
   do {                                                                      \
      if (log_verbosity >= 2)                                                \
         fprintf(stderr, LOG_NAME ": " fmt "\n", ##__VA_ARGS__);          \
   } while (0)

#endif
