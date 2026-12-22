"""Microsoft Store screenshots, taken on Windows from the real app.

    python packaging/store_screenshots.py <BitEverything.exe> <output folder> [--tour]

Fills the user's Documents, Pictures, Downloads, Music and Videos with a
plausible set of files, points the app at them, and captures its window at
exactly 1600 x 900 in light and dark, searching and in Settings. Uses only
the standard library, so it runs on a fresh Windows runner. Run it on a
machine you do not mind it writing files on and changing the display of.
"""
import ctypes as c
import ctypes.wintypes as w
import json
import os
import random
import struct
import subprocess
import sys
import threading
import time
import zlib
from pathlib import Path

user32, gdi32, dwm = c.windll.user32, c.windll.gdi32, c.windll.dwmapi
# Handles are pointer-sized; left as int they would be cut to 32 bits.
for f in (user32.GetDC, gdi32.CreateCompatibleDC, gdi32.CreateCompatibleBitmap, gdi32.SelectObject):
    f.restype = c.c_void_p
for f in (gdi32.CreateCompatibleDC, gdi32.CreateCompatibleBitmap, gdi32.SelectObject, gdi32.BitBlt,
          gdi32.GetDIBits, gdi32.DeleteObject, gdi32.DeleteDC):
    f.argtypes = None
user32.ReleaseDC.argtypes = [c.c_void_p, c.c_void_p]
H, P = w.HWND, c.c_void_p
user32.SetWindowPos.argtypes = [H, H, c.c_int, c.c_int, c.c_int, c.c_int, c.c_uint]
user32.ShowWindow.argtypes = [H, c.c_int]
user32.GetWindowRect.argtypes = [H, P]
user32.GetClientRect.argtypes = [H, P]
user32.ClientToScreen.argtypes = [H, P]
user32.SetForegroundWindow.argtypes = [H]
user32.IsWindowVisible.argtypes = [H]
user32.GetWindowThreadProcessId.argtypes = [H, P]
user32.InvalidateRect.argtypes = [H, P, w.BOOL]
user32.IsHungAppWindow.argtypes = [H]
user32.IsIconic.argtypes = [H]
user32.PrintWindow.argtypes = [H, P, c.c_uint]
dwm.DwmGetWindowAttribute.argtypes = [H, c.c_uint, P, c.c_uint]
# Coordinates in pixels, whatever the display's scaling.
user32.SetProcessDpiAwarenessContext(c.c_void_p(-4))
# 16:9 and above the Store's 1366 x 768 minimum, with room for every row.
WIDTH, HEIGHT = 1600, 900
HOME = Path(os.environ["USERPROFILE"])


