"""Promotional images built from the app's real Windows screenshots.

    python3 packaging/promo/render.py <screenshots folder> <output folder>

The screenshots folder is what the Store screenshots workflow produces.
Needs Chrome or Chromium: set CHROME to its path if it is not on PATH.
Writes 1920 x 1080 tiles for the Microsoft Store listing and 1080 x 1080
squares for social posts. Every figure on them is a measured one, from
docs/headtohead.md; keep them in step when that changes.
"""
import base64
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def data(path):
    kind = "svg+xml" if path.suffix == ".svg" else path.suffix.lstrip(".")
    return f"data:image/{kind};base64," + base64.b64encode(path.read_bytes()).decode()


FONT = f"""
@font-face {{ font-family: Inter; font-weight: 400; src: url({data(ROOT / 'assets/Inter-420.ttf').replace('image/ttf', 'font/ttf')}); }}
@font-face {{ font-family: Inter; font-weight: 700; src: url({data(ROOT / 'assets/Inter-620.ttf').replace('image/ttf', 'font/ttf')}); }}
"""

STYLE = FONT + """
* { box-sizing: border-box; margin: 0; }
body { font-family: Inter, sans-serif; color: #0b1b3a; overflow: hidden; }
.slide { position: relative; overflow: hidden; display: flex; flex-direction: column; }
.light { background: radial-gradient(120% 90% at 85% 0%, #e3f1ff 0%, #f5f9ff 45%, #ffffff 100%); }
.deep { background: radial-gradient(120% 100% at 80% 0%, #2a8bff 0%, #1456ea 45%, #0a2a8a 100%); color: #fff; }
.grid::before { content: ""; position: absolute; inset: 0; opacity: .5;
  background-image: linear-gradient(#0b1b3a0a 1px, transparent 1px), linear-gradient(90deg, #0b1b3a0a 1px, transparent 1px);
  background-size: 48px 48px; }
.deep.grid::before { background-image: linear-gradient(#ffffff12 1px, transparent 1px), linear-gradient(90deg, #ffffff12 1px, transparent 1px); }
.brand { display: flex; align-items: center; gap: .45em; font-weight: 700; position: relative; }
.brand img { width: 1.6em; height: 1.6em; }
h1 { font-weight: 700; letter-spacing: -.025em; line-height: 1.04; position: relative; }
h1 em { font-style: normal; background: linear-gradient(90deg, #1887ff, #1456ea); -webkit-background-clip: text; color: transparent; }
.deep h1 em { background: linear-gradient(90deg, #9fe0ff, #ffffff); -webkit-background-clip: text; }
p.lead { color: #3b4b6b; line-height: 1.4; position: relative; }
.deep p.lead { color: #d8e8ff; }
.chips { display: flex; flex-wrap: wrap; gap: .5em; position: relative; }
.chip { background: #1456ea; color: #fff; border-radius: 999px; padding: .5em 1.05em; font-weight: 700; white-space: nowrap; }
.chip.soft { background: #fff; color: #1456ea; box-shadow: 0 2px 10px #1456ea22; }
.deep .chip { background: #ffffff1f; color: #fff; border: 1px solid #ffffff40; }
.device { position: absolute; background: #0d1424; border-radius: 22px; padding: 12px;
  box-shadow: 0 40px 90px #0a1f5c40, 0 8px 24px #0a1f5c30; }
.device img { display: block; width: 100%; border-radius: 10px; }
.device::after { content: ""; position: absolute; left: 50%; bottom: -46px; width: 26%; height: 46px;
  transform: translateX(-50%); background: linear-gradient(#c8d2e2, #9eabc2); clip-path: polygon(12% 0, 88% 0, 100% 100%, 0 100%); }
.card { position: absolute; background: #fff; border-radius: 18px; padding: 18px 22px;
  box-shadow: 0 18px 44px #0a1f5c2e; color: #0b1b3a; }
.card b { display: block; font-size: 30px; letter-spacing: -.02em; color: #1456ea; }
.card span { display: block; font-size: 16px; color: #50607e; margin-top: 4px; }
.code { font-family: Consolas, "DejaVu Sans Mono", monospace; background: #eef5ff; color: #1456ea;
  border-radius: 8px; padding: .12em .45em; font-weight: 400; }
.foot { position: absolute; color: #6a7a98; font-size: 15px; }
.deep .foot { color: #bcd4ff; }
"""


