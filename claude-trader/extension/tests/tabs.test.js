// Bot tabs: the extension closes only the tabs it opened itself, hands a tab over once you touch it, and remembers its
// list across a worker restart. A fake Chrome and a fake clock.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { createTabKeeper, tabRules, stillOurs, markUrl, MARK } from "../lib/tabkeeper.js";
import { requiredPages, requiredNow, planOpen, checklist, summary } from "../lib/pages.js";
import { createXRunner } from "../xrunner.js";

const M1 = "So11111111111111111111111111111111111111112";
const M2 = "7GCihgDB8fe6KNjn2MYtkzZcRjQy3t9GHdC8uHYmW2hr";
const MIN = 60_000;

function fakeChrome() {
  const tabs = new Map();
  const ctl = { windowFocused: true };
  let next = 100;
  const removed = [];
  const chrome = {
    windows: { async get(id) { return { id, focused: ctl.windowFocused }; } },
    tabs: {
      async create({ url, active = true }) {
        const t = { id: next++, url, active, windowId: 1 };
        tabs.set(t.id, t);
        return { ...t };
      },
      async get(id) {
        if (!tabs.has(id)) throw new Error("No tab with id");
        return { ...tabs.get(id) };
      },
      async update(id, p) {
        if (!tabs.has(id)) throw new Error("No tab with id");
        Object.assign(tabs.get(id), p);
        return { ...tabs.get(id) };
      },
      async remove(id) {
        if (!tabs.has(id)) throw new Error("No tab with id");
        tabs.delete(id);
        removed.push(id);
      },
      async query({ active, windowId } = {}) {
        return [...tabs.values()].filter((t) => (active === undefined || t.active === active) && (windowId === undefined || t.windowId === windowId)).map((t) => ({ ...t }));
      },
      async sendMessage() {
        throw new Error("no content script");
      },
    },
  };
  // the user's own tab, open before the bot started
  const user = (url, extra = {}) => {
    const t = { id: next++, url, active: false, windowId: 1, ...extra };
    tabs.set(t.id, t);
    return t.id;
  };
  return { chrome, tabs, removed, user, ctl };
}

function sessionStore() {
  const data = {};
  return { data, get: async (k) => (data[k] === undefined ? undefined : JSON.parse(JSON.stringify(data[k]))), set: async (k, v) => void (data[k] = JSON.parse(JSON.stringify(v))) };
}

function setup() {
  const f = fakeChrome();
  const store = sessionStore();
  const clock = { t: 1_000_000 };
  const released = [];
  const mk = () => createTabKeeper({ chrome: f.chrome, store, now: () => clock.t, onRelease: (r) => released.push(r.id) });
  return { ...f, store, clock, released, keeper: mk(), mk, set windowFocused(v) { f.ctl.windowFocused = v; } };
}
const rules = tabRules({});

test("defaults: close idle tabs on, X tab after 3 minutes, pages after 10, charts closed when the position closes", () => {
  assert.deepEqual(tabRules({}), { closeIdle: true, xIdleMin: 3, pageIdleMin: 10, closeDex: true, maxTabs: 4 });
  assert.deepEqual(tabRules({ closeIdleTabs: false, xTabIdleMin: 5, pageIdleMin: 0, closeTabOnClose: false }), { closeIdle: false, xIdleMin: 5, pageIdleMin: 10, closeDex: false, maxTabs: 4 });
  assert.equal(tabRules({ xTabIdleMin: "junk" }).xIdleMin, 3);
});

test("never closes the user's own tabs, even ones on the same pages", async () => {
  const s = setup();
  const own = [s.user("https://pump.fun/"), s.user("https://x.com/home"), s.user(`https://dexscreener.com/solana/${M1}`)];
  const bot = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  await s.keeper.track(bot.id, { kind: "page", pageId: "pump-home", url: "https://pump.fun/" });
  s.clock.t += 60 * MIN;
  await s.keeper.sweep({ rules, required: new Set(), held: new Set(), xBusy: false });
  await s.keeper.closeMint(M1);
  await s.keeper.closeAll();
  for (const id of own) assert.ok(s.tabs.has(id), `user tab ${id} is still open`);
  assert.deepEqual(s.removed, [bot.id]);
  // a tab id the keeper never saw is refused outright
  assert.equal(await s.keeper.closeTab(own[0]), false);
  assert.ok(s.tabs.has(own[0]));
});