def files():
    """Names people have, with sizes and dates spread over a few months."""
    rng = random.Random(7)
    now = time.time()
    made = []

    def add(path, size, text=None):
        path.parent.mkdir(parents=True, exist_ok=True)
        with open(path, "wb") as f:
            if text:
                f.write(text.encode())
            f.truncate(max(size, len(text or "")))
        when = now - rng.uniform(0, 120) * 86400
        os.utime(path, (when, when))
        made.append(path)

    docs = HOME / "Documents"
    for client in ["Atlas Logistics", "Brightwater Clinic", "Northwind Traders", "Harbor & Pine"]:
        for month in range(1, 13):
            add(docs / "Clients" / client / f"Invoice {client.split()[0]} 2026-{month:02}.pdf",
                rng.randint(80, 400) * 1024)
        add(docs / "Clients" / client / "Contract signed.pdf", rng.randint(200, 900) * 1024)
        add(docs / "Clients" / client / "Meeting notes.docx", rng.randint(20, 90) * 1024)
    for q in range(1, 5):
        add(docs / "Reports" / f"Quarterly report Q{q} 2026.pdf", rng.randint(1, 4) * 1024 * 1024)
        add(docs / "Reports" / f"Quarterly report Q{q} 2026.xlsx", rng.randint(100, 600) * 1024)
        add(docs / "Reports" / f"Q{q} summary.txt", 0,
            f"Quarterly summary Q{q} 2026\nRevenue grew in every region. Invoice backlog cleared.\n")
    for name in ["Budget 2026.xlsx", "Tax return 2025.pdf", "Passport scan.pdf", "Lease agreement.pdf",
                 "Car insurance renewal.pdf", "Resume - updated.docx", "Wedding guest list.xlsx"]:
        add(docs / "Personal" / name, rng.randint(40, 900) * 1024)
    for project in ["website-redesign", "mobile-app", "data-pipeline"]:
        base = docs / "Projects" / project
        for name in ["README.md", "package.json", "src/index.ts", "src/app.ts", "src/utils.ts",
                     "src/components/Header.tsx", "src/components/Footer.tsx", "tests/app.test.ts",
                     "docs/architecture.md", "docs/roadmap.md"]:
            add(base / name, rng.randint(1, 30) * 1024)
    pictures = HOME / "Pictures"
    for album, count in [("2026 Lisbon trip", 120), ("2026 Birthday", 60), ("Screenshots", 40)]:
        for i in range(count):
            if album == "Screenshots":
                add(pictures / album / f"Screenshot 2026-{rng.randint(1, 12):02}-{rng.randint(1, 28):02} {i:03}.png",
                    rng.randint(200, 900) * 1024)
            else:
                add(pictures / album / f"IMG_{4100 + i:04}.jpg", rng.randint(2, 6) * 1024 * 1024)
    downloads = HOME / "Downloads"
    for name in ["vscode-setup-x64.exe", "python-3.13-amd64.exe", "Invoice-88213.pdf", "Invoice-88214.pdf",
                 "boarding-pass-LIS.pdf", "photos-from-ana.zip", "presentation-final-v3.pptx",
                 "manual-espresso-machine.pdf", "bank-statement-november.pdf", "fonts.zip"]:
        add(downloads / name, rng.randint(100, 9000) * 1024)
    music = HOME / "Music"
    for artist in ["Atlas Sound", "Brightwater", "Northern Lights"]:
        for track in range(1, 11):
            add(music / artist / f"{track:02} Track {track}.mp3", rng.randint(3, 9) * 1024 * 1024)
    videos = HOME / "Videos"
    for name in ["Lisbon sunset.mp4", "Birthday cake.mp4", "Screen recording - demo.mp4"]:
        add(videos / name, rng.randint(20, 80) * 1024 * 1024)
    return [docs, pictures, downloads, music, videos]


def configure(roots, theme):
    folder = Path(os.environ["APPDATA"]) / "BitEverything" / "BitEverything" / "config"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "settings.json").write_text(json.dumps(
        {"roots": [str(r) for r in roots], "hidden": False, "excluded": []}))
    (folder / "preferences.json").write_text(json.dumps({
        "keep_index": True, "low_memory": False, "sidebar_expanded": True,
        "hotkey": "Ctrl+Shift+Space", "saved": [],
        "startup": False, "theme": theme}))


class DEVMODEW(c.Structure):
    _fields_ = [("dmDeviceName", c.c_wchar * 32), ("dmSpecVersion", w.WORD), ("dmDriverVersion", w.WORD),
                ("dmSize", w.WORD), ("dmDriverExtra", w.WORD), ("dmFields", w.DWORD),
                ("dmUnion", c.c_byte * 16), ("dmColor", c.c_short), ("dmDuplex", c.c_short),
                ("dmYResolution", c.c_short), ("dmTTOption", c.c_short), ("dmCollate", c.c_short),
                ("dmFormName", c.c_wchar * 32), ("dmLogPixels", w.WORD), ("dmBitsPerPel", w.DWORD),
                ("dmPelsWidth", w.DWORD), ("dmPelsHeight", w.DWORD), ("dmDisplayFlags", w.DWORD),
                ("dmDisplayFrequency", w.DWORD), ("dmRest", w.DWORD * 8)]


