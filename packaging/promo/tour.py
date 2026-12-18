"""The tour video, from the frames the Store screenshots workflow records.

    python3 packaging/promo/tour.py <tour-frames folder> <output folder>

The folder holds frames.bin and events.json from
packaging/store_screenshots.py --tour. Writes:
  tour-1080.mp4   1920 x 1080 H.264, for the Microsoft Store trailer and YouTube
  tour-720.mp4    1280 x 720 H.264, for the website
  tour-720.webm   1280 x 720 VP9, for the website
  tour-poster.jpg the frame the website shows before playing
  tour-poster-1080.jpg the same at 1920 x 1080, for the Store trailer's thumbnail
Needs ffmpeg with libx264 and libvpx-vp9, and Pillow.
"""
import bisect
import json
import math
import struct
import subprocess
import sys
import zlib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parents[2]
W, H, FPS = 1920, 1080, 30
# Where the app's window sits in the video, scaled from its 1600 x 900.
WIN = (192, 176, 1536, 864)
INK, ACCENT = (11, 27, 58), (20, 86, 234)


def font(size, bold=False):
    return ImageFont.truetype(str(ROOT / "assets" / ("Inter-620.ttf" if bold else "Inter-420.ttf")), size)


def gradient(top, bottom, size=(W, H)):
    mask = Image.linear_gradient("L").resize(size)
    return Image.composite(Image.new("RGB", size, bottom), Image.new("RGB", size, top), mask)


def frames(folder):
    """Each frame's time and its compressed pixels, in order."""
    data = (folder / "frames.bin").read_bytes()
    out, at = [], 0
    while at < len(data):
        t, width, height, size = struct.unpack_from("<dIII", data, at)
        at += struct.calcsize("<dIII")
        out.append((t, width, height, data[at:at + size]))
        at += size
    return out


def backdrop():
    base = gradient((245, 249, 255), (227, 241, 255))
    shadow = Image.new("L", (W, H), 0)
    x, y, w, h = WIN
    ImageDraw.Draw(shadow).rounded_rectangle((x + 6, y + 22, x + w - 6, y + h + 18), 18, fill=90)
    shadow = shadow.filter(ImageFilter.GaussianBlur(28))
    base.paste(Image.new("RGB", (W, H), (10, 31, 92)), (0, 0), shadow)
    icon = Image.open(ROOT / "assets/icon.png").convert("RGBA").resize((52, 52), Image.LANCZOS)
    base.paste(icon, (72, 50), icon)
    ImageDraw.Draw(base).text((136, 76), "BitEverything", font=font(32, True), fill=INK, anchor="lm")
    return base


def window_mask():
    mask = Image.new("L", WIN[2:], 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, WIN[2] - 1, WIN[3] - 1), 12, fill=255)
    return mask


def pointer(draw, x, y):
    """An arrow pointer, white with a dark outline, tip at (x, y)."""
    shape = [(0, 0), (0, 26), (7, 20), (12, 31), (17, 29), (12, 18), (21, 18)]
    pts = [(x + a, y + b) for a, b in shape]
    draw.polygon(pts, fill=(255, 255, 255), outline=(20, 20, 20), width=2)


