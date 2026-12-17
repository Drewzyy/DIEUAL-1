// Claude Trader extension: background worker.
// Talks to the desktop app over ws://127.0.0.1:8766 (only this extension may connect, and only after pairing).
// It never holds a key or secret: just a pairing token. It cannot buy or sell. It can run a scam check and press the kill switch.
import { DEFAULT_PREFS, emptyState, applyEvent, resetPrimed, badgeFor, diffNotifications, closedMints, heldMints, dexUrl } from "./lib/core.js";
import { createXRunner } from "./xrunner.js";
import { requiredPages, findTab, planOpen, checklist, reloadAllowed, requiredNow, urlMatches } from "./lib/pages.js";
import { createTabKeeper, tabRules, markUrl } from "./lib/tabkeeper.js";
import { DEFAULT_PACE, DEFAULT_FOLLOW } from "./lib/xpace.js";

const URL_WS = "ws://127.0.0.1:8766";
// after a few quick tries, wait longer: each failed try is a line in chrome://extensions while the app is closed
const BACKOFF = [1000, 2000, 3000, 5000, 10000, 30000];
const OFFLINE_NOTICE_MS = 15000;

let state = emptyState();
let prefs = { ...DEFAULT_PREFS };
let ws = null;
let attempt = 0;
let retryTimer = null;
let offlineTimer = null;
let wasConnected = false;
let reqId = 0;
const pending = new Map();
const ports = new Set();
let pairWaiter = null;
let booted = null;
let botTabsView = []; // the bot tabs, for the side panel

const store = chrome.storage;

// ------------------------------------------------------------------ errors
// Nothing here may end up in Chrome's extension error list for an expected situation (app closed, tab gone, page without
// our script). Every chrome.* promise goes through quiet(), and anything that still slips through is caught below, logged
// with console.log and kept as the last error for the side panel.
let lastError = null;
function noteError(where, e) {
  const text = `${where}: ${(e && e.message) || String(e)}`.slice(0, 200);
  lastError = { at: Date.now(), text };
  try {
    console.log(`Claude Trader: ${text}`);
  } catch {
    /* ignore */
  }
}
/** Run a chrome.* call (sync throw or rejected promise) without ever raising. Resolves to the value or undefined. */
function quiet(fn, where = "chrome") {
  try {
    const r = typeof fn === "function" ? fn() : fn;
    return r && typeof r.then === "function" ? r.catch((e) => noteError(where, e)) : Promise.resolve(r);
  } catch (e) {
    noteError(where, e);
    return Promise.resolve(undefined);
  }
}
self.addEventListener?.("unhandledrejection", (ev) => {
  noteError("unhandled", ev.reason);
  ev.preventDefault?.();
});
self.addEventListener?.("error", (ev) => {
  noteError("error", ev.error || ev.message);
  ev.preventDefault?.();
});

async function boot() {
  try {
    await bootInner();
  } catch (e) {
    noteError("start", e);
  }
}
async function bootInner() {
  const { prefs: p } = await store.local.get("prefs");
  prefs = { ...DEFAULT_PREFS, ...(p || {}) };
  // a different version than the last start means the files were updated (by the app, then a reload): remember it for the panel
  const { lastVersion } = await store.local.get("lastVersion");
  const cur = chrome.runtime.getManifest().version;
  if (lastVersion && lastVersion !== cur) await store.local.set({ updatedNote: { from: lastVersion, to: cur, at: Date.now() } });
  if (lastVersion !== cur) await store.local.set({ lastVersion: cur });
  const { updatedNote } = await store.local.get("updatedNote");
  if (updatedNote && Date.now() - updatedNote.at < 60 * 60 * 1000) state = { ...state, updated: updatedNote };
  const { cache } = await store.session.get("cache");
  if (cache && state.conn === "connecting") state = { ...state, ...cache, conn: "connecting", primed: state.primed };
}
booted = boot();

// ------------------------------------------------------------------ state, badge, panel