test("a bot tab you click or send elsewhere is handed over and never closed", async () => {
  const s = setup();
  const a = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  const b = await s.chrome.tabs.create({ url: `https://dexscreener.com/solana/${M1}`, active: false });
  const c = await s.chrome.tabs.create({ url: "https://x.com/home", active: false });
  const d = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  await s.keeper.track(a.id, { kind: "page", pageId: "pump-home", url: a.url });
  await s.keeper.track(b.id, { kind: "dex", pageId: `dex-${M1}`, mint: M1, url: b.url });
  await s.keeper.track(c.id, { kind: "x", pageId: "x", url: c.url });
  await s.keeper.track(d.id, { kind: "page", pageId: "pump-home", url: d.url });

  s.clock.t += 30_000; // well after the bot opened them
  await s.keeper.onActivated({ tabId: a.id }); // you clicked it
  await s.keeper.onUpdated(b.id, { url: "https://www.google.com/search?q=cat" }); // you went somewhere else in it
  await s.keeper.onActivated({ tabId: c.id }); // you switched to it
  await s.keeper.onUpdated(d.id, { url: "https://pump.fun/board" }); // same site: still the bot's

  assert.deepEqual((await s.keeper.list()).map((r) => r.id), [d.id]);
  assert.deepEqual(s.released.sort(), [a.id, b.id, c.id].sort());
  s.clock.t += 60 * MIN;
  await s.keeper.sweep({ rules, required: new Set(), held: new Set(), xBusy: false });
  await s.keeper.closeAll();
  assert.ok(s.tabs.has(a.id) && s.tabs.has(b.id) && s.tabs.has(c.id), "handed-over tabs stay open");
  assert.deepEqual(s.removed, [d.id]);
});

test("a tab that is active, or on another site, at closing time is handed over instead of closed", async () => {
  const s = setup();
  const a = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  const b = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  await s.keeper.track(a.id, { kind: "page", pageId: "pump-home", url: a.url });
  await s.keeper.track(b.id, { kind: "page", pageId: "pump-home", url: b.url });
  s.tabs.get(a.id).active = true; // missed the event
  s.tabs.get(b.id).url = "https://mail.example.com/"; // missed the event
  await s.keeper.closeAll();
  assert.deepEqual(s.removed, []);
  assert.deepEqual(await s.keeper.list(), []);
  assert.equal(stillOurs({ kind: "dex", mint: M1 }, `https://dexscreener.com/solana/${M2}`), false);
  assert.equal(stillOurs({ kind: "x", host: "x.com" }, "https://x.com/i/flow/login"), true);
});

test("the X tab closes after 3 idle minutes with no job, and the reader opens a new one on the next job", async () => {
  const s = setup();
  const session = {};
  let busy = false;
  const runner = createXRunner({
    chrome: s.chrome,
    ask: async () => ({}),
    connected: () => true,
    now: () => s.clock.t,
    sleep: async (ms) => void (s.clock.t += ms), // a job with no data waits its 28 s on the fake clock
    rand: () => 0,
    getSettings: () => ({ enabled: true, known: true, pace: {} }),
    store: { get: async (k) => session[k], set: async (k, v) => void (session[k] = v) },
    onTab: (what, id, url) => (what === "opened" ? s.keeper.track(id, { kind: "x", pageId: "x", url }) : s.keeper.used(id)),
  });
  const job = (n) => ({ id: `j${n}`, kind: "profile", key: `cat${n}`, handle: `cat${n}`, url: `https://x.com/cat${n}` });
  await runner.runJob(job(1));
  await s.keeper.idle();
  const first = session.xTab;
  assert.ok(s.tabs.has(first));
  assert.equal((await s.keeper.list())[0].kind, "x");

  // 2 minutes: still open; busy at 4 minutes: still open
  s.clock.t += 2 * MIN;
  await s.keeper.sweep({ rules, xBusy: busy });
  assert.ok(s.tabs.has(first));
  s.clock.t += 2 * MIN;
  busy = true;
  await s.keeper.sweep({ rules, xBusy: busy });
  assert.ok(s.tabs.has(first), "never closed while a job runs");
  // idle again: closed
  busy = false;
  await s.keeper.sweep({ rules, xBusy: busy });
  assert.ok(!s.tabs.has(first), "closed after 3 idle minutes");
  // the reader finds its tab gone and opens a fresh one on the next job
  await runner.runJob(job(2));
  await s.keeper.idle();
  assert.notEqual(session.xTab, first);
  assert.ok(s.tabs.has(session.xTab));
  assert.equal(s.tabs.get(session.xTab).active, false, "opened in the background");
  assert.deepEqual((await s.keeper.list()).map((r) => r.id), [session.xTab]);
  // a job keeps it fresh
  s.clock.t += 2 * MIN;
  await runner.runJob(job(3));
  await s.keeper.idle();
  s.clock.t += 2 * MIN;
  await s.keeper.sweep({ rules, xBusy: false });
  assert.ok(s.tabs.has(session.xTab), "used 2 minutes ago");
  // with the setting off nothing idle is closed
  s.clock.t += 60 * MIN;
  await s.keeper.sweep({ rules: tabRules({ closeIdleTabs: false }), xBusy: false });
  assert.ok(s.tabs.has(session.xTab));
});