def end_card():
    card = gradient((42, 139, 255), (10, 42, 138))
    d = ImageDraw.Draw(card)
    icon = Image.open(ROOT / "assets/icon.png").convert("RGBA").resize((200, 200), Image.LANCZOS)
    card.paste(icon, ((W - 200) // 2, 250), icon)
    d.text((W // 2, 530), "BitEverything", font=font(84, True), fill="white", anchor="mm")
    d.text((W // 2, 630), "Find any file. As you type.", font=font(44), fill=(216, 232, 255), anchor="mm")
    d.text((W // 2, 760), "Free and open source for Windows, macOS and Linux",
           font=font(32, True), fill="white", anchor="mm")
    d.text((W // 2, 820), "github.com/lewisjohnvillamor/BitEverything", font=font(30), fill=(188, 212, 255), anchor="mm")
    return card


def main():
    src, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    shots = frames(src)
    log = json.loads((src / "events.json").read_text())
    captions = [(e["t"], e["caption"]) for e in log["events"] if "caption" in e]
    clicks = [(e["t"], e["click"]) for e in log["events"] if "click" in e]
    times = [s[0] for s in shots]
    end = min(log["end"], times[-1]) + 0.2
    base, mask, card = backdrop(), window_mask(), end_card()
    caption_font = font(40, True)
    scale_x, scale_y = WIN[2] / shots[0][1], WIN[3] / shots[0][2]
    cache = {}

    def window(i):
        if i not in cache:
            cache.clear()
            _, width, height, packed = shots[i]
            img = Image.frombuffer("RGB", (width, height), zlib.decompress(packed), "raw", "BGRX", 0, 1)
            cache[i] = img.resize(WIN[2:], Image.LANCZOS)
        return cache[i]

    total = math.ceil(end * FPS) + 3 * FPS
    master = out / "tour-1080.mp4"
    encode = subprocess.Popen(
        ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
         "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-preset", "slow", "-crf", "20", "-pix_fmt", "yuv420p",
         "-movflags", "+faststart", str(master)], stdin=subprocess.PIPE)
    poster = None
    for n in range(total):
        t = n / FPS
        if t <= end:
            img = base.copy()
            i = max(0, bisect.bisect_right(times, t) - 1)
            img.paste(window(i), WIN[:2], mask)
            d = ImageDraw.Draw(img)
            # The caption of the step under way, fading in over a third of a second.
            shown = [c for c in captions if c[0] <= t + 0.15]
            if shown:
                since, text = shown[-1]
                fade = min(1.0, max(0.0, (t - since + 0.15) / 0.35))
                colour = tuple(int(245 + (v - 245) * fade) for v in INK)
                d.text((W // 2, 120), text, font=caption_font, fill=colour, anchor="mm")
            # A pointer where the tour clicks, from just before to just after,
            # with a ring that grows as it clicks.
            for at, (x, y) in clicks:
                if at - 0.45 <= t <= at + 0.9:
                    px, py = WIN[0] + x * scale_x, WIN[1] + y * scale_y
                    ring = t - at - 0.1
                    if 0 <= ring <= 0.45:
                        r = 10 + 60 * ring
                        alpha = int(255 * (1 - ring / 0.45))
                        layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
                        ImageDraw.Draw(layer).ellipse((px - r, py - r, px + r, py + r),
                                                      outline=ACCENT + (alpha,), width=5)
                        img.paste(layer, (0, 0), layer)
                        d = ImageDraw.Draw(img)
                    pointer(d, px, py)
            if poster is None and len(captions) > 1 and t >= captions[1][0] + 2.0:
                poster = img.copy()
        else:
            # The closing card, crossfading in over half a second.
            fade = min(1.0, (t - end) / 0.5)
            img = Image.blend(last, card, fade) if fade < 1 else card
        last = img if t <= end else last
        encode.stdin.write(img.tobytes())
    encode.stdin.close()
    if encode.wait():
        raise SystemExit("ffmpeg failed")
    (poster or last).save(out / "tour-poster-1080.jpg", quality=88, optimize=True)
    (poster or last).resize((1280, 720), Image.LANCZOS).save(out / "tour-poster.jpg", quality=86, optimize=True)
    small = ["-vf", "scale=1280:720:flags=lanczos", "-an"]
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(master), *small, "-c:v", "libx264",
                    "-preset", "slow", "-crf", "24", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
                    str(out / "tour-720.mp4")], check=True)
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(master), *small, "-c:v", "libvpx-vp9",
                    "-crf", "36", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "2",
                    str(out / "tour-720.webm")], check=True)
    for f in sorted(out.iterdir()):
        print(f, f"{f.stat().st_size / 1e6:.1f} MB")
    print(f"{total / FPS:.1f} s, {len(shots)} captured frames over {end:.1f} s")


if __name__ == "__main__":
    main()
