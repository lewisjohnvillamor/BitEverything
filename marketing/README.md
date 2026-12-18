# Marketing images

Ready to upload. All show the real app as it runs on Windows.

## Microsoft Store listing (`promo/store-*.png`, 1920 × 1080)

Upload in this order as the listing's screenshots:

1. `store-1-hero.png`: Find any file. As you type.
2. `store-2-filters.png`: Filters that think like you do.
3. `store-3-inside.png`: Search inside files and by pattern.
4. `store-4-light.png`: Light on your PC. Instant on restart.
5. `store-5-settings.png`: Feels native on Windows.

Figures on them are measured; see [docs/headtohead.md](../docs/headtohead.md).

## Social posts (`promo/social-*.png`, 1080 × 1080)

1. `social-1-launch.png`: launch tile. Change "Coming to the Microsoft Store" to "Now on the Microsoft Store" once the app is live.
2. `social-2-search.png`: every keystroke, every drive.
3. `social-3-inside.png`: search inside files.
4. `social-4-light.png`: light, private, offline.

## Plain app captures (`store-screenshots/*.png`, 1600 × 900)

The unedited window captures the promotional images are built from. They can also be uploaded to the Store as they are.

## Tour video (`video/`)

47 seconds, recorded from the app on Windows 11: typing, `ext:pdf`, `content:`, `regex:`, a location from the sidebar and Settings, with a caption for each step, then a scene of measured speed figures and a closing card. The music is an original track made by `packaging/promo/music.py`, so there is nothing to license; `tour.py --music <file>` swaps in a track you hold a licence for.

- `tour-1080.mp4`: 1920 × 1080 H.264 with AAC stereo, 3.3 MB. Upload as the Microsoft Store trailer (Partner Center, Store listing, Trailers), with `tour-poster-1080.jpg` as its thumbnail, or to YouTube.
- `tour-720.mp4` and `tour-720.webm`: 1280 × 720, for the website, which plays them from `site/public/video/`.
- `tour-poster.jpg`: the frame shown before it plays.

## Making them again

1. Run the **Store screenshots** workflow ([.github/workflows/screenshots.yml](../.github/workflows/screenshots.yml)) on GitHub and download its PNGs.
2. `python3 packaging/promo/render.py <those PNGs' folder> <output folder>` (needs Chrome or Chromium; headlines and figures are plain text in that script).
3. For the video: download the run's `tour-frames` artifact and run `python3 packaging/promo/tour.py <its folder> <output folder>` (needs ffmpeg with libx264 and libvpx-vp9). Copy the 720 files and poster into `site/public/video/` too.
4. Replace the files here.
