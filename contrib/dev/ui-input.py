#!/usr/bin/env python3
"""Virtual input devices for the headless UI session started by ./ui.

A headless compositor has no input devices, so its seat offers clients neither a
pointer nor a keyboard. `serve` creates one virtual pointer and one virtual
keyboard and keeps them for the life of the session: the application keeps
pointer and keyboard focus between commands, exactly as with real hardware.

    ui-input.py serve <control-socket>        (needs WAYLAND_DISPLAY)
    ui-input.py send <control-socket> move <x> <y> <output width> <output height>
    ui-input.py send <control-socket> button <left|right|middle> <down|up>
    ui-input.py send <control-socket> scroll <dy> [dx] wheel notches, +down/right
    ui-input.py send <control-socket> key <combo>      e.g. ctrl+shift+z, Escape
    ui-input.py send <control-socket> type <text>

Speaks the Wayland wire protocol directly; needs nothing but the standard library.
"""

import ctypes
import ctypes.util
import json
import os
import select
import socket
import struct
import sys
import time

BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}  # linux/input-event-codes.h
MODIFIERS = {"shift": 1, "ctrl": 4, "control": 4, "alt": 8, "super": 64, "logo": 64, "win": 64}
KEY_GAP = 0.012  # seconds between key events: slow enough to be seen as separate presses


def msg(obj, opcode, payload=b""):
    return struct.pack("<IHH", obj, opcode, 8 + len(payload)) + payload


def wl_string(text):
    data = text.encode() + b"\0"
    return struct.pack("<I", len(data)) + data + b"\0" * (-len(data) % 4)


def now_ms():
    return int(time.monotonic() * 1000) & 0xFFFFFFFF


class Wayland:
    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(path)
        self.buf = b""
        self.last_id = 1  # wl_display

    def new_id(self):
        self.last_id += 1
        return self.last_id

    def send(self, data, fds=()):
        if fds:
            socket.send_fds(self.sock, [data], list(fds))
        else:
            self.sock.sendall(data)

    def read(self):
        """Read once and return the complete events as (object, opcode, body)."""
        data = self.sock.recv(65536)
        if not data:
            raise ConnectionError("the compositor closed the connection")
        self.buf += data
        events = []
        while len(self.buf) >= 8:
            obj, opcode, size = struct.unpack_from("<IHH", self.buf)
            if len(self.buf) < size:
                break
            body, self.buf = self.buf[8:size], self.buf[size:]
            if obj == 1 and opcode == 0:  # wl_display.error(object, code, message)
                raise ConnectionError("compositor error: " + body[12:].rstrip(b"\0").decode())
            events.append((obj, opcode, body))
        return events

    def roundtrip(self):
        """Wait until the compositor has handled everything sent so far."""
        callback = self.new_id()
        self.send(msg(1, 0, struct.pack("<I", callback)))  # wl_display.sync
        events = []
        while True:
            for event in self.read():
                if event[0] == callback:
                    return events
                events.append(event)


