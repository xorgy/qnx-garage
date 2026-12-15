# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Drivers for QNX 8 guests of QEMU: see README.md.
#
#   source SDP/qnxsdp-env.sh
#   printf "[constants]\nqnx_target = '%s'\n" "$QNX_TARGET" > sdp.ini
#   meson setup build-x86_64 --cross-file sdp.ini --cross-file cross/x86_64-qnx800.ini
#   ninja -C build-x86_64

project('qnx-garage', 'c',
  version : '0.1',
  license : 'ISC',
  meson_version : '>= 1.1',
  default_options : ['c_std=c11', 'warning_level=2', 'buildtype=release',
                     'b_ndebug=if-release'])

cc = meson.get_compiler('c')
add_project_arguments(
  '-D_QNX_SOURCE',
  cc.get_supported_arguments([
    '-Wno-missing-field-initializers', '-Wno-unused-parameter',
    '-Wno-sign-compare', '-Werror=implicit-function-declaration',
    '-Werror=incompatible-pointer-types', '-Werror=format']),
  language : 'c')

dep_thread = dependency('threads')
dep_pci = cc.find_library('pci')

# The SDP's target directory (the cross files' sys_root).  QNX's compilers
# report no real library directories, so libraries are found in it.
qnx_target = meson.get_external_property('sys_root', '')
if qnx_target == ''
  error('the cross files need the SDP\'s target directory: see cross/x86_64-qnx800.ini')
endif
qnx_arch = host_machine.cpu_family() == 'aarch64' ? 'aarch64le' : host_machine.cpu_family()
qnx_libdir = qnx_target / qnx_arch / 'usr/lib'

# libfdt, linked statically so that images need not carry it.
dep_fdt_static = cc.find_library('fdt', static : true, dirs : [qnx_libdir])

inc = include_directories('include', 'lib/virtio')

# The virtio 1.x PCI transport the drivers share (with ECAM access where
# there is no PCI server).
libvirtio = static_library('virtio',
  files('lib/virtio/vpci.c', 'lib/virtio/virtq.c', 'lib/virtio/ecam.c'),
  c_args : ['-DLOG_NAME="virtio"'],
  include_directories : inc,
  dependencies : [dep_pci, dep_fdt_static])
dep_virtio = declare_dependency(link_with : libvirtio, include_directories : inc,
                                dependencies : [dep_thread, dep_pci, dep_fdt_static])

executable('devg-virtgpu',
  files('drivers/virtgpu/main.c', 'drivers/virtgpu/gpu.c',
        'drivers/virtgpu/edid.c'),
  c_args : ['-DLOG_NAME="devg-virtgpu"'],
  dependencies : dep_virtio,
  install : true, install_dir : get_option('sbindir'))

executable('devi-virtio-input',
  files('drivers/input/main.c'),
  c_args : ['-DLOG_NAME="devi-virtio-input"'],
  dependencies : dep_virtio,
  install : true, install_dir : get_option('sbindir'))

executable('displayinfo',
  files('tools/displayinfo.c'),
  include_directories : inc,
  install : true)

executable('devv-virtio-blk',
  files('drivers/blk/main.c'),
  c_args : ['-DLOG_NAME="devv-virtio-blk"'],
  dependencies : dep_virtio,
  install : true, install_dir : get_option('sbindir'))

# The codelab's driver (docs/codelab/README.md).
executable('devr-virtio-rng',
  files('docs/codelab/devr-virtio-rng.c'),
  c_args : ['-DLOG_NAME="devr-virtio-rng"'],
  dependencies : dep_virtio)

# Benchmarks, for what the system's I/O and memory calls cost.
foreach t : ['readbench', 'mapbench', 'qsample']
  executable(t, files('tools' / t + '.c'), install : true)
endforeach

# Tests of the drivers.
executable('blobshare', files('tools/blobshare.c'), include_directories : inc,
           install : true)
executable('screentest', files('tools/screentest.c'), include_directories : inc,
           dependencies : cc.find_library('screen', dirs : [qnx_libdir]),
           install : true)

# Screen on devg-virtgpu (docs/screen.md): the display driver (wfd-dlls),
# the allocator (alloc-config = virtgpu), and what they share.
qnx_lib = qnx_target / qnx_arch / 'lib'
dep_scrmem = cc.find_library('scrmem', dirs : [qnx_lib])
dep_memobj = cc.find_library('memobj', dirs : [qnx_lib])
libvirtgpu_screen = shared_library('virtgpu-screen',
  files('drivers/screen/virtgpu_screen.c'),
  include_directories : inc,
  dependencies : [dep_thread, cc.find_library('dl', required : false)],
  gnu_symbol_visibility : 'default',
  install : true)
shared_module('WFDvirtgpu',
  files('drivers/screen/wfd.c'),
  name_prefix : 'lib',
  include_directories : inc,
  link_with : libvirtgpu_screen,
  dependencies : dep_thread,
  gnu_symbol_visibility : 'hidden',
  install : true)
# The blitter's shaders, as headers of SPIR-V words (blit_vert_spv, ...).
glslc = find_program('glslc', native : true)
python = find_program('python3', native : true)
spv2h = files('tools/spv2h.py')
blit_shaders = []
foreach shader : ['blit.vert', 'blit.frag']
  blit_shaders += custom_target(shader + '.spv.h',
    input : 'drivers/screen/shaders' / shader,
    output : shader + '.spv.h',
    command : [python, spv2h, glslc, '@INPUT@', '@OUTPUT@'])
endforeach
shared_module('screen-virtgpu',
  files('drivers/screen/alloc.c', 'drivers/screen/blit.c') + blit_shaders,
  name_prefix : '',
  include_directories : inc,
  link_with : libvirtgpu_screen,
  dependencies : [dep_scrmem, dep_memobj],
  gnu_symbol_visibility : 'hidden',
  install : true)

# Screen's input from devi-virtio-input's devices.
executable('screen-input',
           files('drivers/screen/input.c', 'drivers/screen/input_keys.c',
                 'drivers/screen/input_touch.c', 'drivers/screen/service.c'),
           include_directories : inc,
           dependencies : [cc.find_library('screen', dirs : [qnx_libdir]), dep_thread],
           link_args : ['-lm'],
           install : true, install_dir : get_option('sbindir'))

# Screen following the host window: its window manager.
executable('screen-wm', files('drivers/screen/wm.c', 'drivers/screen/service.c'),
           include_directories : inc,
           dependencies : [cc.find_library('screen', dirs : [qnx_libdir]), dep_thread],
           install : true, install_dir : get_option('sbindir'))

# A test of the blitter, outside Screen.
executable('blittest', files('tools/blittest.c'),
           include_directories : [inc, include_directories('drivers/screen')],
           link_with : libvirtgpu_screen, install : true)

# Vulkan tests of Venus on devg-virtgpu (tests/), with the SDP's Vulkan
# headers.  They load libvulkan.so.1, or the driver itself (VKTEST_ICD),
# at run time.
test_shaders = []
foreach shader : ['compute.comp', 'triangle.vert', 'triangle.frag']
  test_shaders += custom_target(shader + '.spv.h',
    input : 'tests/shaders' / shader,
    output : shader + '.spv.h',
    command : [python, spv2h, glslc, '@INPUT@', '@OUTPUT@', 'vulkan1.1'])
endforeach
foreach t : ['vksmoke', 'vktriangle', 'vkdisplay', 'vkscreenbuf']
  executable(t, files('tests' / t + '.c'), test_shaders,
             link_args : ['-lm'],
             install : true)
endforeach
