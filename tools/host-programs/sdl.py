"""An SDL 2 program, for tools/host-programs-e2e.py: sdl.py <log>

Blue, with a yellow square in each corner, so that a picture tells whether it fills its window. It writes what it is
told into the log. F11 fills the screen and back, F9 asks for the mouse's own movement and back.
"""
import ctypes
import struct
import sys

SDL = ctypes.CDLL("libSDL2-2.0.so.0")
LOG = open(sys.argv[1], "a", buffering=1)
CORNER = 40


def say(*words):
    print(*words, file=LOG)


for name in ("SDL_CreateWindow", "SDL_GetWindowSurface"):
    getattr(SDL, name).restype = ctypes.c_void_p
for name in ("SDL_GetCurrentVideoDriver", "SDL_GetKeyName"):
    getattr(SDL, name).restype = ctypes.c_char_p
for name in ("SDL_GetWindowSurface", "SDL_UpdateWindowSurface"):
    getattr(SDL, name).argtypes = [ctypes.c_void_p]
SDL.SDL_SetWindowFullscreen.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
SDL.SDL_FillRect.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32]
SDL.SDL_GetWindowSize.argtypes = [ctypes.c_void_p] * 3

SDL.SDL_Init(0x20)
ANYWHERE, SHOWN, RESIZABLE, FULL_DESKTOP = 0x1FFF0000, 0x4, 0x20, 0x1001
window = SDL.SDL_CreateWindow(b"SDL test", ANYWHERE, ANYWHERE, 640, 480, SHOWN | RESIZABLE)
say("up", SDL.SDL_GetCurrentVideoDriver().decode())
SDL.SDL_StartTextInput()
event = ctypes.create_string_buffer(64)
full = relative = False


def size():
    width, height = ctypes.c_int(), ctypes.c_int()
    SDL.SDL_GetWindowSize(window, ctypes.byref(width), ctypes.byref(height))
    return width.value, height.value


def draw():
    surface = SDL.SDL_GetWindowSurface(window)
    if not surface:
        return say("no surface")
    SDL.SDL_FillRect(surface, None, 0x204080)
    width, height = size()
    for x, y in ((0, 0), (width - CORNER, 0), (0, height - CORNER), (width - CORNER, height - CORNER)):
        SDL.SDL_FillRect(surface, ctypes.byref((ctypes.c_int * 4)(x, y, CORNER, CORNER)), 0xFFCC00)
    SDL.SDL_UpdateWindowSurface(window)


draw()
while SDL.SDL_WaitEvent(event):
    kind, = struct.unpack_from("I", event, 0)
    if kind == 0x100:
        break
    if kind == 0x200:
        if event.raw[12] in (5, 6):
            say("size", *size())
        draw()
    elif kind == 0x300:
        name = SDL.SDL_GetKeyName(struct.unpack_from("i", event, 20)[0]).decode()
        say("key", name, "again" if event.raw[13] else "")
        if name == "F11":
            full = not full
            SDL.SDL_SetWindowFullscreen(window, FULL_DESKTOP if full else 0)
            say("full" if full else "no longer full", *size())
        elif name == "F9":
            relative = not relative
            SDL.SDL_SetRelativeMouseMode(relative)
    elif kind == 0x303:
        say("text", event.raw[12:44].split(b"\0")[0].decode())
    elif kind == 0x400:
        x, y, by_x, by_y = struct.unpack_from("iiii", event, 20)
        say("moved by" if relative else "at", *((by_x, by_y) if relative else (x, y)))
    elif kind == 0x401:
        say("press", event.raw[16], *struct.unpack_from("ii", event, 20))
    elif kind == 0x403:
        say("wheel", *struct.unpack_from("ii", event, 16))
say("ended")