def display(width, height):
    """Make the screen large enough to hold the whole window."""
    mode = DEVMODEW()
    mode.dmSize = c.sizeof(DEVMODEW)
    user32.EnumDisplaySettingsW(None, -1, c.byref(mode))
    mode.dmPelsWidth, mode.dmPelsHeight = width, height
    mode.dmFields = 0x80000 | 0x100000
    result = user32.ChangeDisplaySettingsW(c.byref(mode), 0)
    print(f"display {width}x{height}: {'set' if result == 0 else f'not set ({result})'}")


def window(pid):
    """The process's main window: visible, and the largest it has. Its tray
    keeps a hidden window of the same title."""
    found = []

    @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def each(hwnd, _):
        owner = w.DWORD()
        user32.GetWindowThreadProcessId(hwnd, c.byref(owner))
        r = w.RECT()
        if owner.value == pid and user32.IsWindowVisible(hwnd) and user32.GetWindowRect(hwnd, c.byref(r)):
            found.append(((r.right - r.left) * (r.bottom - r.top), hwnd))
        return True

    for _ in range(150):
        found.clear()
        user32.EnumWindows(each, 0)
        if found:
            return max(found)[1]
        time.sleep(0.2)
    raise RuntimeError(f"no window of process {pid} appeared")


def frame(hwnd):
    """The window as seen, without the invisible resizing border."""
    r = w.RECT()
    dwm.DwmGetWindowAttribute(hwnd, 9, c.byref(r), c.sizeof(r))
    return r


def place(hwnd):
    user32.ShowWindow(hwnd, 9)
    for _ in range(3):
        outer, seen = w.RECT(), frame(hwnd)
        user32.GetWindowRect(hwnd, c.byref(outer))
        extra_w = (outer.right - outer.left) - (seen.right - seen.left)
        extra_h = (outer.bottom - outer.top) - (seen.bottom - seen.top)
        left = seen.left - outer.left
        # Kept above every other window, such as the runner's own console.
        user32.SetWindowPos(hwnd, -1, 40 - left, 40, WIDTH + extra_w, HEIGHT + extra_h, 0x0040)
        time.sleep(0.5)
    seen = frame(hwnd)
    print(f"window {seen.right - seen.left}x{seen.bottom - seen.top} at {seen.left},{seen.top}")


def client(hwnd, x, y):
    """A point in the window's drawing area, from its left or right and top or bottom edges."""
    r = w.RECT()
    user32.GetClientRect(hwnd, c.byref(r))
    p = w.POINT(x if x >= 0 else r.right + x, y if y >= 0 else r.bottom + y)
    user32.ClientToScreen(hwnd, c.byref(p))
    return p.x, p.y


def click(x, y):
    user32.SetCursorPos(x, y)
    time.sleep(0.1)
    user32.mouse_event(2, 0, 0, 0, 0)
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.3)


def away():
    # Nowhere near the window, so no tooltip shows.
    user32.SetCursorPos(1900, 1060)
    time.sleep(0.8)


class KEYBDINPUT(c.Structure):
    _fields_ = [("wVk", w.WORD), ("wScan", w.WORD), ("dwFlags", w.DWORD), ("time", w.DWORD),
                ("dwExtraInfo", c.c_size_t)]


class INPUT(c.Structure):
    _fields_ = [("type", w.DWORD), ("ki", KEYBDINPUT), ("pad", c.c_byte * 8)]


def key(vk, up=False):
    i = INPUT(type=1, ki=KEYBDINPUT(wVk=vk, dwFlags=2 if up else 0))
    user32.SendInput(1, c.byref(i), c.sizeof(INPUT))


def chord(*vks):
    for vk in vks:
        key(vk)
    for vk in reversed(vks):
        key(vk, True)
    time.sleep(0.2)


def type_text(text, pause=0.02):
    for ch in text:
        for flags in (4, 4 | 2):
            i = INPUT(type=1, ki=KEYBDINPUT(wScan=ord(ch), dwFlags=flags))
            user32.SendInput(1, c.byref(i), c.sizeof(INPUT))
        time.sleep(pause)


