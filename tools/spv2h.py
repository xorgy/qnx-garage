#!/usr/bin/env python3
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Compiles a GLSL shader with glslc into a C header with its SPIR-V words,
# named after the shader (blit.vert -> blit_vert_spv), for a Vulkan
# version (default vulkan1.3).
#
#   spv2h.py GLSLC SHADER OUTPUT [TARGET_ENV]
import os
import subprocess
import sys

glslc, shader, output = sys.argv[1:4]
target = sys.argv[4] if len(sys.argv) > 4 else 'vulkan1.3'
words = subprocess.run([glslc, '--target-env=' + target, '-mfmt=num', '-o', '-', shader],
                       check=True, capture_output=True, text=True).stdout
name = os.path.basename(shader).replace('.', '_') + '_spv'
with open(output, 'w') as f:
    f.write('static const uint32_t %s[] = {\n%s};\n' % (name, words))