let pushTimer = null;
function changed() {
  if (pushTimer) return;
  pushTimer = setTimeout(() => {
    pushTimer = null;
    const view = publicState();
    for (const p of ports) {
      try {
        p.postMessage({ t: "state", state: view });
      } catch {
        ports.delete(p);
      }
    }
    quiet(() => store.session.set({ cache: { stats: state.stats, positions: state.positions, activity: state.activity, kill: state.kill, learning: state.learning, xmon: state.xmon } }), "cache");
    paintBadge();
  }, 150);
}

function publicState() {
  return { ...state, prefs, xreader: xRunner.info(), botTabs: botTabsView, lastError };
}

function paintBadge() {
  const b = badgeFor(state, prefs.badge);
  quiet(() => chrome.action.setBadgeText({ text: b.text }), "badge");
  quiet(() => chrome.action.setBadgeBackgroundColor({ color: b.color }), "badge");
  if (typeof chrome.action?.setBadgeTextColor === "function") quiet(() => chrome.action.setBadgeTextColor({ color: "#ffffff" }), "badge"); // Chrome 110 and newer
}

function setConn(conn, error = "") {
  state = { ...state, conn, error };
  changed();
}

// ------------------------------------------------------------------ connection

function schedule(ms) {
  clearTimeout(retryTimer);
  retryTimer = setTimeout(connect, ms);
}

function connect() {
  return quiet(connectInner(), "connect");
}
async function connectInner() {
  await booted;
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
  const { token } = await store.local.get("token");
  if (!token) {
    setConn("unpaired");
    return;
  }
  openSocket({ t: "auth", token });
}

function openSocket(first) {
  let sock;
  try {
    sock = new WebSocket(URL_WS);
  } catch {
    return schedule(BACKOFF[Math.min(attempt++, BACKOFF.length - 1)]);
  }
  ws = sock;
  let authed = false;
  const say = (o) => {
    try {
      sock.send(JSON.stringify(o));
    } catch {
      /* closing: onclose follows */
    }
  };
  sock.onopen = () => say(first);
  sock.onmessage = (m) => quiet(onSockMessage(m), "message");
  const onSockMessage = async (m) => {
    let v;
    try {
      v = JSON.parse(m.data);
    } catch {
      return;
    }
    if (v.t === "paired") {
      await store.local.set({ token: v.token });
      authed = true;
      onSignedIn();
      pairWaiter?.({ ok: true });
      pairWaiter = null;
    } else if (v.t === "auth") {
      if (v.ok) {
        authed = true;
        onSignedIn();
      } else {
        const notPaired = /Not paired|wrong or has expired/i.test(v.error || "");
        if (first.t === "pair") {
          pairWaiter?.({ ok: false, error: v.error });
          pairWaiter = null;
        } else if (notPaired) {
          await store.local.remove("token");
          setConn("unpaired", "The app does not know this extension any more. Pair again.");
        }
        sock.close();
      }
    } else if (!authed) {
      return;
    } else if (v.t === "ping") {
      say({ t: "pong" });
    } else if (v.t === "hello") {
      state = { ...state, app: { appVersion: v.app || "", diskVersion: v.disk || "" } };
      changed();
    } else if (v.t === "testping") {
      // "Test connection" in the app: answer at once with our version
      say({ t: "testpong", n: v.n, version: chrome.runtime.getManifest().version });
    } else if (v.t === "reload") {
      doReload();
    } else if (v.t === "openpages") {
      ensurePages({ force: true });
    } else if (v.t === "closetabs") {
      closeAllBotTabs(); // the app's "Close all bot tabs" button
    } else if (v.t === "event") {
      onEvent(v.e);
    } else if (v.t === "settings") {
      state = { ...state, settings: v.startup };
      applyXSettings(v.xmonitor);
      changed();
      tabsOnSettings();
      xRunner.tick("settings");
    } else if (v.id != null && pending.has(v.id)) {
      const r = pending.get(v.id);
      pending.delete(v.id);
      r(v);
    }
  };
  sock.onclose = () => {
    if (ws === sock) ws = null;
    for (const r of pending.values()) r({ t: "error", error: "Engine offline" });
    pending.clear();
    pairWaiter?.({ ok: false, error: "Could not reach the Claude Trader app. Is it open?" });
    pairWaiter = null;
    state = resetPrimed(state);
    if (state.conn !== "unpaired") {
      setConn("offline");
      if (wasConnected && !offlineTimer) {
        offlineTimer = setTimeout(() => {
          offlineTimer = null;
          if (state.conn === "offline" && prefs.offline) notify({ id: "offline", title: "Claude Trader is offline", message: "The app is closed or not responding. Open Claude Trader to keep the bot running." });
        }, OFFLINE_NOTICE_MS);
      }
    }
    if (state.conn !== "unpaired") schedule(BACKOFF[Math.min(attempt++, BACKOFF.length - 1)]);
  };
  sock.onerror = () => {}; // the app is closed: expected, onclose retries (Chrome itself still logs one line per failed try)
}

