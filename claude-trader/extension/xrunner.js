// X Monitor runner (background worker side). It takes one job at a time from the app, opens the page in ONE reused
// background tab (never focused), waits for the page's own data, sends the structured result back, and waits
// 8 to 15 seconds before the next page. It only reads. It never clicks, types, posts, likes or follows.
//
// Everything Chrome-specific is passed in (`deps`), so the same code runs in the tests with a fake browser and a fake clock.
import { Pacer, gapMs } from "./lib/xpace.js";
import { jobUrlOk, newCollector, addPiece, addPageState, isComplete, buildResult, ACCOUNT_PROBLEM } from "./lib/xjob.js";

export const JOB_TIMEOUT_MS = 28_000;
export const DOM_FALLBACK_AT_MS = 14_000;
const POLL_MS = 250;
const IDLE_POLL_MS = 3000;
const LOGIN_RETRY_MS = 5 * 60_000;
const HEARTBEAT_MS = 20_000;
const NAP_SLICE_MS = 5_000;
const STALL_MS = 90_000;
const RUN_LIMIT_MS = 75_000;

/** Wait for a promise, but give up after `ms` (the real timer, so a hung browser call cannot freeze the loop). */
function withTimeout(p, ms, onTimeout) {
  let t;
  const timeout = new Promise((resolve) => {
    t = setTimeout(() => {
      try {
        onTimeout && onTimeout();
      } catch {
        /* ignore */
      }
      resolve(null);
    }, ms);
  });
  return Promise.race([p, timeout]).finally(() => clearTimeout(t));
}

