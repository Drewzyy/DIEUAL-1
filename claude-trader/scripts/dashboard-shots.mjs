// Dashboard screenshots and a text overflow check, using the demo data (no engine, no services needed).
// Usage (from claude-trader/app, after `npm run build`):  node ../scripts/dashboard-shots.mjs [outDir]
// Needs Playwright (NODE_PATH or a global install) and a Chrome/Chromium (CHROME_PATH, default /usr/bin/google-chrome).
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import path from "node:path";

const require = createRequire(import.meta.url);
const tryRequire = () => { for (const p of ["playwright", process.env.PLAYWRIGHT_DIR, "/opt/node-tools/node_modules/playwright"].filter(Boolean)) { try { return require(p); } catch { /* next */ } } throw new Error("Playwright not found. Set PLAYWRIGHT_DIR."); };
const { chromium } = tryRequire();

const out = path.resolve(process.argv[2] ?? "/tmp/dashboard-shots");
mkdirSync(out, { recursive: true });
const PORT = 4173;
const base = `http://127.0.0.1:${PORT}/`;
const server = spawn("npx", ["vite", "preview", "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], { stdio: "ignore" });
const stop = () => { try { server.kill(); } catch { /* gone */ } };
process.on("exit", stop);

const wait = async () => { for (let i = 0; i < 60; i++) { try { if ((await fetch(base)).ok) return; } catch { /* not up */ } await new Promise((r) => setTimeout(r, 250)); } throw new Error("preview server did not start"); };

/** Elements whose text is cut off or sticks out of their box. Scroll areas on purpose (tables, charts) are skipped. */
const overflowCheck = () => {
  const bad = [];
  const where = (el) => `${el.parentElement?.className ? "in ." + String(el.parentElement.className).split(" ").join(".") : ""}`;
  const scrolls = (el) => { for (let e = el; e && e !== document.body; e = e.parentElement) { const o = getComputedStyle(e).overflowX; if (o === "auto" || o === "scroll") return true; } return false; };
  for (const el of document.querySelectorAll("body *")) {
    if (el.closest("svg") || el.closest(".sr-only") || el.closest(".tscroll")) continue;
    const cs = getComputedStyle(el);
    if (cs.display === "none" || cs.visibility === "hidden") continue;
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    if (!own) continue;
    if (el.scrollWidth > el.clientWidth + 1 && cs.display !== "inline" && !scrolls(el) && !(cs.textOverflow === "ellipsis" && el.title)) {
      bad.push(`${el.tagName.toLowerCase()}.${String(el.className).split(" ").join(".")} "${el.textContent.trim().slice(0, 50)}" scroll ${el.scrollWidth} > ${el.clientWidth} ${where(el)}`);
    }
    const r = el.getBoundingClientRect();
    const card = el.closest(".card, .topbar, .wcell");
    if (card && cs.display !== "inline" && !scrolls(el)) { const c = card.getBoundingClientRect(); if (r.width > 0 && (r.right > c.right + 1 || r.left < c.left - 1)) bad.push(`${el.tagName.toLowerCase()}.${String(el.className).split(" ").join(".")} "${el.textContent.trim().slice(0, 50)}" sticks out of its box by ${Math.round(Math.max(r.right - c.right, c.left - r.left))}px ${where(el)}`); }
  }
  if (document.documentElement.scrollWidth > window.innerWidth + 1) bad.push(`page scrolls sideways: ${document.documentElement.scrollWidth} > ${window.innerWidth}`);
  return bad;
};

await wait();
const browser = await chromium.launch({ executablePath: process.env.CHROME_PATH ?? "/usr/bin/google-chrome", args: ["--no-sandbox"] });
let problems = 0;
const shot = async (name, { w, h, query, theme, edit, small, shots }) => {
  const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: 1, colorScheme: theme ?? "light" });
  const page = await ctx.newPage();
  await page.addInitScript(() => { try { localStorage.clear(); localStorage.setItem("claudeTrader.walkthroughSeen.v1", "1"); } catch { /* ignore */ } });
  if (small) await page.addInitScript((l) => { try { localStorage.setItem("claude-trader.dashboardLayout.v1", l); } catch { /* ignore */ } }, small);
  await page.goto(`${base}?demo=1${query ?? ""}`);
  await page.waitForSelector(".dash-grid .wcell", { timeout: 15000 });
  await page.waitForTimeout(900);
  if (edit) { await page.getByRole("button", { name: "Edit layout" }).click(); await page.waitForTimeout(300); }
  // the page is very tall: take the top, then the first widget of each market pair, as screen-sized pictures
  await page.screenshot({ path: path.join(out, `${name}-top.png`) });
  for (const id of shots ?? []) {
    if (id.startsWith("@")) { await page.evaluate((y) => window.scrollTo(0, y), Number(id.slice(1))); await page.waitForTimeout(250); await page.screenshot({ path: path.join(out, `${name}-y${id.slice(1)}.png`) }); continue; }
    const el = page.locator(`[data-widget="${id}"]`).first();
    if (await el.count()) { await el.scrollIntoViewIfNeeded(); await page.evaluate((i) => document.querySelector(`[data-widget="${i}"]`)?.scrollIntoView({ block: "start" }), id); await page.waitForTimeout(250); await page.screenshot({ path: path.join(out, `${name}-${id}.png`) }); }
  }
  await page.evaluate(() => window.scrollTo(0, 0));
  const bad = await page.evaluate(overflowCheck);
  if (bad.length) { problems += bad.length; console.log(`OVERFLOW ${name} (${w}x${h}):\n  ${[...new Set(bad)].slice(0, 25).join("\n  ")}`); }
  else console.log(`ok ${name} (${w}x${h}): no overflow`);
  await ctx.close();
};

const sizes = [[1280, 800], [1024, 700], [800, 900], [1920, 1080]];
for (const [w, h] of sizes) await shot(`dashboard-open-${w}x${h}`, { w, h, shots: w === 1280 ? ["@560", "positions", "chart"] : w === 800 ? ["@400"] : [] });
for (const [w, h] of [[1280, 800], [800, 900]]) await shot(`dashboard-closed-${w}x${h}`, { w, h, query: "&session=closed", shots: w === 1280 ? ["stockstrades", "stockschart"] : [] });
await shot("dashboard-edit-1280x800", { w: 1280, h: 800, edit: true });
await shot("dashboard-closed-dark-1280x800", { w: 1280, h: 800, query: "&session=closed", theme: "dark" });
await browser.close();
stop();
console.log(problems ? `${problems} overflow problems` : "no overflow problems");
process.exit(problems ? 1 : 0);