def page(width, height, body, kind="light"):
    return f"""<!doctype html><html><head><meta charset="utf-8"><style>{STYLE}</style></head>
<body><div class="slide {kind} grid" style="width:{width}px;height:{height}px">{body}</div></body></html>"""


def device(shot, left, top, width, tilt=0):
    turn = f"transform: perspective(2400px) rotateY({tilt}deg);" if tilt else ""
    return f'<div class="device" style="left:{left}px;top:{top}px;width:{width}px;{turn}"><img src="{data(shot)}"></div>'


def brand(size, top=56, left=72):
    return (f'<div class="brand" style="position:absolute;left:{left}px;top:{top}px;font-size:{size}px">'
            f'<img src="{data(ROOT / "assets/icon.svg")}">BitEverything</div>')


def text(left, top, width, title, lead, chips, size=74, lead_size=26, chip_size=19, soft=False):
    chip = "chip soft" if soft else "chip"
    return f"""<div style="position:absolute;left:{left}px;top:{top}px;width:{width}px;display:flex;flex-direction:column;gap:26px">
  <h1 style="font-size:{size}px">{title}</h1>
  <p class="lead" style="font-size:{lead_size}px">{lead}</p>
  <div class="chips" style="font-size:{chip_size}px">{''.join(f'<span class="{chip}">{c}</span>' for c in chips)}</div>
</div>"""


MEASURED = "Measured on Windows with 2.46 million files and folders. Details: github.com/lewisjohnvillamor/BitEverything"


def store(shots):
    """1920 x 1080 tiles, in the order to upload them."""
    s = lambda n: shots / n
    return [
        ("store-1-hero.png", page(1920, 1080, brand(34) + text(
            72, 210, 640, "Find any file.<br><em>As you type.</em>",
            "Search every drive on your PC by the part of a name you remember. Offline, private, no account.",
            ["Every drive at once", "Results per keystroke", "100% offline"], size=92, lead_size=28)
            + device(s("1-search-light.png"), 800, 150, 1180, tilt=-8)
            + '<div class="card" style="left:760px;top:690px"><b>&lt; 10 ms</b><span>most searches, 2.46 million files</span></div>'
            + f'<div class="foot" style="left:72px;bottom:40px">{MEASURED}</div>')),
        ("store-2-filters.png", page(1920, 1080, brand(30) + text(
            72, 200, 600, "Filters that think <em>like you do.</em>",
            'Narrow millions of results in a few keystrokes: <span class="code">ext:pdf</span> '
            '<span class="code">size:&gt;10mb</span> <span class="code">date:7d</span> <span class="code">-draft</span>',
            ["Type", "Size", "Date", "Folder", "Exclude a word"], size=78)
            + device(s("2-filters-dark.png"), 740, 170, 1120))),
        ("store-3-inside.png", page(1920, 1080, brand(30, left=72) + text(
            72, 200, 600, "Search <em>inside files</em> and by pattern.",
            'Find the text you wrote with <span class="code">content:</span>, or exact name patterns with '
            '<span class="code">regex:</span>, read on your PC only when you ask.',
            ["Text inside files", "Regular expressions", "Accents in any case"], size=78)
            + device(s("4-pattern-dark.png"), 1000, 96, 860)
            + device(s("3-inside-files-light.png"), 760, 470, 800))),
        ("store-4-light.png", page(1920, 1080, brand(34) + text(
            72, 210, 680, "Light on your PC. <em>Instant on restart.</em>",
            "The index stays on disk between launches and catches up from the NTFS change journal, so it is "
            "searchable again in under a second.",
            ["~130 MB for 2.46 M files", "Reopens in 0.6 s", "Low-memory mode"], size=82, soft=True)
            + device(s("1-search-light.png"), 820, 170, 1060)
            + '<div class="card" style="left:770px;top:790px"><b>0.6 s</b><span>from launch to searchable, 2.46 M files</span></div>'
            + '<div class="card" style="left:1120px;top:820px"><b>~130 MB</b><span>memory for the whole index</span></div>'
            + f'<div class="foot" style="left:72px;bottom:40px">{MEASURED}</div>', kind="deep")),
        ("store-5-settings.png", page(1920, 1080, brand(30) + text(
            72, 200, 620, "Feels native <em>on Windows.</em>",
            "Segoe UI, your accent colour, light and dark themes, a quick-search shortcut and a tray icon. "
            "Nothing leaves your device.",
            ["No account", "No telemetry", "Open source (MIT)"], size=82)
            + device(s("5-settings-light.png"), 760, 150, 1100))),
    ]


