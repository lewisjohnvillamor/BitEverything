# Site media

Every clip and still in `public/media/` is the real Windows app. The clips are cut from
`marketing/video/tour-1080.mp4` (made by `packaging/promo/tour.py`), cropped to
the app window only, so the tour's captions, figures scene and end card are
left out. The pointer and click ring in some clips are the tour's own overlay,
drawn where the recorded clicks landed.

## Clips

Silent (no audio track), 30 fps, 16:9. Each loop ends with a 0.4 s fade back
to its first frame, so it repeats without a jump. The poster is the frame at
the clip's poster time (the result moment), and the page starts the video at
that second (`at` in `Clip.astro`, sent as `#t=` on the video URL).

| Name        | Tour time (s) | Length | Poster (s) | What it shows                                |
|-------------|---------------|--------|------------|----------------------------------------------|
| `search`    | 2.4 to 6.8    | 4.4 s  | 2.5        | Click the box, type `invoice`, 50 results     |
| `filters`   | 7.3 to 11.5   | 4.2 s  | 2.5        | Type `report ext:pdf`, 4 results              |
| `content`   | 13.1 to 18.6  | 5.5 s  | 4.0        | Type `content:revenue ext:txt`, 4 matches      |
| `regex`     | 20.0 to 25.6  | 5.6 s  | 3.8        | Type `regex:^IMG_41[0-4]\d\.jpg$`, 100 results |
| `locations` | 27.6 to 31.6  | 4.0 s  | 2.8        | Click Pictures in the sidebar, list narrows    |
| `settings`  | 31.5 to 35.5  | 4.0 s  | 0          | Click Settings, the dialog opens               |

Files per clip: `NAME-1280.webm`, `NAME-1280.mp4`, `NAME-640.webm`,
`NAME-640.mp4`, `NAME-poster.webp`, `NAME-poster.jpg` (posters are 1280 x 720).

The window sits at x 192, y 176, 1536 x 864 in the 1920 x 1080 tour
(`WIN` in `tour.py`). Its rounded corners show a few pixels of the tour's
light blue backdrop.

### Commands

For each clip, with `A` its start, `L` its length and `T = L - 0.4`:

```sh
# 1. Lossless master: crop the window, fade the last 0.4 s into the first frame
ffmpeg -ss A -t L -i marketing/video/tour-1080.mp4 -filter_complex \
  "[0:v]crop=1536:864:192:176,fps=30,settb=1/30,split=2[m][f];\
   [f]trim=end_frame=1,loop=loop=12:size=1:start=0,setpts=N/30/TB,settb=1/30[st];\
   [m][st]xfade=transition=fade:duration=0.4:offset=T,format=yuv444p[v]" \
  -map "[v]" -an -c:v ffv1 NAME.mkv

# 2. WebM, VP9 two-pass (W is 1280 or 640, H is 720 or 360; CRF 30 at 1280, 32 at 640)
ffmpeg -i NAME.mkv -vf "scale=W:H:flags=lanczos,format=yuv420p" -an -c:v libvpx-vp9 \
  -b:v 0 -crf 30 -row-mt 1 -tile-columns 2 -g 240 -pass 1 -deadline good -cpu-used 4 -f webm /dev/null
ffmpeg -i NAME.mkv -vf "scale=W:H:flags=lanczos,format=yuv420p" -an -c:v libvpx-vp9 \
  -b:v 0 -crf 30 -row-mt 1 -tile-columns 2 -g 240 -pass 2 -deadline good -cpu-used 1 NAME-W.webm

# 3. MP4, H.264 High (CRF 22 at 1280, 23 at 640)
ffmpeg -i NAME.mkv -vf "scale=W:H:flags=lanczos,format=yuv420p" -an -c:v libx264 \
  -profile:v high -preset veryslow -crf 22 -pix_fmt yuv420p -movflags +faststart NAME-W.mp4

# 4. Posters, at the poster time P
ffmpeg -ss P -i NAME.mkv -vf scale=1280:720:flags=lanczos -frames:v 1 -q:v 3 NAME-poster.jpg
ffmpeg -ss P -i NAME.mkv -vf scale=1280:720:flags=lanczos -frames:v 1 -c:v libwebp -quality 82 NAME-poster.webp
```

### Phone cuts (`search`, `filters`, `content`, `regex`)

Below 640 px the hero shows a square of the search box and the first rows.
It is cut from the master at native pixels (452 x 452 at x 203, y 31 of the
1536 x 864 window), scaled to 720 x 720: `NAME-crop.webm` (VP9, CRF 36,
two-pass as above), `NAME-crop.mp4` (H.264, CRF 22) and
`NAME-crop-poster.{webp,jpg}` at the poster time.

```sh
C="crop=452:452:203:31,scale=720:720:flags=lanczos"
ffmpeg -ss P -i NAME.mkv -vf $C -frames:v 1 -q:v 3 NAME-crop-poster.jpg
ffmpeg -ss P -i NAME.mkv -vf $C -frames:v 1 -c:v libwebp -quality 82 NAME-crop-poster.webp
ffmpeg -i NAME.mkv -vf "$C,format=yuv420p" -an -c:v libvpx-vp9 -b:v 0 -crf 36 -row-mt 1 -g 240 \
  -pass 1 -deadline good -cpu-used 4 -f webm /dev/null
ffmpeg -i NAME.mkv -vf "$C,format=yuv420p" -an -c:v libvpx-vp9 -b:v 0 -crf 36 -row-mt 1 -g 240 \
  -pass 2 -deadline good -cpu-used 1 NAME-crop.webm
ffmpeg -i NAME.mkv -vf "$C,format=yuv420p" -an -c:v libx264 -profile:v high -preset veryslow \
  -crf 22 -pix_fmt yuv420p -movflags +faststart NAME-crop.mp4
```

## Stills

Crops of the 1600 x 900 captures in
`marketing/store-submission/screenshots/plain/`, at native pixels (show them at
half size for 2x screens). PNG saved by Pillow, then `optipng -o2`; WebP at
quality 88.

| Name                  | Source                  | Crop (x0, y0, x1, y1)  | Size        |
|-----------------------|-------------------------|------------------------|-------------|
| `still-results-light` | `1-search-light.png`    | 208, 31, 1600, 814     | 1392 x 783  |
| `still-filters-dark`  | `2-filters-dark.png`    | 0, 0, 1200, 630        | 1200 x 630  |
| `still-regex-dark`    | `4-pattern-dark.png`    | 208, 31, 1600, 814     | 1392 x 783  |

`still-filters-dark` is 1200 x 630, the usual size for a social preview card.

## README GIF

`docs/media/search.gif` and `docs/media/search.mp4` are the `search` clip at
800 px:

```sh
ffmpeg -i search.mkv -vf "fps=12,scale=800:-1:flags=lanczos,palettegen=max_colors=128:stats_mode=diff" pal.png
ffmpeg -i search.mkv -i pal.png -lavfi \
  "fps=12,scale=800:-1:flags=lanczos[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" \
  -loop 0 docs/media/search.gif
ffmpeg -i search.mkv -vf "scale=800:-2:flags=lanczos,format=yuv420p" -an -c:v libx264 \
  -profile:v high -preset veryslow -crf 22 -movflags +faststart docs/media/search.mp4
```