def search(hwnd, text):
    click(*client(hwnd, 400, 39))
    chord(0x11, 0x41)  # Ctrl+A
    type_text(text)
    away()
    time.sleep(1.5)


def png(path, width, height, bgra):
    rows = bytearray()
    for i in range(height):
        row = bgra[i * width * 4:(i + 1) * width * 4]
        rgb = bytearray(width * 3)
        rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
        rows += b"\x00" + rgb

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    Path(path).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def grab(hwnd):
    """The window's own pixels, as Windows composes them, whatever lies in
    front of it or however the screen is drawn: width, height and BGRA rows."""
    outer, seen = w.RECT(), frame(hwnd)
    user32.GetWindowRect(hwnd, c.byref(outer))
    full_w, full_h = outer.right - outer.left, outer.bottom - outer.top
    width, height = seen.right - seen.left, seen.bottom - seen.top
    if width <= 0 or height <= 0:
        raise RuntimeError(f"the window has no size to capture: {width}x{height}")
    screen = user32.GetDC(None)
    memory = gdi32.CreateCompatibleDC(c.c_void_p(screen))
    bitmap = gdi32.CreateCompatibleBitmap(c.c_void_p(screen), full_w, full_h)
    gdi32.SelectObject(c.c_void_p(memory), c.c_void_p(bitmap))
    # PW_RENDERFULLCONTENT: what DirectX and OpenGL draw as well.
    if not user32.PrintWindow(hwnd, c.c_void_p(memory), 2):
        raise RuntimeError("Windows would not print the window")
    header = struct.pack("<IiiHHIIiiII", 40, full_w, -full_h, 1, 32, 0, 0, 0, 0, 0, 0)
    info = c.create_string_buffer(header + b"\x00" * 16)
    pixels = c.create_string_buffer(full_w * full_h * 4)
    gdi32.GetDIBits(c.c_void_p(memory), c.c_void_p(bitmap), 0, full_h, pixels, info, 0)
    gdi32.DeleteObject(c.c_void_p(bitmap))
    gdi32.DeleteDC(c.c_void_p(memory))
    user32.ReleaseDC(None, screen)
    # Only the part that is seen, without the invisible resizing border.
    dx, dy = seen.left - outer.left, seen.top - outer.top
    raw = pixels.raw
    crop = b"".join(raw[(dy + i) * full_w * 4 + dx * 4:(dy + i) * full_w * 4 + (dx + width) * 4]
                    for i in range(height))
    return width, height, crop


def black(pixels):
    return not pixels.strip(b"\x00\xff")


def desktop(name):
    """The whole screen, to tell a window that draws nothing from a display
    that shows nothing new."""
    sw, sh = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    screen = user32.GetDC(None)
    memory = gdi32.CreateCompatibleDC(c.c_void_p(screen))
    bitmap = gdi32.CreateCompatibleBitmap(c.c_void_p(screen), sw, sh)
    gdi32.SelectObject(c.c_void_p(memory), c.c_void_p(bitmap))
    gdi32.BitBlt(c.c_void_p(memory), 0, 0, sw, sh, c.c_void_p(screen), 0, 0, 0x00CC0020)
    header = struct.pack("<IiiHHIIiiII", 40, sw, -sh, 1, 32, 0, 0, 0, 0, 0, 0)
    info = c.create_string_buffer(header + b"\x00" * 16)
    pixels = c.create_string_buffer(sw * sh * 4)
    gdi32.GetDIBits(c.c_void_p(memory), c.c_void_p(bitmap), 0, sh, pixels, info, 0)
    gdi32.DeleteObject(c.c_void_p(bitmap))
    gdi32.DeleteDC(c.c_void_p(memory))
    user32.ReleaseDC(None, screen)
    Path("screenshots").mkdir(exist_ok=True)
    png(f"screenshots/{name}", sw, sh, pixels.raw)


