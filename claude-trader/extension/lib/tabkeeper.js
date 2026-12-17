// Bot tabs: every tab this extension opened, so it can close the ones the bot is no longer using.
// Kept in chrome.storage.local, NOT .session: Chrome wipes storage.session whenever the extension is reloaded or updated (the app
// reloads it on every update), which used to forget every open bot tab so none was ever closed. Tab ids survive an extension
// reload but not a browser restart, so on a browser start the list is cleared (resetIds) and leftovers are found by their marker.
//
// Marker: every address the bot opens ends in "#claude-trader" (a fragment: never sent to the site, never reloads the page).
// A marked tab that is not in the list is an orphan (left from before a restart) and is closed when it is idle.
//
// Rules:
//   - Only tabs listed here are ever closed. A tab the user opened is never listed, so it is never closed.
//   - A listed tab the user interacts with is handed over: it is removed from the list for good and never closed or reused.
//     Interaction means the user switched to it (it became the active tab more than a few seconds after the bot opened it, and
//     not because Chrome picked it after another tab closed), or its address left the site the bot opened it for.
//     A window getting focus alone is NOT interaction. A tab that is active only because Chrome opened it in a new window is
//     marked "ambiguous": it is closed once nobody is looking at it, and deferred while its window is focused.
//   - Right before closing, the tab is looked up again. If it is gone, active, or on another site, it is not closed.
//
// Everything Chrome-specific is passed in, so the same code runs in tests with a fake browser and a fake clock.

export const DEFAULT_TAB_RULES = { closeIdle: true, xIdleMin: 3, pageIdleMin: 10, closeDex: true, maxTabs: 4 };
const KEY = "botTabs";
export const MARK = "#claude-trader";
const GRACE_MS = 5000; // an activation this soon after the bot opened the tab is Chrome's doing, not the user's
const AUTO_ACTIVATE_MS = 800; // Chrome activates a neighbour right after a tab closes
const ORPHAN_QUIET_MS = 2 * 60_000; // an unlisted marked tab used in the last 2 minutes is left alone

/** The address the bot opens: the page plus the marker (an existing fragment is kept as it is). */
export const markUrl = (u) => (typeof u === "string" && u && !u.includes("#") ? u + MARK : u);
export const hasMark = (u) => typeof u === "string" && u.endsWith(MARK);
export const unmarkUrl = (u) => (hasMark(u) ? u.slice(0, -MARK.length) : u);