function onSignedIn() {
  attempt = 0;
  wasConnected = true;
  clearTimeout(offlineTimer);
  offlineTimer = null;
  setConn("connected");
  // wake the X reader now and ask the app for the X settings, instead of waiting for them to be pushed (a pushed message can come
  // before this point, or not at all after a worker restart)
  xRunner.tick("connect");
  // tell the app which version this is: if it is older than the files on disk, the app answers with a reload
  request({ t: "info", version: chrome.runtime.getManifest().version }, 8000).then((r) => {
    if (r && r.t === "info") {
      state = { ...state, app: { appVersion: r.appVersion || "", diskVersion: r.diskVersion || "" } };
      changed();
    }
  });
}

/** The app found this extension older than the files in the stable folder. Reload, at most once per 2 minutes. */
function doReload() {
  return quiet(doReloadInner(), "reload");
}
async function doReloadInner() {
  const { lastReload } = await store.local.get("lastReload");
  if (!reloadAllowed(Date.now(), lastReload)) return;
  await store.local.set({ lastReload: Date.now() });
  setTimeout(() => quiet(() => chrome.runtime.reload(), "reload"), 300); // Chrome starts the new files (the same folder) and the worker reconnects by itself
}

function onEvent(e) {
  const prev = state;
  state = applyEvent(state, e);
  for (const n of diffNotifications(prev, state, prefs)) notify(n);
  for (const mint of closedMints(prev, state)) tabsOnClosed(mint);
  if (e.type === "positions") tabsOnPositions(prev);
  changed();
}

function request(msg, timeoutMs = 35000) {
  return new Promise((resolve) => {
    if (!ws || ws.readyState !== WebSocket.OPEN || state.conn !== "connected") return resolve({ t: "error", error: "Engine offline" });
    const id = ++reqId;
    const timer = setTimeout(() => {
      pending.delete(id);
      resolve({ t: "error", error: "No answer from the app. Try again." });
    }, timeoutMs);
    pending.set(id, (v) => {
      clearTimeout(timer);
      resolve(v);
    });
    try {
      ws.send(JSON.stringify({ ...msg, id }));
    } catch {
      pending.delete(id);
      clearTimeout(timer);
      resolve({ t: "error", error: "Engine offline" });
    }
  });
}

async function pair(code) {
  await booted;
  if (ws) {
    try {
      ws.close();
    } catch {
      /* already closed */
    }
    ws = null;
  }
  clearTimeout(retryTimer);
  const done = new Promise((resolve) => {
    pairWaiter = resolve;
    setTimeout(() => {
      if (pairWaiter === resolve) {
        pairWaiter = null;
        resolve({ ok: false, error: "Could not reach the Claude Trader app. Is it open?" });
      }
    }, 10000);
  });
  openSocket({ t: "pair", code: String(code || "").trim() });
  return done;
}

async function unpair() {
  await store.local.remove("token");
  try {
    ws?.close();
  } catch {
    /* ignore */
  }
  ws = null;
  state = resetPrimed({ ...emptyState(), conn: "unpaired" });
  changed();
}