class Devices:
    def __init__(self, display):
        wl = self.wl = Wayland(display)
        registry = wl.new_id()
        wl.send(msg(1, 1, struct.pack("<I", registry)))  # wl_display.get_registry
        names = {}
        for obj, opcode, body in wl.roundtrip():
            if obj == registry and opcode == 0:  # wl_registry.global(name, interface, version)
                name, length = struct.unpack_from("<II", body)
                names[body[8 : 8 + length - 1].decode()] = name

        def bind(interface):
            if interface not in names:
                raise SystemExit(f"the compositor does not offer {interface}")
            new = wl.new_id()
            wl.send(
                msg(
                    registry,
                    0,
                    struct.pack("<I", names[interface])
                    + wl_string(interface)
                    + struct.pack("<II", 1, new),
                )
            )
            return new

        seat = bind("wl_seat")
        pointers = bind("zwlr_virtual_pointer_manager_v1")
        keyboards = bind("zwp_virtual_keyboard_manager_v1")
        self.pointer = wl.new_id()
        wl.send(msg(pointers, 0, struct.pack("<II", seat, self.pointer)))
        self.keyboard = wl.new_id()
        wl.send(msg(keyboards, 0, struct.pack("<II", seat, self.keyboard)))
        self.keymap = None
        self.load_keymap(["space"])  # a keyboard without a keymap is not usable by clients
        wl.roundtrip()
        xkb = ctypes.CDLL(ctypes.util.find_library("xkbcommon") or "libxkbcommon.so.0")
        xkb.xkb_keysym_from_name.argtypes = [ctypes.c_char_p, ctypes.c_int]
        xkb.xkb_keysym_from_name.restype = ctypes.c_uint32
        self.keysym_from_name = xkb.xkb_keysym_from_name

    def load_keymap(self, symbols):
        """Give key code N+1 the N-th entry of `symbols` (xkb symbol lists)."""
        if symbols == self.keymap:
            return
        codes = "".join(f"<K{i}> = {i + 8};\n" for i in range(1, len(symbols) + 1))
        keys = "".join(f"key <K{i}> {{[{s}]}};\n" for i, s in enumerate(symbols, 1))
        text = (
            "xkb_keymap {\n"
            f'xkb_keycodes "ui" {{\nminimum = 8;\nmaximum = {len(symbols) + 9};\n{codes}}};\n'
            'xkb_types "ui" { include "complete" };\n'
            'xkb_compatibility "ui" { include "complete" };\n'
            f'xkb_symbols "ui" {{\n{keys}}};\n'
            "};\n"
        ).encode() + b"\0"
        fd = os.memfd_create("keymap")
        try:
            os.write(fd, text)
            # zwp_virtual_keyboard_v1.keymap(format = xkb v1, fd, size)
            self.wl.send(msg(self.keyboard, 0, struct.pack("<II", 1, len(text))), fds=[fd])
        finally:
            os.close(fd)
        self.keymap = list(symbols)

    def press(self, code, mods=0):
        wl, keyboard = self.wl, self.keyboard
        if mods:
            wl.send(msg(keyboard, 2, struct.pack("<IIII", mods, 0, 0, 0)))
        wl.send(msg(keyboard, 1, struct.pack("<III", now_ms(), code, 1)))
        time.sleep(KEY_GAP)
        wl.send(msg(keyboard, 1, struct.pack("<III", now_ms(), code, 0)))
        if mods:
            wl.send(msg(keyboard, 2, struct.pack("<IIII", 0, 0, 0, 0)))
        time.sleep(KEY_GAP)

    def key(self, combo):
        *mod_names, name = combo.split("+") if combo != "+" else ["+"]
        if combo.endswith("++"):  # "ctrl++" means ctrl and the plus key
            mod_names, name = combo[:-2].split("+"), "+"
        mods = 0
        for mod in mod_names:
            if mod.lower() not in MODIFIERS:
                raise ValueError(f"unknown modifier {mod!r} (use {', '.join(MODIFIERS)})")
            mods |= MODIFIERS[mod.lower()]
        if len(name) == 1:
            # Two levels for a letter, so that shift+a types "A" as on a real keyboard.
            symbol = char_symbol(name.lower()) + (
                f", {char_symbol(name.upper())}" if name.lower() != name.upper() else ""
            )
        elif self.keysym_from_name(name.encode(), 0):
            symbol = name
        else:
            raise ValueError(f"unknown key {name!r} (use an xkb keysym name such as Escape)")
        self.load_keymap([symbol])
        self.press(1, mods)

    def type(self, text):
        chars = list(dict.fromkeys(text))
        if len(chars) > 240:
            raise ValueError("too many different characters in one call")
        self.load_keymap([char_symbol(c) for c in chars])
        for char in text:
            self.press(chars.index(char) + 1)

    def move(self, x, y, width, height):
        # motion_absolute(time, x, y, x_extent, y_extent), then frame
        self.wl.send(msg(self.pointer, 1, struct.pack("<IIIII", now_ms(), x, y, width, height)))
        self.wl.send(msg(self.pointer, 4))

    def button(self, name, state):
        if name not in BUTTONS or state not in ("down", "up"):
            raise ValueError(f"button: expected left|right|middle down|up, got {name} {state}")
        self.wl.send(msg(self.pointer, 2, struct.pack("<III", now_ms(), BUTTONS[name], state == "down")))
        self.wl.send(msg(self.pointer, 4))
        time.sleep(KEY_GAP)

    def scroll(self, dy, dx=0):
        wl, pointer = self.wl, self.pointer
        for axis, notches in ((0, dy), (1, dx)):
            step = 1 if notches > 0 else -1
            for _ in range(abs(notches)):
                wl.send(msg(pointer, 5, struct.pack("<I", 0)))  # axis_source(wheel)
                # axis_discrete(time, axis, value as 24.8 fixed, discrete steps)
                wl.send(msg(pointer, 7, struct.pack("<IIii", now_ms(), axis, step * 15 * 256, step)))
                wl.send(msg(pointer, 4))  # frame
                time.sleep(KEY_GAP)

    def handle(self, request):
        command, *args = request
        if command == "move":
            self.move(*(int(a) for a in args))
        elif command == "button":
            self.button(*args)
        elif command == "key":
            self.key(*args)
        elif command == "type":
            self.type(*args)
        elif command == "scroll":
            self.scroll(*(int(a) for a in args))
        else:
            raise ValueError(f"unknown command {command!r}")
        self.wl.roundtrip()


def char_symbol(char):
    """The xkb keysym of a character, as a number."""
    code = ord(char)
    if char == "\n":
        return "Return"
    if char == "\t":
        return "Tab"
    if 0x20 <= code <= 0x7E or 0xA0 <= code <= 0xFF:
        return hex(code)
    if code < 0x20 or 0x7F <= code < 0xA0:
        raise ValueError(f"cannot type control character {char!r}")
    return hex(0x01000000 | code)


def serve(path):
    devices = Devices(os.environ["WAYLAND_DISPLAY"])
    if os.path.exists(path):
        os.unlink(path)
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    server.listen()
    print("ready", flush=True)
    while True:
        readable, _, _ = select.select([devices.wl.sock, server], [], [])
        if devices.wl.sock in readable:
            devices.wl.read()  # nothing to act on; a closed connection ends the helper
        if server in readable:
            conn, _ = server.accept()
            with conn:
                try:
                    devices.handle(json.loads(conn.makefile().readline()))
                    reply = "ok"
                except (ValueError, TypeError) as error:
                    reply = f"error: {error}"
                conn.sendall(reply.encode() + b"\n")


def send(path, request):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(30)
        try:
            conn.connect(path)
        except OSError as error:
            raise SystemExit(f"the input helper is not running ({error})")
        conn.sendall(json.dumps(request).encode() + b"\n")
        reply = conn.makefile().readline().strip()
    if reply != "ok":
        raise SystemExit(reply or "error: the input helper did not answer")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "serve":
        try:
            serve(sys.argv[2])
        except ConnectionError as error:
            raise SystemExit(str(error))
    elif len(sys.argv) >= 4 and sys.argv[1] == "send":
        send(sys.argv[2], sys.argv[3:])
    else:
        raise SystemExit(__doc__)