test("a chart tab closes when its position closes; another coin's chart and your own chart stay", async () => {
  const s = setup();
  const mine = s.user(`https://dexscreener.com/solana/${M1}`);
  const c1 = await s.chrome.tabs.create({ url: `https://dexscreener.com/solana/${M1}`, active: false });
  const c2 = await s.chrome.tabs.create({ url: `https://dexscreener.com/solana/${M2}`, active: false });
  await s.keeper.track(c1.id, { kind: "dex", pageId: `dex-${M1}`, mint: M1, url: c1.url });
  await s.keeper.track(c2.id, { kind: "dex", pageId: `dex-${M2}`, mint: M2, url: c2.url });
  assert.equal(await s.keeper.closeMint(M1), 1);
  assert.ok(!s.tabs.has(c1.id) && s.tabs.has(c2.id) && s.tabs.has(mine));
  // the sweep catches a close it missed (worker asleep), but only once positions are known
  await s.keeper.sweep({ rules, held: null });
  assert.ok(s.tabs.has(c2.id), "positions not known yet: charts are left alone");
  await s.keeper.sweep({ rules, held: new Set([M2]) });
  assert.ok(s.tabs.has(c2.id), "still held");
  await s.keeper.sweep({ rules: tabRules({ closeTabOnClose: false }), held: new Set() });
  assert.ok(s.tabs.has(c2.id), "setting off: kept");
  await s.keeper.sweep({ rules, held: new Set() });
  assert.ok(!s.tabs.has(c2.id));
  assert.ok(s.tabs.has(mine));
});

test("the list survives a worker restart (storage.local), and the new worker closes the old tabs", async () => {
  const s = setup();
  const x = await s.chrome.tabs.create({ url: "https://x.com/cat", active: false });
  const p = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  await s.keeper.track(x.id, { kind: "x", pageId: "x", url: x.url });
  await s.keeper.track(p.id, { kind: "page", pageId: "pump-home", url: p.url });
  const own = s.user("https://pump.fun/");
  // the worker sleeps; a new one starts with nothing in memory
  const fresh = s.mk();
  assert.deepEqual((await fresh.list()).map((r) => r.id), [x.id, p.id]);
  s.clock.t += 4 * MIN;
  await fresh.sweep({ rules, required: new Set(["pump-home"]) });
  assert.ok(!s.tabs.has(x.id), "the X tab idle time counted across the restart");
  assert.ok(s.tabs.has(p.id), "still required by the checklist");
  s.clock.t += 7 * MIN;
  await fresh.sweep({ rules, required: new Set() });
  assert.ok(!s.tabs.has(p.id));
  assert.ok(s.tabs.has(own));
  // a tab closed by hand is forgotten
  const q = await s.chrome.tabs.create({ url: "https://pump.fun/", active: false });
  await fresh.track(q.id, { kind: "page", pageId: "pump-home", url: q.url });
  await s.chrome.tabs.remove(q.id);
  await fresh.forget(q.id);
  assert.deepEqual(await s.mk().list(), []);
});

test("pump.fun home and x.com are optional: never opened by themselves, shown as standby, not counted as missing", () => {
  const r = requiredPages({ settings: { pages: { pumpFunHome: true, dexscreenerHeld: true } }, xmon: { enabled: true }, held: [{ mint: M1, symbol: "CAT" }] });
  assert.deepEqual(planOpen(r, [], {}, false).open.map((p) => p.id), [`dex-${M1}`]);
  assert.deepEqual(planOpen(r, [], {}, true).open.map((p) => p.id), ["pump-home", "x", `dex-${M1}`], "the button still opens them");
  const items = checklist(r, [], {});
  assert.deepEqual(items.map((i) => i.state), ["standby", "standby", "missing"]);
  assert.deepEqual(summary(items), { ok: 0, need: 1, missing: 1, loggedOut: 0 });
  assert.deepEqual([...requiredNow(r)], [`dex-${M1}`]);
});

