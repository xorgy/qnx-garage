#!/usr/bin/env python3
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Sends input to a QEMU guest through QMP's input-send-event, for testing
# virtio-input (devi-virtio-input) without a window to type into.
#
#   vm/qmp-input.py [-s SOCKET] [-g WxH] STEP...
#
# SOCKET is QEMU's QMP socket (default $QNX_VM/qmp.sock, as
# vm/run-qemu.sh makes it); WxH is the guest display's size, which
# positions are given in (default 1280x800).  scroll and tpinch need a
# QEMU with a virtio-touchpad (see README.md).  Steps:
#
#   move X Y            the pointer (absolute) to X, Y
#   click [BUTTON]      press and release (left, right, middle; default left)
#   drag X0 Y0 X1 Y1 [N [MS]]   press at X0,Y0, move to X1,Y1 in N steps
#                       (default 30) MS apart (default 16), release
#   wheel N             N steps of the wheel (positive: towards the user)
#   key QCODE...        press and release keys together (e.g. key ctrl a)
#   type TEXT           type TEXT (letters, digits, space, a little
#                       punctuation; capitals with shift)
#   tap X Y             touch X, Y and lift
#   swipe X0 Y0 X1 Y1 [N [MS]]  one finger, like drag
#   pinch X Y R0 R1 [N [MS]]    two fingers about X, Y from R0 apart to R1
#   scroll DX DY [N [MS]]       two fingers on the touchpad move DX, DY pixels
#                       in N steps (default 30) MS apart (default 16)
#   tpinch SCALE [ROT [N [MS]]] a pinch on the touchpad to SCALE, turning
#                       ROT degrees clockwise
#   sleep MS
#   screendump PATH     the display as a PNG
import itertools
import json
import os
import socket
import sys
import time

ABS_MAX = 0x7FFF
STEPS = {"move", "click", "drag", "swipe", "pinch", "wheel", "key", "type", "tap", "sleep",
         "screendump", "scroll", "tpinch"}


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        self.f = self.s.makefile("rw")
        json.loads(self.f.readline())  # greeting
        self.call("qmp_capabilities")

    def call(self, command, **arguments):
        self.f.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.f.flush()
        while True:
            reply = json.loads(self.f.readline())
            if "return" in reply:
                return reply["return"]
            if "error" in reply:
                raise RuntimeError(reply["error"]["desc"])

    def events(self, events):
        self.call("input-send-event", events=events)