// ------------------------------------------------------------------ X Monitor (reads x.com in one background tab)
// The app queues jobs; this runner opens each page (8 to 15 s apart), collects the page's own data and sends it back.
// It never clicks, posts, likes or follows. Off until the app says it is on.

// `known` is false until the app has told us. Until then the reader stays idle, and says so in its heartbeat.
let xSettings = { enabled: false, paused: false, known: false, pace: { ...DEFAULT_PACE }, follow: { ...DEFAULT_FOLLOW } };
function applyXSettings(x) {
  if (!x || typeof x !== "object") return false;
  xSettings = { enabled: !!x.enabled, paused: !!x.paused, known: true, pace: { ...DEFAULT_PACE, ...(x.pace || {}) }, follow: { ...DEFAULT_FOLLOW, ...(x.follow || {}) } };
  return true;
}
/** Ask the app for the X settings (the app's value is the default, whatever was or was not pushed). */
async function refreshXSettings() {
  const r = await request({ t: "xsettings" }, 8000);
  const before = JSON.stringify(xSettings);
  if (r && r.t === "xsettings" && applyXSettings(r.xmonitor) && JSON.stringify(xSettings) !== before) {
    changed();
    tabsOnSettings();
  }
}
const xRunner = createXRunner({
  chrome,
  ask: (m) => request(m, 12000),
  connected: () => state.conn === "connected",
  now: () => Date.now(),
  sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
  rand: Math.random,
  getSettings: () => xSettings,
  refreshSettings: refreshXSettings,
  onChange: () => changed(),
  // local, not session: the list of bot tabs is local too, and storage.session is wiped on every extension reload
  store: {
    get: async (k) => (await store.local.get(k))[k],
    set: (k, v) => store.local.set({ [k]: v }),
  },
  owns: (id) => keeper.has(id), // only a tab on the bot-tab list may be reused for X jobs, never a tab that is the user's now
  mark: markUrl,
  log: (t) => console.log(t),
  onTab: (what, id, url) => {
    if (what === "opened") keeper.track(id, { kind: "x", pageId: "x", url });
    else keeper.used(id);
  },
});
xRunner.tick("worker start");
// no separate timer: the 30 s "xrunner" alarm below ticks it, awake or not (one wake-up less every 20 s)
chrome.tabs.onRemoved.addListener((id) => {
  quiet(() => store.local.get("xTab").then((r) => (r && r.xTab === id ? store.local.remove("xTab") : null)), "tab closed");
  keeper.noteRemoved();
  keeper.forget(id);
});

// ------------------------------------------------------------------ notifications

function notify(n) {
  // notifications can be blocked by the system: never an error
  quiet(() => chrome.notifications.create(n.id, { type: "basic", iconUrl: chrome.runtime.getURL("icons/icon128.png"), title: n.title, message: n.message, priority: 1 }), "notification");
}

// ------------------------------------------------------------------ tabs
// Rules: reuse a tab that is already open, never open the same page twice, and only ever close tabs this extension opened.

// Every tab the extension opened (lib/tabkeeper.js, kept in storage.session). Only these are ever closed, and one the user
// touches (activates, focuses, or sends to another site) is handed over to them for good.
const keeper = createTabKeeper({
  chrome,
  now: () => Date.now(),
  store: {
    get: async (k) => (await store.local.get(k))[k],
    set: async (k, v) => {
      await store.local.set({ [k]: v });
      botTabsView = Object.values(v)
        .sort((a, b) => a.openedAt - b.openedAt)
        .map((r) => ({ id: r.id, kind: r.kind, mint: r.mint, url: r.url, openedAt: r.openedAt, usedAt: r.usedAt }));
      changed();
    },
  },
  // a handed-over X tab is the user's now: the X reader must never load pages in it again
  onRelease: (rec) => {
    if (rec.kind === "x") quiet(() => store.local.get("xTab").then((r) => (r && r.xTab === rec.id ? store.local.remove("xTab") : null)), "x tab");
  },
  log: (t) => console.log(t),
});
quiet(
  () =>
    keeper.list().then((l) => {
      botTabsView = l.map((r) => ({ id: r.id, kind: r.kind, mint: r.mint, url: r.url, openedAt: r.openedAt, usedAt: r.usedAt }));
    }),
  "bot tabs",
);
chrome.tabs.onActivated.addListener((info) => keeper.onActivated(info));
chrome.tabs.onUpdated.addListener((id, info) => keeper.onUpdated(id, info));
// a window getting focus is not "you used this tab" (Chrome may only have put a bot tab in a new window): no focus listener

