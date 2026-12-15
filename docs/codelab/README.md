# Codelab: write a QNX 8 device driver, with no board

On most systems a device driver is part of the kernel: a mistake in it takes
the machine down, and you need special tools to see inside.  On QNX a driver
is a program.  You start it from a shell, print from it, kill it and start it
again, and everything else keeps running.

In this codelab you write one.  It serves `/dev/vrng0`, random bytes from the
entropy device that QEMU can give a virtual machine, so you need no hardware,
and it's some 200 lines with everything a bigger driver has:

1. see the device
2. find it and give it a queue of memory to fill
3. become `/dev/vrng0`: a *resource manager*, to which a `read()` is a message
4. answer the message later, from a thread that waits for the interrupt
5. let go of a client that's killed while it waits

The finished driver is [`devr-virtio-rng.c`](devr-virtio-rng.c), beside this
page.  Read it as you go: what follows quotes it.

**You need** a Linux machine with KVM, QNX SDP 8.0 (free for non-commercial
use through [QNX Everywhere](https://www.qnx.com/developers/qnx-everywhere/)),
and some C.  **Allow** an hour.

## 0. A QNX machine to work on

Build QEMU, the guest's parts and an image as the [README](../../README.md)
says, then start it without a window, with one more entropy device that is
deliberately slow (16 bytes every 2 seconds; step 5 wants it):

```sh
QNX_QEMU_ARGS="-device virtio-rng-pci,max-bytes=16,period=2000" scripts/run.sh headless
```

`scripts/run.sh ssh` gives you a shell on it.  (Already running?
`scripts/run.sh stop` first.)

The build has made the driver too.  Copy it over, and try it:

```sh
scripts/run.sh ssh 'cat >/tmp/devr-virtio-rng; chmod +x /tmp/devr-virtio-rng' \
  <work/build-x86_64/devr-virtio-rng
scripts/run.sh ssh
```

and in the guest:

```console
# export PCI_CAP_MODULE_DIR=/proc/boot
# /tmp/devr-virtio-rng 0 &
# head -c 16 /dev/vrng0 | od -An -tx1
 6a 00 46 bb 8d 90 cf 72 aa 03 0e 87 e9 37 9e 0f
# slay devr-virtio-rng
```

To change it: edit, `scripts/build-guest.sh drivers`, `slay` the old one,
copy, run.  That is the whole cycle; nothing reboots.

## 1. What the device is

virtio devices are made for virtual machines, and share one design.  The
driver puts requests in a ring in memory (a *virtqueue*), each naming pieces
of memory by *physical* address; it writes a register to say "look"; the
device does the work, puts the request in a second ring, and interrupts.

The entropy device is the simplest of them.  It has one queue, and every
request says the same: *fill this memory with random bytes*.

[`lib/virtio/`](../../lib/virtio/) does the parts that all virtio devices
have in common, so that we can look at what is QNX's: `vpci_open()` finds the
device through QNX's PCI server and maps its registers, `vq_add()` puts a
request in the ring, `vq_kick()` says "look", `vq_get_used()` takes out what
is done.

## 2. Find the device, and give it memory

A program may not touch hardware until it asks:

```c
ThreadCtl(_NTO_TCTL_IO, 0)
```

Then `device_start()` opens the device, agrees on features with it, makes its
queue, and allocates memory for it to write:

```c
uint8_t *data = dma_alloc(SLOTS * SLOT_SIZE, &phys);
```

The device knows nothing of our virtual addresses, and what it writes must be
in one piece as it sees it.  `dma_alloc()` is an `mmap()` with
`MAP_PHYS | MAP_ANON | MAP_SHARED`, which on QNX gives physically contiguous
memory, and a `mem_offset64()`, which says where that is.

We cut the memory in eight *slots*, so that eight clients can read at once.
Each remembers whom it's for:

```c
struct slot {
   bool busy;
   rcvid_t rcvid; /* who to answer; 0: nobody any more */
   uint32_t want;
   uint8_t *data;
   uint64_t phys;
};
```

That `rcvid` is the heart of the driver.  On to it.

## 3. Become `/dev/vrng0`

QNX's kernel doesn't know what a file is.  When a program calls `read()`, the
C library *sends a message* to the process that owns the file's path, and the
program waits for the *reply*.  A process that takes paths and answers such
messages is a resource manager; filesystems, the network and drivers are all
that.

`main()` fills a table of functions with the defaults, which do the right
thing for `open()`, `stat()`, `close()` and the rest, replaces the two we care
for, and takes the path:

```c
iofunc_func_init(_RESMGR_CONNECT_NFUNCS, &connect_funcs,
                 _RESMGR_IO_NFUNCS, &io_funcs);
io_funcs.read = io_read;
io_funcs.unblock = io_unblock;
...
resmgr_attach(dpp, &rattr, "/dev/vrng0", _FTYPE_ANY, 0, &connect_funcs, &io_funcs, &attr)
```

After that it loops: `dispatch_block()` waits for a message, and
`dispatch_handler()` calls the function for it.

Now `io_read()` has a message, and no bytes yet.  It finds a free slot, notes
`ctp->rcvid`, gives the slot to the device, and returns

```c
return _RESMGR_NOREPLY;
```

which means: *I'll answer this one later.*  The client keeps waiting, and the
driver is free for the next message at once.  One thread serves any number of
waiting clients like that.

## 4. Answer from the interrupt

There's no interrupt handler in this driver.  On QNX 8 an interrupt is
something that a thread waits for, at a priority that you choose like any
other's:

```c
const int id = InterruptAttachThread(pci.irq, _NTO_INTR_FLAGS_END);
for (;;) {
   InterruptWait(0, NULL);
   complete();
   InterruptUnmask(pci.irq, id);
}
```

The kernel masks the interrupt when it happens, and `InterruptUnmask()` says
that we've dealt with it.  In between is ordinary code in an ordinary thread:
it may take a mutex, or print.

`complete()` takes each finished request from the queue and answers whoever
asked for it:

```c
while ((s = vq_get_used(&queue, &len))) {
   ...
   MsgReply(s->rcvid, len, s->data, len);
```

The second argument is what the client's `read()` returns; the rest is what
goes in its buffer.  The kernel copies it straight from our slot to there.

Look at it in the guest.  `pidin` shows what every thread waits for:

```console
# pidin -p devr-virtio-rng
     pid tid name                         prio STATE          Blocked
  897055   1 /tmp/devr-virtio-rng         10r RECEIVE        1
  897055   2 /tmp/devr-virtio-rng         10r INTR
```

One thread waits for messages, and one for the interrupt.

## 5. When the client gives up

Start the driver on the slow device, and read more from it than it will have
for a long time:

```console
# /tmp/devr-virtio-rng 1 &
# dd if=/dev/vrng1 of=/dev/null bs=4096 count=400 &
# pidin -p dd
     pid tid name                         prio STATE          Blocked
 1118240   1 proc/boot/dd                  10r REPLY          901153
```

`dd` waits for a reply, from process 901153: our driver.  Now `slay dd`.  It's
gone at once, but it was waiting for *us*, and we'd noted its `rcvid`.

QNX doesn't pull a client from under a server that works for it.  It asks the
server, with a pulse (a small message that nobody waits on), and the resource
manager library calls our `io_unblock()`.  This finds the slot, forgets the
client, and has the read fail:

```c
if (slots[i].busy && slots[i].rcvid == ctp->rcvid) {
   slots[i].rcvid = 0;
   ret = EINTR;
}
```

The slot stays `busy`.  That matters: the *device* still has its memory, and
will write to it some time.  Give it to another client now, and two requests
write the same bytes.  It comes free in `complete()`, as always.

Two parties hold each buffer, the client and the device, and each lets go when
it likes.  Nearly every hard bug in the larger drivers here was of that kind.

Try it without `io_unblock()` (take its line out of `main()`), and `slay dd`
again: how long does `dd` take to go?

## What to try next

- **Another priority.**  Give the interrupt's thread a higher one
  (`pthread_setschedprio()`), load the machine, and time small reads.  That
  you decide what is more important than your driver is much of why one uses a
  real-time system.
- **`O_NONBLOCK`.**  `iofunc_read_verify()`'s last argument says if the client
  asked for it.  When should such a read fail with `EAGAIN`?
- **Waiting for a slot.**  The ninth reader gets `EAGAIN`.  Have it wait its
  turn.  (A list of `rcvid`s is enough.  What of those that are killed?)
- **A clean end.**  On `SIGTERM`, `vpci_reset()` the device first, so that it
  writes nothing to memory that's no longer ours.
- **`select()`**: [`drivers/input/main.c`](../../drivers/input/main.c) has
  `io_notify()`.
- **No copy at all**: [`drivers/blk/main.c`](../../drivers/blk/main.c) lets the
  device write straight into a client's shared memory.

More to read: QNX's
[*Writing a Resource Manager*](https://www.qnx.com/developers/docs/8.0/com.qnx.doc.neutrino.resmgr/topic/about.html),
and this project's [notes on QNX 8 for driver writers](../qnx-notes.md).