def main():
    args = sys.argv[1:]
    if not args or args[0] in ("-h", "--help"):
        # The usage is the header comment.
        with open(__file__) as f:
            lines = itertools.takewhile(lambda line: line.startswith("#"),
                                        f.read().splitlines()[4:])
            sys.exit("\n".join(line[2:] for line in lines))
    path = os.path.join(os.environ["QNX_VM"], "qmp.sock") if "QNX_VM" in os.environ else None
    size = (1280, 800)
    while args and args[0] in ("-s", "-g"):
        if args[0] == "-s":
            path = args[1]
        else:
            w, h = args[1].split("x")
            size = (int(w), int(h))
        args = args[2:]
    if not path:
        sys.exit("qmp-input.py: give the QMP socket with -s, or set QNX_VM")
    q = Qmp(path)

    def ax(v, axis):
        return int(float(v) * (ABS_MAX + 1) / size[axis])

    def move(x, y):
        q.events([{"type": "abs", "data": {"axis": "x", "value": ax(x, 0)}},
                  {"type": "abs", "data": {"axis": "y", "value": ax(y, 1)}}])

    def button(b, down):
        q.events([{"type": "btn", "data": {"button": b, "down": down}}])

    def touch(slot, kind, x=None, y=None):
        tid = -1 if kind == "end" else slot
        evs = [{"type": "mtt", "data": {"type": kind, "slot": slot, "tracking-id": tid,
                                         "axis": "x", "value": 0}}]
        if kind != "end":
            evs.append({"type": "btn", "data": {"button": "touch", "down": True}})
            for axis, v in (("x", ax(x, 0)), ("y", ax(y, 1))):
                evs.append({"type": "mtt", "data": {"type": "data", "slot": slot,
                                                     "tracking-id": tid, "axis": axis, "value": v}})
        q.events(evs)

    shifted = {"!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7",
               "*": "8", "(": "9", ")": "0", "_": "minus", "+": "equal", ":": "semicolon",
               '"': "apostrophe", "<": "comma", ">": "dot", "?": "slash"}
    plain = {" ": "spc", "-": "minus", "=": "equal", ",": "comma", ".": "dot",
             "/": "slash", ";": "semicolon", "'": "apostrophe"}

    def keys(codes):
        evs = [{"type": "key", "data": {"down": True, "key": {"type": "qcode", "data": c}}} for c in codes]
        q.events(evs)
        time.sleep(0.02)
        q.events([{"type": "key", "data": {"down": False, "key": {"type": "qcode", "data": c}}}
                  for c in reversed(codes)])
        time.sleep(0.02)

    toks = list(args)

    def nums(most):
        got = []
        while toks and len(got) < most:
            try:
                got.append(float(toks[0]))
            except ValueError:
                break
            toks.pop(0)
        return got

    while toks:
        step = toks.pop(0)
        if step == "move":
            x, y = nums(2)
            move(x, y)
        elif step == "click":
            b = toks.pop(0) if toks and toks[0] in ("left", "right", "middle") else "left"
            button(b, True)
            time.sleep(0.03)
            button(b, False)
        elif step in ("drag", "swipe", "pinch"):
            v = nums(6)
            steps = int(v[4]) if len(v) > 4 else 30
            ms = v[5] if len(v) > 5 else 16
            if step == "drag":
                x0, y0, x1, y1 = v[:4]
                move(x0, y0)
                button("left", True)
            elif step == "swipe":
                x0, y0, x1, y1 = v[:4]
                touch(0, "begin", x0, y0)
            else:
                x, y, r0, r1 = v[:4]
                touch(0, "begin", x - r0 / 2, y)
                touch(1, "begin", x + r0 / 2, y)
            for k in range(1, steps + 1):
                time.sleep(ms / 1000)
                t = k / steps
                if step == "drag":
                    move(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)
                elif step == "swipe":
                    touch(0, "update", x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)
                else:
                    r = r0 + (r1 - r0) * t
                    touch(0, "update", x - r / 2, y)
                    touch(1, "update", x + r / 2, y)
            time.sleep(ms / 1000)
            if step == "drag":
                button("left", False)
            elif step == "swipe":
                touch(0, "end")
            else:
                touch(0, "end")
                touch(1, "end")
        elif step == "wheel":
            (n,) = nums(1)
            for _ in range(abs(int(n))):
                b = "wheel-down" if n > 0 else "wheel-up"
                button(b, True)
                button(b, False)
                time.sleep(0.02)
        elif step == "tap":
            x, y = nums(2)
            touch(0, "begin", x, y)
            time.sleep(0.05)
            touch(0, "end")
        elif step == "key":
            codes = []
            while toks and toks[0] not in STEPS:
                codes.append(toks.pop(0))
            keys(codes)
        elif step == "type":
            for c in toks.pop(0):
                if c in shifted:
                    keys(["shift", shifted[c]])
                elif c.isupper():
                    keys(["shift", c.lower()])
                elif c in plain:
                    keys([plain[c]])
                else:
                    keys([c])
        elif step in ("scroll", "tpinch"):
            # (DX DY or SCALE ROT, then N and MS)
            v = nums(4)
            steps = int(v[2]) if len(v) > 2 else 30
            ms = v[3] if len(v) > 3 else 16

            def gesture(kind, dx=0.0, dy=0.0, scale=1.0, rotation=0.0):
                q.events([{"type": "gesture", "data": {"type": kind, "dx": dx, "dy": dy,
                                                         "scale": scale, "rotation": rotation}}])
            if step == "tpinch":
                gesture("pinch-begin")
            for k in range(1, steps + 1):
                time.sleep(ms / 1000)
                if step == "scroll":
                    gesture("scroll", v[0] / steps, v[1] / steps)
                else:
                    rot = v[1] if len(v) > 1 else 0.0
                    gesture("pinch-update", scale=v[0] ** (k / steps), rotation=rot / steps)
            time.sleep(ms / 1000)
            gesture("scroll-end" if step == "scroll" else "pinch-end")
        elif step == "screendump":
            q.call("screendump", filename=os.path.abspath(toks.pop(0)), format="png")
        elif step == "sleep":
            (ms,) = nums(1)
            time.sleep(ms / 1000)
        else:
            sys.exit(f"unknown step {step!r}")


if __name__ == "__main__":
    main()