/** Close every tab the bot opened (and marked leftovers). Tabs the user opened or took over are never touched. */
async function closeAllBotTabs() {
  const n = (await quiet(keeper.closeAll(), "close all")) || 0;
  pagesSoon();
  return n;
}

/** Close the bot tabs nothing is using (runs on the 30 s alarm, after position changes, and also while the app is closed). */
async function sweepTabs(reserve = 0) {
  let rules;
  if (state.settings) {
    rules = tabRules(state.settings);
    quiet(() => store.local.set({ tabRulesCache: state.settings }), "tab rules");
  } else {
    // the app is closed or has not answered yet: use the last rules it sent (or the defaults) so idle tabs still close
    let cached = null;
    try {
      cached = (await store.local.get("tabRulesCache")).tabRulesCache;
    } catch {
      /* storage unavailable: defaults */
    }
    rules = tabRules(cached);
  }
  const online = state.conn === "connected" && !!state.settings;
  const held = online && state.primed?.positions ? new Set(heldMints(state)) : null; // unknown: charts are left alone
  const required = online ? requiredNow(neededPages()) : new Set();
  const out = await quiet(keeper.sweep({ rules, required, held, xBusy: xRunner.busy(), reserve }), "sweep");
  if (rules.closeIdle) await quiet(keeper.reap(), "leftover tabs");
  return out;
}

// one tab job at a time, so two quick events can never open the same page twice
let tabQueue = Promise.resolve();
const serial = (fn) => (tabQueue = tabQueue.then(fn).catch(() => {}));

async function tabsGet() {
  const { tabs } = await store.session.get("tabs");
  return { gates: {}, ...(tabs || {}) };
}
async function tabsSet(t) {
  await store.session.set({ tabs: t });
}

async function allTabs() {
  try {
    return (await chrome.tabs.query({})).map((t) => ({ id: t.id, url: t.url || t.pendingUrl || "" }));
  } catch {
    return [];
  }
}

function neededPages() {
  const held = state.positions.filter((p) => p.state !== "CLOSED").map((p) => ({ mint: p.mint, symbol: p.symbol }));
  return requiredPages({ settings: state.settings, xmon: { enabled: xSettings.enabled }, held });
}

// is x.com logged in? The X runner knows after its first page; before that the open x.com tab is asked (read only: URL and page text)
let xLogin = null;
async function probeXLogin(tabs) {
  const known = xRunner.status().loggedIn;
  if (known !== null && known !== undefined) return (xLogin = known);
  const tab = findTab({ patterns: ["https://x.com/*"] }, tabs);
  if (!tab) return (xLogin = null);
  if (/\/i\/flow\/login|\/login(\?|$)/.test(tab.url)) return (xLogin = false);
  try {
    const r = await chrome.tabs.sendMessage(tab.id, { t: "xlogin" });
    if (r && r.state === "login") return (xLogin = false);
    if (r && r.state === "ok") return (xLogin = true);
  } catch {
    /* page still loading or no content script yet */
  }
  return xLogin;
}

/**
 * Check the open tabs against the pages the bot needs, open what is missing (reusing tabs), and report the checklist to the
 * app and the panel. Without `force` a page is tried once per browser session, so a tab you closed stays closed.
 * With `force` ("Open missing pages") every missing page is opened. x.com opens pinned and in the background.
 */
