// Regenerates the PNG favicons in public/ from ../assets/icon.svg.
// Run with: node scripts/generate-icons.mjs
import sharp from "sharp";
import { readFile } from "node:fs/promises";

const svg = await readFile(new URL("../../assets/icon.svg", import.meta.url));
const sizes = { "favicon-32.png": 32, "apple-touch-icon.png": 180, "icon-192.png": 192, "icon-512.png": 512 };
for (const [name, size] of Object.entries(sizes)) {
  let img = sharp(svg, { density: 72 * (size / 128) * 2 }).resize(size, size);
  // iOS draws transparent corners black, so the touch icon gets an opaque background.
  if (name === "apple-touch-icon.png") img = img.flatten({ background: "#1887ff" });
  await img
    .png({ compressionLevel: 9 })
    .toFile(new URL(`../public/${name}`, import.meta.url).pathname);
  console.log(`wrote public/${name}`);
}
