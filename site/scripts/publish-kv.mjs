// Publishes the built site (dist/) to the Cloudflare Pages project
// "biteverything" without Pages' asset upload: every file goes into a
// Workers KV namespace with ordinary API calls, and the deployment carries
// only a small _worker.js that serves them, with the rules of
// public/_headers, clean URLs, 404.html and byte ranges for video.
//
//   CLOUDFLARE_API_TOKEN=... CLOUDFLARE_ACCOUNT_ID=... node scripts/publish-kv.mjs
//
// The token needs Account > Cloudflare Pages > Edit and Workers KV Storage >
// Edit. Use `wrangler pages deploy dist` instead where it can upload: that
// is the usual way, and the Website workflow does it.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const ACCOUNT = process.env.CLOUDFLARE_ACCOUNT_ID;
const TOKEN = process.env.CLOUDFLARE_API_TOKEN;
const PROJECT = process.env.PAGES_PROJECT || "biteverything";
const NAMESPACE = `${PROJECT}-site`;
const DIST = new URL("../dist/", import.meta.url).pathname;
const HEADERS_FILE = new URL("../public/_headers", import.meta.url).pathname;
if (!ACCOUNT || !TOKEN) throw new Error("Set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN");
const API = `https://api.cloudflare.com/client/v4/accounts/${ACCOUNT}`;