def stacks(hwnd):
    """Where every thread of the app stands, from the debugger that comes
    with the Windows SDK, if it is there."""
    debugger = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/Debuggers/x64/cdb.exe"
    if not debugger.exists():
        return print("no debugger here")
    pid = w.DWORD()
    user32.GetWindowThreadProcessId(hwnd, c.byref(pid))
    try:
        # Leaves the app running: -pv only looks.
        said = subprocess.run([debugger, "-pv", "-p", str(pid.value), "-y",
                               f"{Path(sys.argv[1]).parent.resolve()};srv*symbols*https://msdl.microsoft.com/download/symbols",
                               "-lines", "-c", "~*kc 60; qd"], capture_output=True, timeout=240)
        print(said.stdout.decode("utf-8", "replace"))
    except subprocess.TimeoutExpired as e:
        print((e.stdout or b"").decode("utf-8", "replace"), "the debugger took too long")


def other(hwnd):
    """Whether Windows shows and captures a window that is not ours, put
    where ours should be. If it does not, the display is at fault."""
    app = subprocess.Popen(["charmap.exe"])
    try:
        theirs = window(app.pid)
        user32.SetWindowPos(theirs, -1, 900, 500, 0, 0, 0x0041)
        time.sleep(3)
        width, height, crop = grab(theirs)
        print(f"another program's window: {width}x{height}, {'empty' if black(crop) else 'drawn'}")
        desktop("desktop-with-another.png")
    except RuntimeError as e:
        print(f"another program's window: {e}")
    finally:
        app.kill()
    # A move without a new size asks nothing of the program that draws it.
    user32.SetWindowPos(hwnd, -1, 200, 120, 0, 0, 0x0041)
    time.sleep(2)
    print(f"ours after a move alone: {'empty' if black(grab(hwnd)[2]) else 'drawn'}")
    desktop("desktop-after-a-move.png")


def drawn(hwnd, tries=20):
    """A capture with something in it. A runner's display sometimes gives
    back nothing for a while; this waits for it, and gives up loudly."""
    for _ in range(tries):
        width, height, crop = grab(hwnd)
        if not black(crop):
            return width, height, crop
        user32.InvalidateRect(hwnd, None, True)
        time.sleep(1)
    # What there is to see instead, for whoever looks into it.
    print(f"window hung: {bool(user32.IsHungAppWindow(hwnd))}, "
          f"visible: {bool(user32.IsWindowVisible(hwnd))}, iconic: {bool(user32.IsIconic(hwnd))}")
    stacks(hwnd)
    desktop("desktop-when-empty.png")
    other(hwnd)
    raise RuntimeError("every capture of the window came back empty")


def shot(hwnd, path):
    width, height, crop = drawn(hwnd)
    png(path, width, height, crop)
    print(f"{path}: {width}x{height}")


class Recorder:
    """Frames of the window, about `fps` a second, each with its time; and
    the steps of the tour with theirs, for captions and a drawn pointer.
    Frames are taken on the calling thread while the tour plays on another.
    packaging/promo/tour.py makes the video."""

    def __init__(self, hwnd, folder, fps=15):
        self.hwnd, self.folder, self.fps = hwnd, Path(folder), fps
        self.folder.mkdir(parents=True, exist_ok=True)
        self.events, self.count, self.empty = [], 0, 0
        self.start = time.perf_counter()

    def now(self):
        return time.perf_counter() - self.start

    def record(self, play):
        drawn(self.hwnd)
        self.start = time.perf_counter()
        player = threading.Thread(target=play, daemon=True)
        player.start()
        with open(self.folder / "frames.bin", "wb") as out:
            while player.is_alive():
                began = time.perf_counter()
                at = self.now()
                width, height, crop = grab(self.hwnd)
                if black(crop):
                    self.empty += 1
                else:
                    packed = zlib.compress(crop, 1)
                    out.write(struct.pack("<dIII", at, width, height, len(packed)) + packed)
                    self.count += 1
                time.sleep(max(0, 1 / self.fps - (time.perf_counter() - began)))
        (self.folder / "events.json").write_text(json.dumps({"end": self.now(), "events": self.events}, indent=1))
        print(f"tour: {self.count} frames in {self.now():.1f} s, {self.empty} empty ones left out")
        if self.count < 10 * self.fps:
            raise RuntimeError("the tour recorded too few frames to make a video")

    def step(self, caption):
        self.events.append({"t": self.now(), "caption": caption})

    def click(self, x, y):
        seen = frame(self.hwnd)
        self.events.append({"t": self.now(), "click": [x - seen.left, y - seen.top]})
        click(x, y)