function ensurePages({ force = false, openMissing = true } = {}) {
  return serial(async () => {
    if (state.conn !== "connected" || !state.settings) return;
    const required = neededPages();
    let tabs = await allTabs();
    if (openMissing) {
      const t = await tabsGet();
      const plan = planOpen(required, tabs, t.gates, force);
      t.gates = plan.gates;
      if (plan.open.length) {
        await sweepTabs(plan.open.length); // keep to the cap: the longest idle bot tab goes first
        tabs = await allTabs();
      }
      for (const p of plan.open) {
        try {
          const tab = await chrome.tabs.create({ url: markUrl(p.url), active: false, ...(p.pinned ? { pinned: true } : {}) });
          await keeper.track(tab.id, { kind: p.mint ? "dex" : p.id === "x" ? "x" : "page", pageId: p.id, mint: p.mint || "", url: markUrl(p.url) }); // ours: may be closed later
          if (p.id === "x") await store.local.set({ xTab: tab.id }); // the X runner reuses it instead of opening a second tab
        } catch {
          /* Chrome refused (no window yet): the next check tries again if forced */
        }
      }
      await tabsSet(t);
      if (plan.open.length) tabs = await allTabs();
    }
    await probeXLogin(tabs);
    const items = checklist(required, tabs, { xLoggedIn: xLogin });
    state = { ...state, pages: items };
    changed();
    request({ t: "pages", items }, 5000);
  });
}

let pagesTimer = null;
/** Tabs opened or closed: refresh the checklist shortly after (no opening). */
function pagesSoon() {
  clearTimeout(pagesTimer);
  pagesTimer = setTimeout(() => ensurePages({ openMissing: false }), 1500);
}
chrome.tabs.onRemoved.addListener(pagesSoon);
chrome.tabs.onUpdated.addListener((id, info, tab) => {
  // every navigation of every tab in the browser lands here: only a page the bot needs, or a tab the bot opened, is worth a check
  if (state.conn !== "connected" || !(info.url || info.status === "complete")) return;
  const url = info.url || (tab && tab.url) || "";
  if (neededPages().some((p) => p.patterns.some((pt) => urlMatches(url, pt)))) return pagesSoon();
  keeper.has(id).then((ours) => ours && pagesSoon(), () => {});
});

function tabsOnSettings() {
  return ensurePages({ force: false });
}

function tabsOnPositions(prev) {
  const before = new Set(heldMints(prev));
  const fresh = heldMints(state).filter((m) => !prev.primed.positions || !before.has(m));
  if (!fresh.length) return;
  return ensurePages({ force: false });
}

function tabsOnClosed(mint) {
  return serial(() => closeCoinTab(mint));
}

async function closeCoinTab(mint) {
  const t = await tabsGet();
  delete t.gates[`dex-${mint}`]; // a later buy of the same coin may open its chart again
  await tabsSet(t);
  if (tabRules(state.settings).closeDex) await keeper.closeMint(mint); // only a chart tab this extension opened and you did not touch
}

async function openCoin(mint) {
  const hit = findTab({ patterns: [`https://dexscreener.com/solana/${mint}*`, `https://www.dexscreener.com/solana/${mint}*`] }, await allTabs());
  const existing = hit ? await chrome.tabs.get(hit.id).catch(() => null) : null;
  if (existing) {
    await quiet(() => chrome.tabs.update(existing.id, { active: true }), "open coin");
    await quiet(() => chrome.windows.update(existing.windowId, { focused: true }), "open coin");
  } else {
    // you asked for this one and it opens in front: it is your tab, so it is not added to the bot tabs
    await quiet(() => chrome.tabs.create({ url: dexUrl(mint), active: true }), "open coin");
  }
}

// ------------------------------------------------------------------ page awareness (content script asks us)

async function resolveMint(hint) {
  const A = (s) => typeof s === "string" && /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(s);
  if (hint.host.endsWith("pump.fun")) return A(hint.pathMint) ? hint.pathMint : null;
  // Dexscreener: a token link on the page is the best answer; otherwise the URL id is a pair address (ask Dexscreener) or a token address
  for (const m of hint.domMints || []) if (A(m)) return m;
  if (!A(hint.pathId)) return null;
  try {
    const r = await fetch(`https://api.dexscreener.com/latest/dex/pairs/solana/${hint.pathId}`);
    const j = await r.json();
    const base = j?.pairs?.[0]?.baseToken?.address;
    if (A(base)) return base;
  } catch {
    /* offline or blocked: fall through */
  }
  return hint.pathId;
}

