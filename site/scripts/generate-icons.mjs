// Regenerates every icon made from assets/icon.svg, and from
// assets/icon-small.svg where it is 24 pixels or less and the lines would blur.
// Run with: node scripts/generate-icons.mjs
import sharp from "sharp";
import { copyFile, readFile, writeFile } from "node:fs/promises";

const root = new URL("../../", import.meta.url);
const full = await readFile(new URL("assets/icon.svg", root));
const small = await readFile(new URL("assets/icon-small.svg", root));
const draw = (svg, size) => sharp(svg, { density: Math.max(72, 144 * (size / 128)) }).resize(size, size);
const write = async (path, image) => {
  await image.png({ compressionLevel: 9 }).toFile(new URL(path, root).pathname);
  console.log(`wrote ${path}`);
};

await copyFile(new URL("assets/icon.svg", root), new URL("site/src/assets/icon.svg", root));
await copyFile(new URL("assets/icon-small.svg", root), new URL("site/public/favicon.svg", root));
await write("site/public/favicon-32.png", draw(small, 32));
// iOS draws transparent corners black, so the touch icon gets an opaque background.
await write("site/public/apple-touch-icon.png", draw(full, 180).flatten({ background: "#2680f5" }));
await write("site/public/icon-192.png", draw(full, 192));
await write("site/public/icon-512.png", draw(full, 512));
await write("assets/icon.png", draw(full, 512));
await write("assets/icon-small.png", draw(small, 48));
await write("assets/window.png", draw(full, 128));

// The Windows icon: bitmaps, which every tool reads, and a PNG at 256.
const images = [];
for (const size of [16, 20, 24, 32, 40, 48, 64, 256]) {
  const image = draw(size <= 24 ? small : full, size);
  if (size === 256) {
    images.push([size, await image.png({ compressionLevel: 9 }).toBuffer()]);
    continue;
  }
  const rgba = await image.ensureAlpha().raw().toBuffer();
  const mask = Math.ceil(size / 32) * 4 * size;
  const dib = Buffer.alloc(40 + size * size * 4 + mask);
  dib.writeUInt32LE(40, 0);
  dib.writeInt32LE(size, 4);
  dib.writeInt32LE(size * 2, 8); // the picture and its mask
  dib.writeUInt16LE(1, 12);
  dib.writeUInt16LE(32, 14);
  for (let y = 0; y < size; y++)
    for (let x = 0; x < size; x++) {
      const from = (y * size + x) * 4;
      const to = 40 + ((size - 1 - y) * size + x) * 4;
      dib.set([rgba[from + 2], rgba[from + 1], rgba[from], rgba[from + 3]], to);
    }
  images.push([size, dib]);
}
const head = Buffer.alloc(6 + 16 * images.length);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(images.length, 4);
let at = head.length;
images.forEach(([size, data], i) => {
  const o = 6 + 16 * i;
  head[o] = head[o + 1] = size % 256;
  head.writeUInt16LE(1, o + 4);
  head.writeUInt16LE(32, o + 6);
  head.writeUInt32LE(data.length, o + 8);
  head.writeUInt32LE(at, o + 12);
  at += data.length;
});
await writeFile(new URL("assets/icon.ico", root), Buffer.concat([head, ...images.map(([, data]) => data)]));
console.log("wrote assets/icon.ico");