async function cf(path, init = {}) {
  const res = await fetch(API + path, {
    ...init,
    headers: { Authorization: `Bearer ${TOKEN}`, ...(init.headers || {}) },
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok || body.success === false) {
    throw new Error(`${init.method || "GET"} ${path}: ${res.status} ${JSON.stringify(body.errors || body)}`);
  }
  return body.result;
}

const TYPES = {
  html: "text/html; charset=utf-8", css: "text/css; charset=utf-8", js: "text/javascript; charset=utf-8",
  mjs: "text/javascript; charset=utf-8", json: "application/json", webmanifest: "application/manifest+json",
  xml: "application/xml; charset=utf-8", txt: "text/plain; charset=utf-8", svg: "image/svg+xml",
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", webp: "image/webp", avif: "image/avif",
  ico: "image/x-icon", ttf: "font/ttf", woff: "font/woff", woff2: "font/woff2",
  mp4: "video/mp4", webm: "video/webm",
};

function files(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}

// public/_headers as rules: a path pattern and the headers it adds.
function headerRules(text) {
  const rules = [];
  for (const line of text.split("\n")) {
    if (!line.trim() || line.trim().startsWith("#")) continue;
    if (!/^\s/.test(line)) rules.push({ pattern: line.trim(), headers: {} });
    else if (rules.length) {
      const at = line.indexOf(":");
      rules.at(-1).headers[line.slice(0, at).trim()] = line.slice(at + 1).trim();
    }
  }
  return rules;
}

const WORKER = (version, rules, types) => `// Serves the BitEverything site from Workers KV. Made by scripts/publish-kv.mjs.
const VERSION = ${JSON.stringify(version)};
const RULES = ${JSON.stringify(rules)};
const TYPES = ${JSON.stringify(types)};

function matches(pattern, path) {
  const re = new RegExp("^" + pattern.split("*").map((p) => p.replace(/[.+?^\${}()|[\\]\\\\]/g, "\\\\$&")).join(".*") + "$");
  return re.test(path);
}

async function find(env, path) {
  const tries = path.endsWith("/") ? [path + "index.html"] : [path, path + "/index.html"];
  for (const key of tries) {
    const hit = await env.SITE.getWithMetadata(VERSION + key, { type: "arrayBuffer", cacheTtl: 3600 });
    if (hit.value !== null) return { key, ...hit };
  }
  return null;
}

export default {
  async fetch(request, env) {
    if (request.method !== "GET" && request.method !== "HEAD") {
      return new Response("Method not allowed", { status: 405, headers: { Allow: "GET, HEAD" } });
    }
    const url = new URL(request.url);
    let path = decodeURIComponent(url.pathname);
    if (path.includes("..")) return new Response("Bad request", { status: 400 });
    let found = await find(env, path);
    // Pages' clean URLs: a folder's page answers at the address with a slash.
    if (found && !path.endsWith("/") && found.key.endsWith("/index.html")) {
      return Response.redirect(url.origin + path + "/" + url.search, 308);
    }
    let status = 200;
    if (!found) {
      found = await find(env, "/404.html");
      status = 404;
      if (!found) return new Response("Not found", { status: 404 });
    }
    const headers = new Headers();
    for (const rule of RULES) {
      if (matches(rule.pattern, path)) for (const [k, v] of Object.entries(rule.headers)) headers.set(k, v);
    }
    const ext = found.key.split(".").pop().toLowerCase();
    headers.set("Content-Type", TYPES[ext] || "application/octet-stream");
    if (!headers.has("Cache-Control")) headers.set("Cache-Control", ext === "html" ? "public, max-age=0, must-revalidate" : "public, max-age=3600");
    const etag = '"' + (found.metadata && found.metadata.hash) + '"';
    headers.set("ETag", etag);
    headers.set("Accept-Ranges", "bytes");
    if (status === 200 && request.headers.get("If-None-Match") === etag) {
      return new Response(null, { status: 304, headers });
    }
    let body = found.value;
    const range = status === 200 && request.headers.get("Range");
    const m = range && /^bytes=(\\d*)-(\\d*)$/.exec(range);
    if (m) {
      const size = body.byteLength;
      let start = m[1] === "" ? size - Number(m[2]) : Number(m[1]);
      let end = m[1] === "" || m[2] === "" ? size - 1 : Math.min(Number(m[2]), size - 1);
      if (start < 0) start = 0;
      if (start > end || start >= size) {
        headers.set("Content-Range", "bytes */" + size);
        return new Response(null, { status: 416, headers });
      }
      headers.set("Content-Range", "bytes " + start + "-" + end + "/" + size);
      body = body.slice(start, end + 1);
      status = 206;
    }
    headers.set("Content-Length", String(body.byteLength));
    return new Response(request.method === "HEAD" ? null : body, { status, headers });
  },
};
`;

async function main() {
  const all = files(DIST).filter((f) => !f.endsWith("/_headers"));
  const hash = createHash("sha256");
  const entries = all.map((file) => {
    const data = readFileSync(file);
    const key = "/" + relative(DIST, file).split("\\").join("/");
    const digest = createHash("sha256").update(data).digest("hex").slice(0, 32);
    hash.update(key + digest);
    return { key, data, digest };
  });
  const version = "v" + hash.digest("hex").slice(0, 12);
  console.log(`${entries.length} files, version ${version}`);

  let ns = (await cf(`/storage/kv/namespaces?per_page=100`)).find((n) => n.title === NAMESPACE);
  if (!ns) ns = await cf(`/storage/kv/namespaces`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ title: NAMESPACE }) });
  console.log(`KV namespace ${ns.title} ${ns.id}`);

  // Bulk writes of up to about 40 MB of base64 each.
  let batch = [], size = 0;
  const flush = async () => {
    if (!batch.length) return;
    await cf(`/storage/kv/namespaces/${ns.id}/bulk`, { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(batch) });
    console.log(`  wrote ${batch.length} files`);
    batch = []; size = 0;
  };
  for (const e of entries) {
    const value = e.data.toString("base64");
    if (size + value.length > 40e6) await flush();
    batch.push({ key: version + e.key, value, base64: true, metadata: { hash: e.digest } });
    size += value.length;
  }
  await flush();

  const project = await cf(`/pages/projects/${PROJECT}`);
  const today = new Date().toISOString().slice(0, 10);
  await cf(`/pages/projects/${PROJECT}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      deployment_configs: {
        production: { compatibility_date: today, kv_namespaces: { SITE: { namespace_id: ns.id } } },
        preview: { compatibility_date: today, kv_namespaces: { SITE: { namespace_id: ns.id } } },
      },
    }),
  });
  console.log(`project ${project.name}: KV bound as SITE`);

  const worker = WORKER(version, headerRules(readFileSync(HEADERS_FILE, "utf8")), TYPES);
  const bundle = new FormData();
  bundle.set("metadata", JSON.stringify({ main_module: "_worker.js" }));
  bundle.set("_worker.js", new File([worker], "_worker.js", { type: "application/javascript+module" }));
  const bundleBlob = await new Response(bundle).blob();

  const form = new FormData();
  form.set("manifest", "{}");
  form.set("branch", "main");
  form.set("_worker.bundle", new File([bundleBlob], "_worker.bundle"));
  const deployment = await cf(`/pages/projects/${PROJECT}/deployments`, { method: "POST", body: form });
  console.log(`deployment ${deployment.id}: ${deployment.url}`);
}

main().catch((e) => {
  console.error(e.message);
  process.exit(1);
});