// ------------------------------------------------------------------ messages from the panel and the pages

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  // the page or panel can be gone before the answer is ready: answering then must not raise
  const send = (v) => {
    try {
      reply(v);
    } catch {
      /* the sender closed */
    }
  };
  (async () => {
    await booted;
    // messages from the x.com content script (only the bot's job tab is answered)
    if (sender.tab && typeof msg.t === "string" && msg.t.startsWith("x")) return send(xRunner.onMessage(msg, sender));
    switch (msg.t) {
      case "getState":
        return send({ state: publicState() });
      case "pair":
        return send(await pair(msg.code));
      case "unpair":
        await unpair();
        return send({ ok: true });
      case "reconnect":
        attempt = 0;
        connect();
        return send({ ok: true });
      case "cmd":
        if (msg.cmd !== "kill" && msg.cmd !== "resume") return send({ t: "error", error: "Not allowed" });
        return send(await request({ t: "cmd", cmd: msg.cmd }, 10000));
      case "setPrefs":
        prefs = { ...prefs, ...msg.prefs };
        await store.local.set({ prefs });
        changed();
        return send({ ok: true });
      case "closeBotTabs":
        return send({ ok: true, closed: await closeAllBotTabs() });
      case "openPages":
        await ensurePages({ force: true });
        return send({ ok: true });
      case "openCoin":
        await openCoin(String(msg.mint));
        return send({ ok: true });
      case "resolve":
        return send({ mint: await resolveMint(msg.hint) });
      case "verdict":
        if (state.conn !== "connected") return send({ t: "error", error: "Engine offline", offline: true });
        return send(await request({ t: "verdict", mint: msg.mint }, 8000));
      case "check":
        if (state.conn !== "connected") return send({ t: "error", error: "Engine offline", offline: true });
        return send(await request({ t: "check", mint: msg.mint }, 35000));
      default:
        return send({ t: "error", error: "Unknown" });
    }
  })().catch((e) => {
    noteError(`message ${String(msg && msg.t).slice(0, 20)}`, e);
    send({ t: "error", error: "Something went wrong. Try again." });
  });
  return true;
});

chrome.runtime.onConnect.addListener((port) => {
  if (port.name !== "panel") return;
  ports.add(port);
  port.onDisconnect.addListener(() => ports.delete(port));
  try {
    port.postMessage({ t: "state", state: publicState() });
  } catch {
    ports.delete(port);
  }
  connect();
});

// ------------------------------------------------------------------ start up and stay up

quiet(() => chrome.sidePanel?.setPanelBehavior?.({ openPanelOnActionClick: true }), "side panel");
chrome.runtime.onInstalled.addListener(() => {
  quiet(() => chrome.sidePanel?.setPanelBehavior?.({ openPanelOnActionClick: true }), "side panel");
  connect();
});
// a browser start: tab ids are new, so forget the saved ones; marked leftovers that Chrome restored are closed by the sweeps
chrome.runtime.onStartup.addListener(() => {
  quiet(() => store.local.remove("xTab"), "x tab");
  quiet(keeper.resetIds().then(() => sweepTabs()), "start");
  connect();
});
quiet(() => chrome.alarms.create("keepalive", { periodInMinutes: 0.5 }), "alarm");
quiet(() => chrome.alarms.create("xrunner", { periodInMinutes: 0.5 }), "alarm");
chrome.alarms.onAlarm.addListener((a) => {
  if (a.name === "xrunner") xRunner.tick("alarm");
  if (a.name === "keepalive") {
    connect();
    if (state.conn === "connected") ensurePages({ openMissing: false });
    sweepTabs(); // always: idle bot tabs close even while the app is closed
  }
});
connect();
paintBadge();