def tour(hwnd, folder):
    """What the app does, at a person's pace."""
    rec = Recorder(hwnd, folder)

    def play():
        def search(text, caption):
            rec.step(caption)
            rec.click(*client(hwnd, 700, 39))
            chord(0x11, 0x41)  # Ctrl+A
            type_text(text, 0.13)
            away()
            time.sleep(2.4)

        rec.step("Every file and folder on your PC, indexed in seconds")
        time.sleep(2.5)
        search("invoice", "Type part of a name. Results appear with every keystroke")
        search("report ext:pdf", "Narrow it down with filters such as ext:pdf")
        search("content:revenue ext:txt", "Search the text inside files with content:")
        search(r"regex:^IMG_41[0-4]\d\.jpg$", "Match exact name patterns with regex:")
        rec.step("Browse one location from the sidebar")
        rec.click(*client(hwnd, 700, 39))
        chord(0x11, 0x41)
        key(0x2E)  # Delete: an empty search lists everything
        key(0x2E, True)
        time.sleep(0.6)
        rec.click(*client(hwnd, 80, 483))
        away()
        time.sleep(2.6)
        rec.step("Settings in the Windows 11 style: light, dark and low memory")
        rec.click(*client(hwnd, 28, -27))
        away()
        time.sleep(3.2)

    rec.record(play)


def session(exe, out, roots, theme, steps, then=None):
    configure(roots, theme)
    # Its own account of every search and frame, told below if this fails.
    account = Path("trace.txt")
    began = time.perf_counter()
    app = subprocess.Popen([exe], stderr=open(account, "wb"), env={**os.environ, "BIT_TRACE": "1"})
    print(f"started {theme} session, process {app.pid}")
    try:
        hwnd = window(app.pid)
        place(hwnd)
        user32.SetForegroundWindow(hwnd)
        time.sleep(8)  # Let the index settle.
        for name, act in steps:
            act(hwnd)
            shot(hwnd, out / name)
        if then:
            then(hwnd)
    except RuntimeError:
        print(f"the app after {time.perf_counter() - began:.1f} s said last:")
        print("\n".join(account.read_text("utf-8", "replace").splitlines()[-60:]))
        raise
    finally:
        subprocess.run(["taskkill", "/F", "/IM", Path(exe).name], capture_output=True)
        app.wait(timeout=30)
        time.sleep(1)


def main():
    exe, out = sys.argv[1], Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    display(1920, 1080)
    roots = files()
    # The first window on a fresh machine can come up before its renderer
    # draws anything. One launch, uncounted, takes that.
    session(exe, out, roots, "Light", [])

    def settings(hwnd):
        click(*client(hwnd, 28, -27))
        away()

    session(exe, out, roots, "Light", [
        ("1-search-light.png", lambda h: search(h, "invoice")),
        ("3-inside-files-light.png", lambda h: search(h, "content:revenue ext:txt")),
        ("5-settings-light.png", settings),
    ])
    session(exe, out, roots, "Dark", [
        ("2-filters-dark.png", lambda h: search(h, "report ext:pdf")),
        ("4-pattern-dark.png", lambda h: search(h, r"regex:^IMG_41[0-4]\d\.jpg$")),
    ])
    if "--tour" in sys.argv:
        session(exe, out, roots, "Light", [], then=lambda h: tour(h, out.parent / "tour"))


if __name__ == "__main__":
    main()
