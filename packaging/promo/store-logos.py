"""Store listing images for Partner Center, drawn from assets/icon.svg.

    python3 packaging/promo/store-logos.py

Writes marketing/store-submission/logos/. Needs Chrome or Chromium (set CHROME).
Box art and poster art carry the product name in the top two-thirds; the
super hero art has no text, as Partner Center asks.
"""
import base64, os, pathlib, subprocess, tempfile
ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / 'marketing/store-submission/logos'
OUT.mkdir(parents=True, exist_ok=True)
CHROME = os.environ.get('CHROME', '/opt/pw-browsers/chromium-1243/chrome-linux64/chrome')
svg = (ROOT / 'assets/icon.svg').read_text()
icon = 'data:image/svg+xml;base64,' + base64.b64encode(svg.encode()).decode()
font = 'data:font/ttf;base64,' + base64.b64encode((ROOT / 'assets/Inter-620.ttf').read_bytes()).decode()
GRAD = 'linear-gradient(172deg,#51c5ff 0%,#1887ff 30%,#1456ea 52%,#1146cf 100%)'

def page(w, h, body, css):
    return f"""<!doctype html><html><head><style>
@font-face {{ font-family: Inter; font-weight: 700; src: url({font}); }}
html,body {{ margin:0; width:{w}px; height:{h}px; overflow:hidden; }}
body {{ font-family: Inter, sans-serif; }}
{css}</style></head><body>{body}</body></html>"""

def shot(name, w, h, html):
    with tempfile.NamedTemporaryFile('w', suffix='.html', delete=False) as f:
        f.write(html)
    subprocess.run([CHROME, '--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars',
                    '--force-device-scale-factor=1', '--default-background-color=00000000',
                    f'--window-size={w},{h}', f'--screenshot={OUT / name}', 'file://' + f.name],
                   check=True, capture_output=True)

def tile(w, h, icon_frac, name_text, top_frac):
    # Icon and name both inside the top two-thirds; nothing in the bottom third.
    s = min(w, h) * icon_frac
    css = f""".bg {{ position:absolute; inset:0; background:{GRAD}; }}
.glow {{ position:absolute; inset:0; background: radial-gradient(circle at 50% {(top_frac+icon_frac*min(w,h)/h/2)*100}%, rgba(255,255,255,.22), rgba(255,255,255,0) {icon_frac*100}%); }}
.wrap {{ position:absolute; left:0; right:0; top:{h*top_frac}px; display:flex; flex-direction:column; align-items:center; }}
.icon {{ width:{s}px; height:{s}px; border-radius:{s*30/128}px; box-shadow: 0 {s*.06}px {s*.18}px rgba(8,30,90,.45), 0 0 0 {max(2,s*.012)}px rgba(255,255,255,.55); }}
.name {{ margin-top:{s*.16}px; color:#fff; font-weight:700; font-size:{w*.095}px; letter-spacing:-.01em; text-shadow:0 2px 12px rgba(8,30,90,.35); }}"""
    body = f'<div class="bg"></div><div class="glow"></div><div class="wrap"><img class="icon" src="{icon}">' + (f'<div class="name">{name_text}</div>' if name_text else '') + '</div>'
    return page(w, h, body, css)

for scale in (1, 2):
    shot(f'box-art-1x1-{1080*scale}x{1080*scale}.png', 1080*scale, 1080*scale, tile(1080*scale, 1080*scale, .36, 'BitEverything', .13))
    shot(f'poster-art-2x3-{720*scale}x{1080*scale}.png', 720*scale, 1080*scale, tile(720*scale, 1080*scale, .46, 'BitEverything', .17))
    shot(f'super-hero-art-16x9-{1920*scale}x{1080*scale}.png', 1920*scale, 1080*scale, tile(1920*scale, 1080*scale, .42, '', .21))
# App tile icon: the icon itself, no text.
css = '.icon { width:300px; height:300px; display:block; }'
shot('app-tile-icon-1x1-300x300.png', 300, 300, page(300, 300, f'<img class="icon" src="{icon}">', css))