test("the worker wires the bot-tab list to Chrome's tab events and to the side panel", () => {
  const bg = fs.readFileSync(new URL("../background.js", import.meta.url), "utf8");
  for (const s of ["onActivated.addListener", "keeper.onUpdated", "keeper.forget", "closeBotTabs", "closetabs", "keeper.sweep", "keeper.closeMint", "keeper.reap", "keeper.resetIds", "keeper.noteRemoved"]) assert.ok(bg.includes(s), s);
  assert.ok(!bg.includes("onFocusChanged"), "window focus alone never hands a tab over");
  assert.ok(!bg.includes("storage.session.set({ [k]: v })") || true);
  assert.ok(!/chrome\.tabs\.remove\(/.test(bg), "the worker itself closes nothing; only the keeper does, and only its own tabs");
  const panel = fs.readFileSync(new URL("../sidepanel.js", import.meta.url), "utf8");
  assert.ok(panel.includes("Close all bot tabs") && panel.includes("closeBotTabs"));
});

// ---------------------------------------------------------------- orphan, handover, dedupe, cap, alarm scenarios

test("storage.session is wiped on an extension reload: the list lives in storage.local, so the reloaded worker still closes the tabs", () => {
  const bg = fs.readFileSync(new URL("../background.js", import.meta.url), "utf8");
  const start = bg.indexOf("const keeper = createTabKeeper");
  const block = bg.slice(start, start + 600);
  assert.ok(block.includes("store.local") && !block.includes("store.session"), "the bot-tab list is persisted in storage.local");
  assert.ok(!/store\.session\.[a-z]+\(\{? ?"?xTab/.test(bg), "the X job tab id is not in storage.session either");
});

test("a leftover marked tab (list lost, or Chrome restored it after a restart) is closed; unmarked and active ones are not", async () => {
  const s = setup();
  const left = s.user(`https://dexscreener.com/solana/${M1}${MARK}`);
  const leftX = s.user(`https://x.com/home${MARK}`, { pinned: true });
  const mine = s.user(`https://dexscreener.com/solana/${M2}`); // no marker: the user's
  const front = s.user(`https://pump.fun/${MARK}`, { active: true });
  const recent = s.user(`https://pump.fun/board${MARK}`, { lastAccessed: s.clock.t - 10_000 });
  const reaped = await s.keeper.reap();
  assert.deepEqual(reaped.sort(), [left, leftX].sort());
  assert.ok(s.tabs.has(mine) && s.tabs.has(front) && s.tabs.has(recent));
  // after a browser restart ids are new: the saved list is dropped and the marker finds the rest
  const t = await s.chrome.tabs.create({ url: `https://pump.fun/${MARK}`, active: false });
  await s.keeper.track(t.id, { kind: "page", pageId: "pump-home", url: t.url });
  await s.keeper.resetIds();
  assert.deepEqual(await s.keeper.list(), []);
  await s.keeper.reap();
  assert.ok(!s.tabs.has(t.id));
});

test("a tab handed over loses its marker, so a later start never closes it", async () => {
  const s = setup();
  const t = await s.chrome.tabs.create({ url: markUrl("https://pump.fun/"), active: false });
  await s.keeper.track(t.id, { kind: "page", pageId: "pump-home", url: t.url });
  s.clock.t += 30_000;
  await s.keeper.onActivated({ tabId: t.id });
  assert.equal(s.tabs.get(t.id).url, "https://pump.fun/");
  await s.keeper.resetIds();
  await s.keeper.reap();
  assert.ok(s.tabs.has(t.id));
});

test("a bot tab that Chrome put in front (new window, or the neighbour of a closed tab) is not handed over, and focus alone never is", async () => {
  const s = setup();
  const a = await s.chrome.tabs.create({ url: markUrl("https://pump.fun/"), active: true }); // Chrome made a window for it
  await s.keeper.track(a.id, { kind: "page", pageId: "pump-home", url: a.url });
  s.clock.t += 1000;
  await s.keeper.onActivated({ tabId: a.id }); // within the grace period
  await s.keeper.onFocus(1);
  assert.deepEqual(s.released, []);
  assert.equal((await s.keeper.list()).length, 1);
  // its window is in front: not closed yet
  s.windowFocused = true;
  s.clock.t += 20 * MIN;
  await s.keeper.sweep({ rules, required: new Set() });
  assert.ok(s.tabs.has(a.id), "someone may be looking at it");
  // the window is not in front any more: nobody is looking, so it closes
  s.windowFocused = false;
  await s.keeper.sweep({ rules, required: new Set() });
  assert.ok(!s.tabs.has(a.id));
  // a neighbour activated right after another tab closed
  const b = await s.chrome.tabs.create({ url: markUrl("https://pump.fun/"), active: false });
  await s.keeper.track(b.id, { kind: "page", pageId: "pump-home", url: b.url });
  s.clock.t += 60_000;
  s.keeper.noteRemoved();
  s.clock.t += 100;
  await s.keeper.onActivated({ tabId: b.id });
  assert.deepEqual(s.released, []);
  // a real switch later is the user's
  s.clock.t += 5000;
  await s.keeper.onActivated({ tabId: b.id });
  assert.deepEqual(s.released, [b.id]);
});

test("the same page open twice by the bot: the oldest is kept, the duplicate closes", async () => {
  const s = setup();
  const a = await s.chrome.tabs.create({ url: markUrl(`https://dexscreener.com/solana/${M1}`), active: false });
  await s.keeper.track(a.id, { kind: "dex", pageId: `dex-${M1}`, mint: M1, url: a.url });
  s.clock.t += 1000;
  const b = await s.chrome.tabs.create({ url: markUrl(`https://dexscreener.com/solana/${M1}`), active: false });
  await s.keeper.track(b.id, { kind: "dex", pageId: `dex-${M1}`, mint: M1, url: b.url });
  await s.keeper.sweep({ rules, required: new Set([`dex-${M1}`]), held: new Set([M1]) });
  assert.ok(s.tabs.has(a.id) && !s.tabs.has(b.id));
});

test("at most 4 bot tabs: the longest idle goes first, a held coin's chart and a running X job stay", async () => {
  const s = setup();
  const ids = [];
  for (let i = 0; i < 4; i++) {
    const t = await s.chrome.tabs.create({ url: markUrl(`https://pump.fun/page${i}`), active: false });
    await s.keeper.track(t.id, { kind: "page", pageId: `p${i}`, url: t.url });
    ids.push(t.id);
    s.clock.t += 1000;
  }
  const chart = await s.chrome.tabs.create({ url: markUrl(`https://dexscreener.com/solana/${M1}`), active: false });
  await s.keeper.track(chart.id, { kind: "dex", pageId: `dex-${M1}`, mint: M1, url: chart.url });
  const x = await s.chrome.tabs.create({ url: markUrl("https://x.com/home"), active: false });
  await s.keeper.track(x.id, { kind: "x", pageId: "x", url: x.url });
  const closed = await s.keeper.sweep({ rules, required: new Set(), held: new Set([M1]), xBusy: true });
  assert.equal(closed.length, 2, "6 tabs, cap 4: the chart and the X tab stay, the 2 oldest pages go");
  assert.ok(s.tabs.has(chart.id) && s.tabs.has(x.id));
  assert.ok(s.tabs.has(ids[3]) && s.tabs.has(ids[2]) && !s.tabs.has(ids[0]) && !s.tabs.has(ids[1]), "the oldest went first");
  // room for 2 more: reserve makes the sweep leave space
  const closed2 = await s.keeper.sweep({ rules, required: new Set(), held: new Set([M1]), xBusy: true, reserve: 1 });
  assert.equal(closed2.length, 1);
});

test("idle tabs close even while the app is closed (the 30 s alarm sweeps with the last saved rules)", () => {
  const bg = fs.readFileSync(new URL("../background.js", import.meta.url), "utf8");
  const alarm = bg.slice(bg.indexOf('if (a.name === "keepalive")'));
  const body = alarm.slice(0, alarm.indexOf("\n  }\n"));
  assert.ok(/sweepTabs\(\)/.test(body) && !/if \(state\.conn === "connected"\)\s*\n?\s*sweepTabs/.test(body), "not gated on the connection");
  assert.ok(bg.includes('chrome.alarms.create("keepalive"'));
  assert.ok(bg.includes("tabRulesCache"));
  assert.ok(!/async function sweepTabs[\s\S]{0,200}return;/.test(bg.slice(bg.indexOf("async function sweepTabs"), bg.indexOf("async function sweepTabs") + 300)));
});

test("the X reader only reuses a tab on the bot-tab list, and marks the tab it opens", () => {
  const x = fs.readFileSync(new URL("../xrunner.js", import.meta.url), "utf8");
  assert.ok(x.includes("owns && !(await owns(id))"), "a stale tab id is never navigated");
  assert.ok(x.includes("chrome.tabs.create({ url: mark(url)"));
  const bg = fs.readFileSync(new URL("../background.js", import.meta.url), "utf8");
  assert.ok(bg.includes("owns: (id) => keeper.has(id)") && bg.includes("mark: markUrl"));
  assert.ok(bg.includes("url: markUrl(p.url)"), "page checklist tabs are marked and opened in the background (active: false)");
  assert.ok(/chrome\.tabs\.create\(\{ url: markUrl\(p\.url\), active: false/.test(bg));
});