const hostOf = (u) => {
  try {
    return new URL(u).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
};
const clampMin = (v, d) => (Number.isFinite(Number(v)) && Number(v) >= 1 ? Math.min(Number(v), 240) : d);

/** The tab rules from the app's startup settings (missing values use the defaults). */
export function tabRules(startup) {
  const s = startup || {};
  return {
    closeIdle: s.closeIdleTabs !== false,
    xIdleMin: clampMin(s.xTabIdleMin, DEFAULT_TAB_RULES.xIdleMin),
    pageIdleMin: clampMin(s.pageIdleMin, DEFAULT_TAB_RULES.pageIdleMin),
    closeDex: s.closeTabOnClose !== false,
    maxTabs: Number.isFinite(Number(s.maxBotTabs)) && Number(s.maxBotTabs) >= 1 ? Math.min(Number(s.maxBotTabs), 20) : DEFAULT_TAB_RULES.maxTabs,
  };
}

/** Is this address still the page the bot opened the tab for? */
export function stillOurs(rec, url) {
  if (!url) return true; // still loading
  const h = hostOf(url);
  if (rec.kind === "dex") return h === "dexscreener.com" && (!rec.mint || url.includes(rec.mint));
  return h === rec.host;
}

export function createTabKeeper({ chrome, store, now, onRelease = () => {}, log = () => {} }) {
  let queue = Promise.resolve();
  let lastRemovedAt = -1e12;
  // never rejects: a failed tab call is logged and the answer is undefined (nothing here may become an unhandled rejection)
  const serial = (fn) => {
    const p = queue.then(fn).catch((e) => {
      try {
        log(`bot tabs: ${(e && e.message) || e}`);
      } catch {
        /* ignore */
      }
      return undefined;
    });
    queue = p;
    return p;
  };
  const load = async () => {
    try {
      return { ...((await store.get(KEY)) || {}) };
    } catch {
      return {};
    }
  };
  const save = async (m) => {
    try {
      await store.set(KEY, m);
    } catch {
      /* storage full or gone: the list lives on in memory for this call */
    }
  };

  function track(tabId, { kind, pageId = "", mint = "", url = "" }) {
    if (tabId == null) return Promise.resolve();
    return serial(async () => {
      const m = await load();
      const t = now();
      m[tabId] = { id: tabId, kind, pageId: pageId || kind, mint, url, host: hostOf(url), openedAt: t, usedAt: t };
      await save(m);
    });
  }

  /** The bot used this tab just now (the X reader loaded a page in it). */
  function used(tabId) {
    return serial(async () => {
      const m = await load();
      if (!m[tabId]) return;
      m[tabId].usedAt = now();
      await save(m);
    });
  }

  function forget(tabId) {
    return serial(async () => {
      const m = await load();
      if (!m[tabId]) return;
      delete m[tabId];
      await save(m);
    });
  }

  async function releaseNow(m, tabId, why) {
    const rec = m[tabId];
    if (!rec) return false;
    delete m[tabId];
    await save(m);
    log(`tab ${tabId} (${rec.kind}) handed over to you: ${why}`);
    // take the marker off, so a later start never mistakes this tab for a leftover (a fragment change does not reload the page)
    try {
      const tab = await chrome.tabs.get(Number(tabId));
      const u = tab && (tab.url || tab.pendingUrl);
      if (hasMark(u)) await chrome.tabs.update(Number(tabId), { url: unmarkUrl(u) });
    } catch {
      /* gone */
    }
    try {
      onRelease(rec, why);
    } catch {
      /* ignore */
    }
    return true;
  }

  /** Hand a tab over to the user: it is never closed or reused by the bot again. */
  function release(tabId, why = "used") {
    return serial(async () => releaseNow(await load(), tabId, why));
  }

  /** Chrome closed a tab: the neighbour it activates next is not the user's choice. */
  const noteRemoved = () => {
    lastRemovedAt = now();
  };

  function onActivated(info) {
    const tabId = info && info.tabId;
    if (tabId == null) return Promise.resolve();
    const t = now();
    return serial(async () => {
      const m = await load();
      const rec = m[tabId];
      if (!rec) return false;
      if (t - rec.openedAt < GRACE_MS || t - lastRemovedAt < AUTO_ACTIVATE_MS) {
        rec.ambiguous = true; // active, but probably not by the user's hand: decided when the bot wants to close it
        await save(m);
        return false;
      }
      return releaseNow(m, tabId, "you opened it");
    });
  }

  function onUpdated(tabId, info) {
    if (!info || !info.url) return Promise.resolve();
    return serial(async () => {
      const m = await load();
      const rec = m[tabId];
      if (!rec) return;
      if (!stillOurs(rec, info.url)) return releaseNow(m, tabId, "its address was changed");
    });
  }

  /** A window getting focus is not interaction (the tab may only be in front because Chrome made a new window for it). */
  const onFocus = () => Promise.resolve();

  /** Close one listed tab. Re-checks first: a tab that is gone, active or on another site is not closed. */
  async function closeNow(m, tabId, why) {
    const rec = m[tabId];
    if (!rec) return false;
    let tab = null;
    try {
      tab = await chrome.tabs.get(Number(tabId));
    } catch {
      tab = null;
    }
    if (!tab) {
      delete m[tabId];
      await save(m);
      return false;
    }
    if (!stillOurs(rec, tab.url || tab.pendingUrl || "")) {
      await releaseNow(m, tabId, "its address was changed");
      return false;
    }
    if (tab.active) {
      if (!rec.ambiguous) {
        await releaseNow(m, tabId, "it was the active tab");
        return false;
      }
      // in front only because Chrome put it there: close it unless its window is the one you are looking at (then try again later)
      let focused = true;
      try {
        if (chrome.windows && chrome.windows.get) focused = !!(await chrome.windows.get(tab.windowId)).focused;
      } catch {
        focused = true;
      }
      if (focused) return false;
    }
    delete m[tabId];
    await save(m);
    try {
      await chrome.tabs.remove(Number(tabId));
      log(`closed bot tab ${tabId} (${rec.kind}): ${why}`);
      return true;
    } catch {
      return false;
    }
  }

  const closeTab = (tabId, why = "closed") => serial(async () => closeNow(await load(), tabId, why));

  /** The chart tab of a coin whose position closed. */
  function closeMint(mint, why = "its position closed") {
    return serial(async () => {
      const m = await load();
      let n = 0;
      for (const id of Object.keys(m)) if (m[id].kind === "dex" && m[id].mint === mint && (await closeNow(m, id, why))) n++;
      return n;
    });
  }

  /**
   * Close the tabs the bot is not using. `rules` from tabRules(), `required` the page ids the checklist needs open right now,
   * `held` the mints of open positions (null when not known yet, then charts are left alone), `xBusy` true while an X job runs.
   */
  function sweep({ rules, required = new Set(), held = null, xBusy = false, reserve = 0 }) {
    return serial(async () => {
      const m = await load();
      const t = now();
      const closed = [];
      // 1. the same page open twice (a race, or an old list): keep the oldest, close the rest
      if (rules.closeIdle) {
        const seen = new Map();
        for (const r of Object.values(m).sort((a, b) => a.openedAt - b.openedAt)) {
          if (r.kind === "x") continue;
          const key = r.kind === "dex" ? `dex-${r.mint}` : r.pageId;
          if (!seen.has(key)) seen.set(key, r.id);
          else if (await closeNow(m, r.id, "duplicate")) closed.push(String(r.id));
        }
      }
      for (const id of Object.keys(m)) {
        const r = m[id];
        if (r.kind === "dex") {
          if (rules.closeDex && held && r.mint && !held.has(r.mint) && (await closeNow(m, id, "its position closed"))) closed.push(id);
          continue;
        }
        if (!rules.closeIdle) continue;
        if (r.kind === "x") {
          if (!xBusy && t - r.usedAt >= rules.xIdleMin * 60_000 && (await closeNow(m, id, "no X job"))) closed.push(id);
          continue;
        }
        if (!required.has(r.pageId) && t - r.usedAt >= rules.pageIdleMin * 60_000 && (await closeNow(m, id, "not needed"))) closed.push(id);
      }
      // 2. too many bot tabs: close the longest idle ones (never a chart of an open position, never the X tab during a job)
      if (rules.closeIdle) {
        const cap = Math.max(1, rules.maxTabs || DEFAULT_TAB_RULES.maxTabs);
        const protectedRec = (r) => (r.kind === "dex" && (!held || !r.mint || held.has(r.mint))) || (r.kind === "x" && xBusy) || required.has(r.pageId);
        let left = Object.values(m).sort((a, b) => a.usedAt - b.usedAt);
        for (const r of left) {
          if (Object.keys(m).length + reserve <= cap) break;
          if (protectedRec(r)) continue;
          if (await closeNow(m, r.id, "too many bot tabs")) closed.push(String(r.id));
        }
      }
      return closed;
    });
  }

  /**
   * Close tabs that carry the bot's marker but are not in the list (left from before a browser restart or a lost list).
   * Skips tabs that are in front or were used in the last 2 minutes. Never touches a tab without the marker.
   */
  function reap() {
    return serial(async () => {
      let tabs = [];
      try {
        tabs = await chrome.tabs.query({});
      } catch {
        return [];
      }
      const m = await load();
      const t = now();
      const out = [];
      for (const tab of tabs) {
        if (!tab || m[tab.id] || tab.active || !hasMark(tab.url || tab.pendingUrl || "")) continue;
        if (tab.lastAccessed && t - tab.lastAccessed < ORPHAN_QUIET_MS) continue;
        try {
          await chrome.tabs.remove(tab.id);
          out.push(tab.id);
          log(`closed leftover bot tab ${tab.id}`);
        } catch {
          /* gone */
        }
      }
      return out;
    });
  }

  /** A browser start: tab ids are new, so the saved ids mean nothing (they could even be somebody else's tab now). */
  function resetIds() {
    return serial(async () => {
      await save({});
    });
  }

  function closeAll() {
    return serial(async () => {
      const m = await load();
      let n = 0;
      for (const id of Object.keys(m)) if (await closeNow(m, id, "Close all bot tabs")) n++;
      // tabs the user asked to close are closed even when idle rules are off; leftovers with the marker go too
      for (const tab of await chrome.tabs.query({}).catch(() => [])) {
        if (!tab || m[tab.id] || tab.active || !hasMark(tab.url || tab.pendingUrl || "")) continue;
        try {
          await chrome.tabs.remove(tab.id);
          n++;
        } catch {
          /* gone */
        }
      }
      return n;
    });
  }

  async function list() {
    const m = await load();
    return Object.values(m).sort((a, b) => a.openedAt - b.openedAt);
  }

  const has = async (tabId) => !!(await load())[tabId];

  return { track, used, forget, release, onActivated, onUpdated, onFocus, noteRemoved, closeTab, closeMint, sweep, reap, resetIds, closeAll, list, has, idle: () => queue };
}