def social(shots):
    """1080 x 1080 posts."""
    s = lambda n: shots / n
    return [
        ("social-1-launch.png", page(1080, 1080, f"""
<div style="position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:28px">
  <h1 style="font-size:68px;text-align:center">Find any file.<br><em>Instantly.</em></h1>
  <img src="{data(ROOT / 'assets/icon.svg')}" style="width:220px;height:220px;margin-top:30px;filter:drop-shadow(0 30px 50px #0a1f5c80);position:relative">
  <div style="font-size:52px;font-weight:700;position:relative">BitEverything</div>
  <div style="font-size:24px;color:#d8e8ff;position:relative">Instant file search for Windows · offline · free</div>
  <div class="chips" style="font-size:20px;margin-top:18px;justify-content:center"><span class="chip">Every drive</span><span class="chip">Search inside files</span><span class="chip">No account</span></div>
  <div style="font-size:22px;font-weight:700;margin-top:26px;padding:.7em 1.4em;border-radius:999px;background:#fff;color:#1456ea;position:relative">Coming to the Microsoft Store</div>
</div>""", kind="deep")),
        ("social-2-search.png", page(1080, 1080, brand(26, top=48, left=60) + text(
            60, 120, 960, "Every keystroke. <em>Every drive.</em>",
            "Results as you type across millions of files, most in under 10 milliseconds.",
            ["Every drive at once", "Filters", "Offline"], size=60, lead_size=24, chip_size=18)
            + device(s("1-search-light.png"), 60, 470, 1020))),
        ("social-3-inside.png", page(1080, 1080, brand(26, top=48, left=60) + text(
            60, 120, 960, "Search <em>inside files.</em>",
            'Type <span class="code">content:</span> to find the words in your documents, or '
            '<span class="code">regex:</span> for exact patterns.',
            ["Text inside files", "Regular expressions"], size=60, lead_size=24, chip_size=18)
            + device(s("4-pattern-dark.png"), 60, 470, 1020))),
        ("social-4-light.png", page(1080, 1080, brand(26, top=48, left=60) + text(
            60, 120, 960, "Light, private, <em>offline.</em>",
            "About 130 MB for 2.46 million files. Back in under a second after a restart. No account, no telemetry.",
            ["No account", "No telemetry", "Open source"], size=60, lead_size=24, chip_size=18, soft=True)
            + device(s("5-settings-light.png"), 60, 470, 1020)
            + '<div class="foot" style="left:60px;top:400px;font-size:14px">Measured on Windows with 2.46 million files and folders.</div>',
            kind="deep")),
    ]


def chrome():
    for name in [os.environ.get("CHROME"), "/opt/pw-browsers/chromium-1243/chrome-linux64/chrome",
                 "chromium", "google-chrome", "chrome"]:
        if name and (Path(name).exists() or shutil.which(name)):
            return name
    raise SystemExit("Chrome or Chromium is needed; set CHROME to its path")


def main():
    shots, out = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    browser = chrome()
    with tempfile.TemporaryDirectory() as work:
        for (width, height), slides in [((1920, 1080), store(shots)), ((1080, 1080), social(shots))]:
            for name, html in slides:
                source = Path(work) / (name + ".html")
                source.write_text(html, encoding="utf8")
                subprocess.run([browser, "--headless", "--no-sandbox", "--hide-scrollbars",
                                "--force-device-scale-factor=1", f"--window-size={width},{height}",
                                "--virtual-time-budget=2000", f"--screenshot={out / name}",
                                source.as_uri()], check=True, capture_output=True)
                print(out / name)


if __name__ == "__main__":
    main()
