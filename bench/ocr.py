#!/usr/bin/env python3
"""Makes pictures with known words, and scores how many were read.

  python3 bench/ocr.py make FOLDER [COUNT]
  cargo run --release --no-default-features --example ocr -- FOLDER/*.* > read.jsonl
  python3 bench/ocr.py score FOLDER/truth/words.json read.jsonl

The pictures are the same every time: screenshots of a file list and a
message, light and dark, receipts photographed a little askew, and two large
photographs a camera stored on their side. Making them needs Pillow.
"""
import json
import pathlib
import random
import re
import statistics
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORDS = """account address agenda answer apartment autumn balance battery blanket board
bridge budget camera carpet cheese coffee contract corner customer deadline delivery
document driver estimate evening factory folder garden harbour holiday insurance invoice
journey kitchen ladder letter library machine market meeting monitor morning notebook
office orange package painter passport payment pencil picture planner printer project
quarter receipt repair report river sandwich schedule shelter signature station summary
sunday teacher ticket tomorrow transfer umbrella vacation village water weather window
winter workshop yellow""".split()
ENDS = "pdf docx xlsx png jpg txt zip".split()


def font(size, plain=True):
    from PIL import ImageFont

    if plain:
        return ImageFont.truetype(str(ROOT / "assets/Inter-420.ttf"), size)
    return ImageFont.load_default(size)


def screenshot(rng):
    from PIL import Image, ImageDraw

    dark = rng.random() < 0.5
    back, ink, faint = ("#1e1e22", "#ececf0", "#a0a0a8") if dark else ("#ffffff", "#1a1a1e", "#5c5c66")
    # As on a screen at normal, one and a half and double size.
    scale = rng.choice([1, 1.5, 2])
    px = lambda n: int(n * scale)
    image = Image.new("RGB", (px(960), px(600)), back)
    draw = ImageDraw.Draw(image)
    lines = []

    def put(x, y, text, size, colour):
        draw.text((px(x), px(y)), text, font=font(px(size)), fill=colour)
        lines.append(text)

    put(24, 16, " ".join(rng.sample(WORDS, 3)).title(), 20, ink)
    for row in range(11):
        y = 60 + row * 26
        name = "-".join(rng.sample(WORDS, 2))
        put(24, y, f"{name}.{rng.choice(ENDS)}", 13, ink)
        put(420, y, f"{rng.randint(2, 990)} KB", 13, faint)
        put(560, y, f"{rng.randint(2019, 2026)}-{rng.randint(1, 12):02}-{rng.randint(1, 28):02}", 13, faint)
    for row in range(7):
        put(24, 370 + row * 28, " ".join(rng.sample(WORDS, 9)).capitalize() + ".", 15, ink)
    return image, lines


def receipt(rng):
    from PIL import Image, ImageChops, ImageDraw, ImageFilter

    paper = Image.new("L", (900, 1500), 246)
    draw = ImageDraw.Draw(paper)
    lines, y = [], 60

    def put(text, size=36, x=70, right=None):
        kind = font(size, plain)
        if right:
            x = right - draw.textlength(text, font=kind)
        draw.text((x, y), text, font=kind, fill=rng.randint(20, 70))
        lines.append(text)

    plain = rng.random() < 0.5
    put(" ".join(rng.sample(WORDS, 2)).upper(), 56)
    y += 100
    put(f"{rng.randint(1, 250)} {rng.choice(WORDS)} street".title())
    y += 60
    put(f"{rng.randint(1, 28):02}/{rng.randint(1, 12):02}/2026 {rng.randint(8, 21)}:{rng.randint(10, 59)}")
    y += 90
    total = 0
    for _ in range(rng.randint(8, 13)):
        price = rng.randint(120, 9900)
        total += price
        put(" ".join(rng.sample(WORDS, 2)).title())
        put(f"{price / 100:.2f}", right=830)
        y += 66
    y += 30
    put("TOTAL", 48)
    put(f"{total / 100:.2f}", 48, right=830)
    y += 110
    put("Thank you for your visit")
    # Laid on a table, a little askew, softly lit and with the grain of a
    # phone's camera.
    paper = paper.rotate(rng.uniform(-2.5, 2.5), expand=True, fillcolor=110, resample=Image.Resampling.BICUBIC)
    image = Image.new("L", (paper.width + 160, paper.height + 160), 110)
    image.paste(paper, (80, 80))
    light = Image.linear_gradient("L").resize(image.size).point(lambda v: 195 + v * 60 // 255)
    image = ImageChops.multiply(image, light).filter(ImageFilter.GaussianBlur(0.9))
    grain = Image.frombytes("L", image.size, rng.randbytes(image.width * image.height)).point(lambda v: v // 14)
    return ImageChops.subtract(image, grain).convert("RGB"), lines


def turned(rng):
    from PIL import Image

    image, lines = receipt(rng)
    held = Image.new("RGB", (3600, 4800), "#6e6e6e")
    image = image.resize((image.width * 5 // 2, image.height * 5 // 2))
    held.paste(image, (400, 200))
    return held.rotate(90, expand=True), lines


def make(folder, count):
    from PIL import Image

    (folder / "truth").mkdir(parents=True, exist_ok=True)
    truth = {}
    for i in range(count):
        rng = random.Random(i)
        kind = screenshot if i % 2 == 0 else receipt
        image, truth_lines = kind(rng)
        name = f"{kind.__name__}-{i:03}.{'png' if i % 2 == 0 else 'jpg'}"
        image.save(folder / name, **({} if i % 2 == 0 else {"quality": 85}))
        truth[name] = truth_lines
    for i in range(2):
        image, truth_lines = turned(random.Random(1000 + i))
        turn = Image.Exif()
        turn[0x112] = 6
        name = f"turned-{i:03}.jpg"
        image.save(folder / name, quality=85, exif=turn)
        truth[name] = truth_lines
    (folder / "truth/words.json").write_text(json.dumps(truth))
    print(f"{len(truth)} pictures in {folder}")


def words(text):
    return re.findall(r"[a-z0-9]+(?:[.:/][0-9]+)*", text.lower())


def score(truth, results):
    truth = json.loads(pathlib.Path(truth).read_text())
    kinds = {}
    for line in pathlib.Path(results).read_text(encoding="utf-8").splitlines():
        read = json.loads(line)
        name = re.split(r"[\\/]", read["file"])[-1]
        want, got = words(" ".join(truth.pop(name))), words(read.get("text", ""))
        left = got[:]
        found = 0
        for word in want:
            if word in left:
                left.remove(word)
                found += 1
        kinds.setdefault(name.split("-")[0], []).append((read["ms"], found, len(want), len(got)))
        note = read.get("refused", "")
        print(f"{name:22} {read['ms']:8.1f} ms  {found:3} of {len(want):3} words  {len(got) - found:3} others  {note}")
    print()
    for kind, rows in kinds.items():
        ms = sorted(r[0] for r in rows)
        found, want, got = (sum(r[i] for r in rows) for i in (1, 2, 3))
        print(
            f"{kind}: {len(rows)} pictures, {found / want:.1%} of {want} words found, "
            f"{(got - found) / max(got, 1):.1%} of those read were wrong, "
            f"median {statistics.median(ms):.0f} ms, slowest {ms[-1]:.0f} ms"
        )
    if truth:
        sys.exit(f"Not read: {', '.join(truth)}")
    if not sum(r[1] for rows in kinds.values() for r in rows):
        sys.exit("No words were found.")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["make", folder, *count]:
            make(pathlib.Path(folder), int(count[0]) if count else 100)
        case ["score", truth, results]:
            score(truth, results)
        case _:
            sys.exit(__doc__)