export function createXRunner(deps) {
  const { chrome, ask, connected, now, sleep, rand, getSettings, store, log = () => {}, refreshSettings = null, onChange = () => {}, onTab = () => {}, owns = null, mark = (u) => u } = deps;
  // onTab("opened" | "used", tabId, url): tells the bot-tab list about the job tab, so it can close it when idle
  const tabNote = (what, id, url) => {
    try {
      onTab(what, id, url);
    } catch {
      /* the list is optional */
    }
  };
  let pacer;
  try {
    pacer = new Pacer(getSettings().pace);
  } catch {
    pacer = new Pacer(undefined); // settings not readable yet: safe defaults, the loop reads them again
  }
  let running = false;
  let gen = 0; // each (re)start of the loop gets a new number; an older loop that wakes up later sees it is stale and ends
  let lastBeat = 0; // the loop shows signs of life at least every few seconds; a long silence means it is stuck
  let lastTick = 0;
  let lastHeartbeat = 0;
  let lastRefresh = 0;
  let starts = 0;
  let loopError = "";
  let loopErrorAt = 0;
  let current = null; // { job, collector, tabId }
  let loggedIn = null;
  let last = { at: 0, kind: "", state: "", error: "" };

  const beat = () => {
    lastBeat = now();
  };

  /** Sleep in short slices so the loop keeps showing signs of life (and stops soon after it was replaced). */
  async function nap(ms, g) {
    let left = ms;
    beat();
    while (left > 0 && (g === undefined || g === gen)) {
      const s = Math.min(left, NAP_SLICE_MS);
      await sleep(s);
      left -= s;
      beat();
    }
  }

  function fail(where, e) {
    loopError = `${where}: ${(e && e.message) || String(e)}`.slice(0, 200);
    loopErrorAt = now();
    try {
      log(`x runner: ${loopError}`);
    } catch {
      /* a broken logger must not stop the runner */
    }
  }

  async function persist() {
    try {
      await store.set("xpace", pacer.toJSON());
    } catch {
      /* storage can fail: pacing then restarts from zero, which only makes it slower */
    }
  }

  async function restore() {
    try {
      const saved = await store.get("xpace");
      if (saved) pacer = new Pacer(getSettings().pace, saved);
    } catch {
      /* ignore */
    }
  }

  function status() {
    const s = pacer.status(now());
    return { loggedIn, paused: s.paused, pausedReason: s.pausedReason, pausedUntil: s.pausedUntil, loadsLastHour: s.loadsLastHour, loadsToday: s.loadsToday, lastError: last.error };
  }

  /** What this runner knows about itself, for the app (inside every xnext and xstatus) and for the side panel. */
  function info() {
    let st = {};
    try {
      const cfg = getSettings() || {};
      const known = cfg.known !== false;
      const connectedNow = !!connected();
      const recentError = loopError && now() - loopErrorAt < 5 * 60_000 ? loopError : "";
      let reader = "idle";
      if (!running || recentError) reader = "error";
      else if (known && cfg.enabled && !cfg.paused && connectedNow) reader = "running";
      st = { running, enabled: known ? !!cfg.enabled : null, settingsKnown: known, loopError: recentError, lastTickMs: lastTick, reader, starts, ...status() };
    } catch (e) {
      st = { running, enabled: null, settingsKnown: false, loopError: String((e && e.message) || e).slice(0, 200), lastTickMs: lastTick, reader: "error", starts };
    }
    return st;
  }

  /** Tell the app we are alive, even when idle or off. At most one every 20 s unless forced. Never throws. */
  async function heartbeat(force = false) {
    try {
      if (!connected()) return;
      if (!force && now() - lastHeartbeat < HEARTBEAT_MS) return;
      lastHeartbeat = now();
      await ask({ t: "xstatus", ...info() });
    } catch (e) {
      fail("heartbeat", e);
    }
  }

  async function tabFor(url) {
    const id = await store.get("xTab");
    if (id != null) {
      try {
        // never load a page in a tab the bot does not own (an id kept across a browser restart can be the user's tab now)
        if (owns && !(await owns(id))) throw new Error("not ours");
        await chrome.tabs.get(id);
        await chrome.tabs.update(id, { url: mark(url), active: false });
        tabNote("used", id, url);
        return id;
      } catch {
        /* the tab was closed: open a new one */
      }
    }
    const t = await chrome.tabs.create({ url: mark(url), active: false });
    await store.set("xTab", t.id);
    tabNote("opened", t.id, mark(url));
    return t.id;
  }

  /** Messages from the content script on x.com. Only the job tab is answered; everything else gets nothing. */
  function onMessage(msg, sender) {
    const tabId = sender && sender.tab && sender.tab.id;
    if (!msg || typeof msg.t !== "string") return undefined;
    if (msg.t === "xhello") {
      if (current && tabId === current.tabId) {
        const j = current.job;
        return { active: true, job: { id: j.id, kind: j.kind, key: j.key, focalId: j.tweetId || "", ownerRestId: "" } };
      }
      return { active: false };
    }
    if (!current || tabId !== current.tabId || msg.jobId !== current.job.id) return undefined;
    const c = current.collector;
    if (msg.t === "xpiece") {
      addPiece(c, msg.piece, now());
    } else if (msg.t === "xpage") {
      addPageState(c, msg.state);
      return { done: isComplete(c, now()) };
    } else if (msg.t === "xhttp") {
      c.http.push({ op: msg.op, status: msg.status });
      if (msg.status === 429) c.state = c.state || "limited";
      else if (msg.status === 401) c.state = c.state || "login";
      else if (msg.status === 403) c.state = c.state || "locked";
    } else if (msg.t === "xrate") {
      if (msg.rate && String(msg.rate.remaining) === "0") c.rateExhausted = true;
    }
    return { done: isComplete(c, now()) };
  }

  async function waitFor(c, tabId) {
    const t0 = now();
    let triedDom = false;
    for (;;) {
      if (isComplete(c, now())) return;
      const age = now() - t0;
      if (age >= JOB_TIMEOUT_MS) return;
      if (!triedDom && age >= DOM_FALLBACK_AT_MS && c.pieces === 0 && !c.state) {
        triedDom = true;
        try {
          const r = await chrome.tabs.sendMessage(tabId, { t: "xdom", kind: c.job.kind });
          if (r && r.piece) {
            c.source = "dom";
            addPiece(c, r.piece, now());
          }
        } catch {
          /* no content script in the tab: nothing to read */
        }
      }
      await nap(POLL_MS);
    }
  }

  async function runJob(job) {
    const t0 = now();
    if (!jobUrlOk(job)) {
      await ask({ t: "xresult", jobId: job && job.id, ok: false, state: "bad_job", error: "The app sent an address that is not an x.com page this extension may open." });
      return;
    }
    // a followed account (SPEC 4e-2): its recent posts must be fresh, so the cache is skipped, but the account is never read more than
    // once in 10 minutes and the followed accounts never use more than their share of the hour. The app enforces the same; this is the second lock.
    const isFollow = job.follow === true && job.kind === "profile";
    if (isFollow) {
      pacer.setFollow(getSettings().follow);
      const ok = pacer.followCheck(job.key, t0);
      if (!ok.ok) {
        await ask({ t: "xresult", jobId: job.id, ok: false, state: "deferred", error: ok.reason === "account" ? "This account was read less than 10 minutes ago." : "The followed accounts have used their share of this hour's pages." });
        return;
      }
    }
    const cached = isFollow ? null : pacer.cacheGet(`${job.kind}:${job.key}`, t0);
    if (cached) {
      await ask({ ...cached, jobId: job.id, cached: true });
      return;
    }
    const c = newCollector(job, t0);
    let tabId;
    try {
      pacer.recordLoad(t0);
      if (isFollow) pacer.recordFollow(job.key, t0);
      current = { job, collector: c, tabId: -1 };
      tabId = await tabFor(job.url);
      current.tabId = tabId;
    } catch (e) {
      current = null;
      await ask({ t: "xresult", jobId: job.id, ok: false, state: "tab", error: "Could not open a background tab in Chrome." });
      await persist();
      return;
    }
    try {
      await waitFor(c, tabId);
    } finally {
      // keep `current` until the result is built, then drop it so stray pages are ignored
    }
    const result = buildResult(c, now());
    tabNote("used", tabId, job.url);
    if (c.rateExhausted && result.ok && !c.state) result.rateLow = true;
    current = null;
    if (result.ok) {
      loggedIn = true;
      pacer.cachePut(`${job.kind}:${job.key}`, result, now());
    }
    if (c.state === "login") loggedIn = false;
    if (ACCOUNT_PROBLEM.has(c.state)) {
      const until = pacer.onLimited(now(), c.state);
      log(`X paused until ${new Date(until).toISOString()} (${c.state})`);
    }
    last = { at: now(), kind: job.kind, state: result.state, error: result.ok ? "" : result.error };
    await ask(result);
    await persist();
  }

  async function loop(g) {
    try {
      await restore();
    } catch (e) {
      fail("restore", e);
    }
    while (g === gen) {
      beat();
      try {
        const settings = getSettings();
        pacer.setPace(settings.pace);
        await heartbeat();
        if (settings.known === false || !settings.enabled || settings.paused || !connected()) {
          await nap(IDLE_POLL_MS, g);
          continue;
        }
        if (loggedIn === false && now() - last.at < LOGIN_RETRY_MS) {
          // x.com showed a login page: do not keep loading pages. Look again in a few minutes.
          await heartbeat(true);
          await nap(30_000, g);
          continue;
        }
        const can = pacer.canLoad(now());
        if (!can.ok) {
          // keep the app informed (it shows "X paused: account limited") but do not ask for work
          await heartbeat(true);
          await nap(Math.min(can.waitMs, can.reason === "paused" ? 30_000 : 10_000), g);
          continue;
        }
        lastHeartbeat = now();
        const r = await ask({ t: "xnext", ...info() });
        if (g !== gen) return;
        if (!r || !r.job) {
          await nap(IDLE_POLL_MS, g);
          continue;
        }
        await withTimeout(runJob(r.job), RUN_LIMIT_MS, () => {
          current = null;
        });
        await nap(gapMs(settings.pace, rand), g);
      } catch (e) {
        fail("loop", e);
        try {
          await nap(IDLE_POLL_MS, g);
        } catch {
          /* nothing else to do */
        }
      }
    }
  }

  function startLoop(why) {
    gen += 1;
    starts += 1;
    running = true;
    beat();
    const g = gen;
    try {
      log(`x runner: starting (${why})`);
    } catch {
      /* ignore */
    }
    loop(g).then(
      () => {
        if (g === gen) running = false;
      },
      (e) => {
        fail("loop ended", e);
        if (g === gen) running = false;
      },
    );
  }

  /**
   * Called by the alarm (every 30 s), on connect and on a settings message. Starts the loop if it is not running or looks stuck,
   * asks the app for the settings, and sends the heartbeat. Safe to call any time; never throws.
   */
  async function tick(why = "tick") {
    try {
      lastTick = now();
      if (!running) startLoop(why);
      else if (now() - lastBeat > STALL_MS) {
        fail("stalled", new Error(`no sign of life for ${Math.round((now() - lastBeat) / 1000)} s`));
        current = null;
        startLoop("restart after a stall");
      }
    } catch (e) {
      fail("tick", e);
    }
    try {
      if (refreshSettings && connected() && now() - lastRefresh >= 10_000) {
        lastRefresh = now();
        await refreshSettings();
      }
    } catch (e) {
      fail("settings", e);
    }
    await heartbeat(why !== "alarm" && why !== "interval");
    try {
      onChange();
    } catch {
      /* the panel can be gone */
    }
  }

  return {
    start() {
      if (running) return;
      startLoop("start");
    },
    stop() {
      running = false;
      gen += 1;
    },
    tick,
    heartbeat,
    info,
    onMessage,
    status,
    runJob,
    get pacer() {
      return pacer;
    },
    get current() {
      return current;
    },
    /** True while a job is loading in the X tab (the idle closer leaves it alone then). */
    busy: () => !!current,
  };
}
