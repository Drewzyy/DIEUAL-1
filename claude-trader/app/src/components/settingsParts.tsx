import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../source";
import { useVisible } from "../useVisible";
import type { RecorderStatus } from "../source";
import { readThemePref, saveThemePref } from "../theme";
import type { ThemePref } from "../theme";
import type { BuildInfo, Config, ConnTest, ExtTest, FeedMode, HeliusUsage, KeyStatus, StartupView, UpdateCheck } from "../types";
import { heliusPct } from "../curriculumText";
import type { EngineState } from "../useEngine";
import type { Row } from "../settingsMeta";
import { FeedHealthLine } from "./Health";
import { useUpdater } from "../updater";
import { NOT_SET_UP_STEPS } from "../updaterText";
import { ago, pagesSummary, PAGE_STATE_TEXT, updatedNotice, versionLine } from "../extStatus";
import { OPEN_KEY } from "../nav";
import { MAC_INSTALL_NOTE, MAC_INSTALL_STEPS, RELEASES_URL } from "../macInstall";
import { ProgressBar, stageText, ACTIVE, FALLBACK_URL } from "./UpdateUi";

export function show(v: unknown): string {
  if (typeof v === "boolean") return v ? "On" : "Off";
  if (Array.isArray(v)) return v.join(", ");
  return String(v);
}

export function SettingRow({ row }: { row: Row }) {
  const [open, setOpen] = useState(false);
  const id = `exp-${row.display}`;
  return (
    <div className="set-row" data-setting={row.display}>
      <div className="set-main">
        <span className="lab">
          {row.meta?.label ?? row.display}
          <span className="key">{row.display}</span>
        </span>
        <span className="val">{show(row.value)}</span>
        <button className="info" aria-expanded={open} aria-controls={id} aria-label={`Explain ${row.meta?.label ?? row.display}`} onClick={() => setOpen(!open)}>
          i
        </button>
      </div>
      {open && (
        <div className="explain" id={id}>
          {row.meta ? (
            <>
              <p><b>What it does.</b> {row.meta.what}</p>
              <p><b>A good value.</b> {row.meta.good}</p>
              <p><b>How to set it.</b> {row.meta.how}</p>
            </>
          ) : (
            <p>No explanation written yet for this setting.</p>
          )}
        </div>
      )}
    </div>
  );
}

/** A small ⓘ button with its own explanation, for the parts of Settings that are not plain config values. */
export function Info({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="info inline-i" aria-expanded={open} aria-label={`Explain ${label}`} onClick={() => setOpen(!open)}>i</button>
      {open && <div className="explain" style={{ borderRadius: 10, border: "1px solid var(--line)", marginTop: 6 }}>{children}</div>}
    </>
  );
}

// ------------------------------------------------------------------ accordion

export const SECRETS_URL = "https://github.com/Drewzyy/DIEUAL-1/settings/secrets/actions";

export function readOpen(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function Section({ id, title, summary, open, toggle, children }: { id: string; title: string; summary: string; open: boolean; toggle: () => void; children: ReactNode }) {
  return (
    <section className="acc" data-section={id}>
      <h2>
        <button className="acc-head" aria-expanded={open} aria-controls={`acc-${id}`} onClick={toggle}>
          <span>{title}</span>
          <span className="sum">{summary}</span>
          <span className="chev" aria-hidden="true">&#9656;</span>
        </button>
      </h2>
      {open && <div className="acc-body" id={`acc-${id}`}>{children}</div>}
    </section>
  );
}

// ------------------------------------------------------------------ paper fill presets

export const PRESETS = {
  optimistic: { buyFailPct: 5, sellFailPct: 8, delayMsMin: 200, delayMsMax: 600, slippageCapPct: 25 },
  realistic: { buyFailPct: 10, sellFailPct: 15, delayMsMin: 400, delayMsMax: 1200, slippageCapPct: 15 },
  harsh: { buyFailPct: 20, sellFailPct: 25, delayMsMin: 800, delayMsMax: 2500, slippageCapPct: 10 },
} as const;
export type PresetName = keyof typeof PRESETS;

export function currentPreset(c: Config): PresetName | "custom" {
  const p = c.paperFill;
  for (const [name, v] of Object.entries(PRESETS)) {
    if (v.buyFailPct === p.buyFailPct && v.sellFailPct === p.sellFailPct && v.delayMsMin === p.delayMsMin && v.delayMsMax === p.delayMsMax && v.slippageCapPct === p.slippageCapPct) return name as PresetName;
  }
  return "custom";
}

export function FillPreset({ config, onApplied, engine }: { config: Config; onApplied: (c: Config) => void; engine: EngineState }) {
  const cur = currentPreset(config);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const pick = async (name: PresetName) => {
    try {
      const r = await api.setPaperFill({ preset: name });
      if (r !== "saved" && r !== "sent") throw new Error(r);
      onApplied({ ...config, paperFill: { ...PRESETS[name] } } as Config);
      setMsg({ ok: true, text: "Saved. It applies from the next pretend trade." });
    } catch (e) {
      setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) });
    }
  };
  return (
    <div className="acc-pad">
      <div className="field">
        <div className="lblrow">
          <label htmlFor="fill-preset">Preset</label>
          <Info label="Paper fill preset">
            <p><b>What it does.</b> Fills the five numbers below in one step. Optimistic is easy: few failures and fast fills. Realistic is the default. Harsh makes pretend trades fail and slip more.</p>
            <p><b>A good value.</b> Realistic, or Harsh when you want to judge the strategy. Harsher is safer for judging the strategy: if it still makes money when trades go badly, the result is more believable. Optimistic can make a weak strategy look good.</p>
            <p><b>How to set it.</b> Pick one from the list. It is saved and applies from the next pretend trade, with no restart.</p>
          </Info>
        </div>
        <select id="fill-preset" value={cur} onChange={(e) => e.target.value !== "custom" && pick(e.target.value as PresetName)}>
          <option value="optimistic">Optimistic</option>
          <option value="realistic">Realistic (default)</option>
          <option value="harsh">Harsh</option>
          {cur === "custom" && <option value="custom">Custom (set in config.json)</option>}
        </select>
        {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`}>{msg.text}</div>}
      </div>
      {engine.skipped && engine.skipped.checks.length > 0 && (
        <div className="skipped" style={{ border: "none", paddingTop: 0 }}>
          <h4>Skipped in paper mode</h4>
          <p>Paper cannot copy everything about real trading. These parts are skipped, not hidden.</p>
          <ul>
            {engine.skipped.checks.map((c) => <li key={c.name}><b>{c.name}.</b> {c.why}</li>)}
          </ul>
        </div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ Connections

/** `key`: the Helius key card (Simple). `feed`: data health and the trade feed mode (Advanced). */
export function Connections({ engine, part }: { engine: EngineState; part: "key" | "feed" }) {
  const [status, setStatus] = useState<KeyStatus | null>(null);
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState("");
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    api.heliusStatus().then(setStatus).catch(() => setStatus({ saved: false, hint: "No key saved", storage: "", envOverride: false, unavailable: true }));
  }, []);

  const err = (e: unknown) => String(e instanceof Error ? e.message : e);
  const save = async () => {
    setBusy("save");
    setResult(null);
    try {
      const s = await api.heliusSave(key);
      setKey(""); // the key is never kept in the page after saving
      setStatus(s);
      setResult({ ok: true, text: "Saved. The app is already using it, no restart needed." });
    } catch (e) {
      setResult({ ok: false, text: err(e) });
    }
    setBusy("");
  };
  const test = async () => {
    setBusy("test");
    setResult(null);
    try {
      const r: ConnTest = await api.heliusTest(key);
      setResult({ ok: r.ok, text: r.message });
    } catch (e) {
      setResult({ ok: false, text: err(e) });
    }
    setBusy("");
  };
  const remove = async () => {
    setBusy("remove");
    setResult(null);
    try {
      setStatus(await api.heliusRemove());
      setResult({ ok: true, text: "Key removed. The app is back on the public connection." });
    } catch (e) {
      setResult({ ok: false, text: err(e) });
    }
    setBusy("");
  };

  if (part === "feed") {
    return (
      <div className="acc-pad">
        <div className="field" data-anchor="feedhealth">
          <div className="lblrow">
            <b>Buy/sell data health</b>
            <Info label="Buy/sell data health">
              <p><b>What it does.</b> A coin's score comes from the buys and sells the app sees while it watches the coin for 60 seconds. This panel shows whether those buys and sells are really arriving.</p>
              <p><b>A good value.</b> "Trades read, last minute" above 0 while coins are being watched. "Confirmed by the node" close to "coins being watched".</p>
              <p><b>How to set it.</b> If it stays at 0, save a free Helius key (Settings, Simple, Connections) and press Test connection. If you already did, the line "The data connection says" tells you what the server answered.</p>
            </Info>
          </div>
          <FeedHealthLine feed={engine.feed} />
        </div>
        <FeedModeToggle />
      </div>
    );
  }
  return (
    <div className="acc-pad">
      <div className="field">
        <div className="lblrow">
          <label htmlFor="helius-key">Helius API key</label>
          <Info label="Helius API key">
            <p><b>What it does.</b> Helius is a free service that gives the app a faster, steadier line to the Solana network. Without a key the app uses a shared public line that drops often and misses trades.</p>
            <p><b>A good value.</b> A free Helius key is enough. You never need to pay for this.</p>
            <p><b>How to set it.</b> Get a free key at helius.dev, then Dashboard &gt; API Keys. Paste it here and press Save. It is kept in your computer's secure storage and is never shown again, only its last four characters.</p>
          </Info>
        </div>
        <input id="helius-key" type="password" autoComplete="off" spellCheck={false} placeholder={status?.saved ? "Paste a new key to replace the saved one" : "Paste your key here"} value={key} onChange={(e) => setKey(e.target.value)} />
        <div className="note">Get a free key at <a className="srclink" style={{ marginLeft: 0 }} href="https://www.helius.dev" rel="noreferrer">helius.dev</a>, then Dashboard &gt; API Keys.</div>
      </div>
      <div className="btns">
        <button className="btn" onClick={save} disabled={busy !== "" || key.trim() === ""}>Save</button>
        <button className="btn ghost" onClick={test} disabled={busy !== "" || (key.trim() === "" && !status?.saved)}>Test connection</button>
        <button className="btn danger" onClick={remove} disabled={busy !== "" || !status?.saved}>Remove key</button>
      </div>
      <div className="kvrows" data-testid="helius-status">
        <div><span className="k">Helius key</span><b>{status ? status.hint : "Checking"}</b></div>
        {status?.saved && status.storage && <div><span className="k">Kept in</span>{status.storage}</div>}
        {status?.envOverride && <div className="note">A HELIUS_API_KEY setting on this computer overrides the saved key.</div>}
        {status?.unavailable && <div className="note">{"Saving a key only works in the desktop app. This page is the browser preview."}</div>}
      </div>
      {result && <div className={`result ${result.ok ? "ok" : "bad"}`} role="status">{result.text}</div>}
    </div>
  );
}

const credits = (n: number) => Math.round(n).toLocaleString("en-US");

/** "Watch all pump.fun trades": one program-wide subscription instead of one per watched coin. */
export function FeedModeToggle() {
  const [st, setSt] = useState<FeedMode | null>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const load = () => api.feedMode().then(setSt).catch((e) => setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) }));
  useEffect(() => {
    load();
  }, []);
  const set = async (all: boolean) => {
    try {
      const r = await api.setFeedMode(all);
      if (r !== "saved" && r !== "sent") throw new Error(r);
      setMsg({ ok: true, text: all ? "Saved. The data connection reconnects and now reads every pump.fun trade." : "Saved. Back to one data line per watched coin." });
      await load();
    } catch (e) {
      setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) });
    }
  };
  return (
    <div data-testid="feed-mode" data-anchor="feedmode">
      <Toggle id="feed-all" label="Watch all pump.fun trades" checked={!!st?.allTrades} disabled={!st} onChange={set}>
        <p><b>What it does.</b> On: one data line carries every buy and sell on pump.fun, so the strategy lanes and the recording see every coin for its whole life. Off: the app opens one data line per coin it is watching, so coins it stopped watching go blind.</p>
        <p><b>Bandwidth and credits.</b> pump.fun has about 100 transactions a second. That is roughly 300 KB a second, about 25 GB a day. Helius counts this data: 20 credits per MB, so about 500,000 credits a day. The free plan has 1,000,000 credits a month, so it runs out in about 2 days. The public Solana line (no key) is free but drops often.</p>
        <p><b>A good value.</b> Off on the free Helius plan. On only with a paid plan that has enough credits, or for a short recording session. The line below shows what your connection really uses.</p>
      </Toggle>
      {st && (
        <div className="kvrows">
          <div><span className="k">Data at the current rate</span><b>{st.mbPerDay ? `${st.mbPerDay.toFixed(0)} MB a day, about ${credits(st.creditsPerDay)} Helius credits a day` : "measuring"}</b></div>
          <div><span className="k">Helius free plan</span><b>{credits(st.freeCreditsPerMonth)} credits a month</b></div>
          <div><span className="k">Coins with live buy/sell data</span><b>{st.coinsTracked}</b></div>
        </div>
      )}
      <HeliusUse />
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role="status">{msg.text}</div>}
    </div>
  );
}

/** "Helius use today: N credits (est.)", where it went, and the daily budget the engine keeps to by slowing its node use down. */
export function HeliusUse() {
  const [u, setU] = useState<HeliusUsage | null>(null);
  const [budget, setBudget] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const load = async () => {
    try {
      const j = JSON.parse(await api.learning("helius-usage")) as HeliusUsage;
      setU(j);
      setBudget((b) => (b === "" ? String(Math.round(j.budget)) : b));
    } catch {
      /* the engine is not there (browser preview): the block stays hidden */
    }
  };
  useEffect(() => {
    load();
    const id = setInterval(load, 10_000);
    return () => clearInterval(id);
  }, []);
  const save = async () => {
    try {
      const r = await api.learning(`helius-budget:${budget.trim()}`);
      if (r !== "saved") throw new Error(r);
      setMsg({ ok: true, text: "Saved. The engine keeps to this budget from now on." });
      await load();
    } catch (e) {
      setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) });
    }
  };
  if (!u) return null;
  const pct = heliusPct(u.totalCredits, u.budget);
  return (
    <div data-testid="helius-use" data-anchor="helius-use">
      <div className="kvrows">
        <div><span className="k">Helius use today</span><b>{credits(u.totalCredits)} credits (est.) of {credits(u.budget)} ({pct}%)</b></div>
        <div><span className="k">Where it went</span>{credits(u.rpcCalls)} node calls ({credits(u.rpcCredits)} credits) and {u.streamMb} MB of live trade data ({credits(u.streamCredits)} credits, {u.connections} connections)</div>
        <div><span className="k">What the engine is doing</span>{u.levelText}</div>
        {u.top.length > 0 && <div><span className="k">Biggest calls</span>{u.top.map((t) => `${t.method} ${credits(t.calls)}`).join(", ")}</div>}
        {!!u.coins?.length && <div><span className="k">Busiest coins (live data since the app started)</span>{u.coins.map((c) => `${c.mint.slice(0, 4)}...${c.mint.slice(-4)} ${c.mb} MB`).join(", ")}</div>}
        {u.slotMb !== undefined && <div><span className="k">Connection check and other data</span>{u.slotMb} MB checking the connection, {u.otherMb} MB other</div>}
        {!!u.quietReads && <div><span className="k">Quiet coins</span>{credits(u.quietReads)} price checks, {u.missedReads} found a change the live data had missed</div>}
      </div>
      <div className="s-help">This is counted on this computer from Helius's published prices, so it is an estimate. The Helius dashboard has the exact number. The free plan is about {credits(u.freePerDay)} credits a day.</div>
      <label className="k" htmlFor="helius-budget">Daily budget (credits)</label>{" "}
      <input id="helius-budget" className="inp" inputMode="numeric" value={budget} onChange={(e) => setBudget(e.target.value)} aria-label="Daily Helius budget in credits" />{" "}
      <button className="btn" onClick={save} disabled={budget.trim() === ""}>Save budget</button>
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role="status">{msg.text}</div>}
    </div>
  );
}

// ------------------------------------------------------------------ Recording

export function mb(bytes: number): string {
  return bytes >= 1_048_576 ? `${(bytes / 1_048_576).toFixed(1)} MB` : `${Math.round(bytes / 1024)} KB`;
}

export function Recording() {
  const [st, setSt] = useState<RecorderStatus | null>(null);
  const [days, setDays] = useState("14");
  const [size, setSize] = useState("2000");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const err = (e: unknown) => String(e instanceof Error ? e.message : e);
  const load = () =>
    api.recorderStatus().then((s) => {
      setSt(s);
      setDays(String(s.retentionDays ?? 14));
      setSize(String(s.maxMegabytes ?? 2000));
    }).catch((e) => setMsg({ ok: false, text: err(e) }));
  useEffect(() => {
    load();
  }, []);
  const save = async (patch: { enabled?: boolean; retentionDays?: number; maxMegabytes?: number }) => {
    try {
      const r = await api.setRecorder(patch);
      if (r !== "saved" && r !== "sent") throw new Error(r);
      setMsg({ ok: true, text: "Saved." });
      await load();
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  if (!st) return <div className="acc-pad">{msg ? <div className="result bad">{msg.text}</div> : "Loading."}</div>;
  return (
    <div className="acc-pad">
      <p className="hint">The app keeps every coin and trade it sees in small compressed files. Later, the backtest command replays a strategy on them, so a change can be judged on real data instead of waiting weeks.</p>
      <Toggle id="rec-on" label="Record the live feed" checked={st.enabled} onChange={(v) => save({ enabled: v })}>
        <p><b>What it does.</b> Writes one compressed file per day with every launch and every trade of the coins the app watches. Nothing leaves your PC.</p>
        <p><b>A good value.</b> On. The files are small.</p>
        <p><b>How to set it.</b> Tick or untick. It applies at once.</p>
      </Toggle>
      <div className="field">
        <div className="lblrow">
          <label htmlFor="rec-days">Keep files for (days)</label>
          <Info label="Keep files for (days)">
            <p><b>What it does.</b> Files older than this are deleted.</p>
            <p><b>A good value.</b> 14. Two weeks is enough to judge a change.</p>
            <p><b>How to set it.</b> Type a whole number from 1 to 365.</p>
          </Info>
        </div>
        <input id="rec-days" inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} onBlur={() => save({ retentionDays: Number(days) })} />
      </div>
      <div className="field">
        <div className="lblrow">
          <label htmlFor="rec-mb">Size limit (MB)</label>
          <Info label="Size limit (MB)">
            <p><b>What it does.</b> If the folder grows past this, the oldest files are deleted first.</p>
            <p><b>A good value.</b> 2000.</p>
            <p><b>How to set it.</b> Type a whole number from 50 to 50,000.</p>
          </Info>
        </div>
        <input id="rec-mb" inputMode="numeric" value={size} onChange={(e) => setSize(e.target.value)} onBlur={() => save({ maxMegabytes: Number(size) })} />
      </div>
      <p className="hint">{st.off ? "Recording is off in this run." : `${st.files} file(s), ${mb(st.bytes)}${st.newest ? `, newest ${st.newest}` : ""}.`}</p>
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`}>{msg.text}</div>}
    </div>
  );
}

// ------------------------------------------------------------------ Startup and browser

export function Toggle({ id, label, checked, onChange, disabled, children }: { id: string; label: string; checked: boolean; onChange: (v: boolean) => void; disabled?: boolean; children?: ReactNode }) {
  return (
    <div className="field">
      <div className="lblrow">
        <label className="chk" htmlFor={id}>
          <input id={id} type="checkbox" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
          <span>{label}</span>
        </label>
        {children && <Info label={label}>{children}</Info>}
      </div>
    </div>
  );
}

/** A whole number of minutes, saved when the box loses focus. Out of range values are put back in range. */
export function MinutesField({ id, label, value, min, max, disabled, onSave, children }: { id: string; label: string; value: number; min: number; max: number; disabled?: boolean; onSave: (v: number) => void; children: ReactNode }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const n = Math.round(Number(text));
    const v = Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : value;
    setText(String(v));
    if (v !== value) onSave(v);
  };
  return (
    <div className="field">
      <div className="lblrow">
        <label htmlFor={id}>{label}</label>
        <Info label={label}>{children}</Info>
      </div>
      <input id={id} inputMode="numeric" value={text} disabled={disabled} onChange={(e) => setText(e.target.value)} onBlur={commit} />
    </div>
  );
}

/** `simple`: extension status, pairing and the install steps. `advanced`: Chrome pages, tabs and start at sign-in. */
export function StartupBrowser({ engine, part }: { engine: EngineState; part: "simple" | "advanced" }) {
  const [st, setSt] = useState<StartupView | null>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [code, setCode] = useState<string | null>(null);
  const [showGuide, setShowGuide] = useState(false);
  const err = (e: unknown) => String(e instanceof Error ? e.message : e);
  useEffect(() => {
    api.getStartup().then(setSt).catch((e) => setMsg({ ok: false, text: err(e) }));
  }, []);
  const ext = engine.extension;
  const [test, setTest] = useState<ExtTest | "running" | null>(null);
  const [opening, setOpening] = useState(false);
  const [closing, setClosing] = useState(false);
  const [now, setNow] = useState(Date.now());
  const visible = useVisible();
  useEffect(() => {
    if (!visible) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 5000); // only two "ago" labels read it, 5 s is plenty
    return () => clearInterval(t);
  }, [visible]);
  const runTest = async () => {
    setTest("running");
    try {
      setTest(await api.extTest());
    } catch (e) {
      setTest({ ok: false, error: err(e) });
    }
  };
  const openPages = async () => {
    setOpening(true);
    try {
      setMsg({ ok: true, text: await api.extOpenPages() });
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    } finally {
      setTimeout(() => setOpening(false), 1500);
    }
  };

  const closeTabs = async () => {
    setClosing(true);
    try {
      setMsg({ ok: true, text: await api.extCloseTabs() });
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    } finally {
      setTimeout(() => setClosing(false), 1500);
    }
  };

  const change = async (patch: Partial<StartupView>) => {
    if (!st) return;
    const next = { ...st, ...patch, pages: { ...st.pages, ...(patch.pages ?? {}) } };
    setSt(next);
    try {
      await api.setStartup({ openChrome: next.openChrome, pages: next.pages, closeTabOnClose: next.closeTabOnClose, keepAwake: next.keepAwake, closeIdleTabs: next.closeIdleTabs, xTabIdleMin: next.xTabIdleMin, pageIdleMin: next.pageIdleMin });
      setMsg(null);
    } catch (e) {
      setSt(st);
      setMsg({ ok: false, text: err(e) });
    }
  };
  const autostart = async (on: boolean) => {
    if (!st) return;
    try {
      const v = await api.setAutostart(on);
      setSt({ ...st, autostart: v });
      setMsg(null);
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  const pair = async () => {
    try {
      setCode(await api.extPairStart());
      setMsg(null);
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  const unpair = async () => {
    try {
      await api.extUnpair();
      setCode(null);
      setMsg({ ok: true, text: "Unpaired. The extension can no longer connect until you pair it again." });
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  const openNow = async () => {
    try {
      setMsg({ ok: true, text: await api.openChromeNow() });
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  const folder = async () => {
    try {
      await api.openExtensionFolder();
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
  };
  // the code disappears once the extension has used it
  useEffect(() => {
    if (ext?.paired) setCode(null);
  }, [ext?.paired]);

  const link = !ext ? "Checking" : ext.connected ? "Connected" : ext.paired ? "Paired, Chrome is not connected right now" : "Not paired yet";
  const pagesOff = !st?.openChrome;
  return (
    <div className="acc-pad" data-testid="startup-browser">
      {part === "simple" && <>
      <div className="kvrows" data-testid="ext-status">
        <div><span className="k">Chrome extension</span><b className={ext?.connected ? "pos" : ""}>{link}</b></div>
        {ext && ext.paired && (
          <>
            <div data-testid="ext-versions"><span className="k">Versions</span>{versionLine(ext)}</div>
            <div data-testid="ext-heartbeat"><span className="k">Last heartbeat</span>{ago(ext.heartbeatMs, now)}</div>
          </>
        )}
        {st && !st.chromeFound && <div className="note">Chrome was not found on this computer. The app will open your default browser instead, but the extension needs Chrome.</div>}
      </div>
      {ext && updatedNotice(ext) && <div className="result ok" role="status" data-testid="ext-updated">{updatedNotice(ext)}.</div>}
      {ext?.paired && ext.link === "reloading" && <div className="result" role="status" data-testid="ext-reloading">The extension is older than the files on disk (v{ext.version} and v{ext.diskVersion}). The app asked it to reload.</div>}
      {ext?.paired && ext.connected && ext.link === "manual" && st && (
        <div className="result bad" role="alert" data-testid="ext-manual">
          <b>Please reload the extension from the new folder once.</b> It runs files from another folder, so it cannot update itself (Chrome has v{ext.version}, the app's folder has v{ext.diskVersion}).
          <ol className="steps">
            <li>In Chrome open <b>chrome://extensions</b>.</li>
            <li>Remove the old Claude Trader extension (press Remove on its card).</li>
            <li>Press <b>Load unpacked</b> and pick this folder: <code>{st.extensionFolder}</code></li>
            <li>Open the side panel and pair again (press Get pairing code here). After this, it updates by itself.</li>
          </ol>
          <div className="btns" style={{ marginTop: 8 }}><button className="btn" onClick={folder}>Show the extension folder</button></div>
        </div>
      )}
      <div className="btns">
        {!ext?.paired && <button className="btn" onClick={pair}>Get pairing code</button>}
        {ext?.paired && <button className="btn ghost" onClick={pair}>Pair again</button>}
        {ext?.paired && <button className="btn danger" onClick={unpair}>Unpair</button>}
        <button className="btn ghost" onClick={openNow}>Open Chrome now</button>
        <button className="btn ghost" onClick={runTest} disabled={!ext?.connected || test === "running"} data-testid="ext-test-btn">{test === "running" ? "Testing..." : "Test connection"}</button>
      </div>
      {test && test !== "running" && (
        <div className={`result ${test.ok ? "ok" : "bad"}`} role="status" data-testid="ext-test-result">
          {test.ok ? `Connected. The ping went to the extension and back in ${test.latencyMs} ms (extension v${test.extVersion}).` : test.error}
        </div>
      )}
      </>}
      {part === "advanced" && ext?.paired && (
        <div className="field" data-testid="pages-check">
          <div className="lblrow"><label>Pages the bot needs</label></div>
          {ext.pages.length === 0 ? (
            <p className="note">{ext.connected ? "Waiting for the extension to look at your tabs." : "The extension is not connected, so the pages cannot be checked."}</p>
          ) : (
            <>
              <ul className="checks">
                {ext.pages.map((p) => (
                  <li key={p.id}><span className={`ed ${p.state}`} /><span className="lbl">{p.label}</span><span className={`st ${p.state}`}>{PAGE_STATE_TEXT[p.state]}</span></li>
                ))}
              </ul>
              <p className="note">{(() => { const c = pagesSummary(ext.pages); return `${c.ok} of ${c.need} open. Checked ${ago(ext.pagesTs, now)}.`; })()} {ext.pages.some((p) => p.state === "loggedout") && "x.com shows a login page: log in with your spare X account in that tab. "}Pages you switched off above are not opened.</p>
            </>
          )}
          <div className="btns"><button className="btn ghost" onClick={openPages} disabled={!ext.connected || opening} data-testid="open-pages-btn">{opening ? "Opening..." : "Open missing pages"}</button> <button className="btn ghost" onClick={closeTabs} disabled={!ext.connected || closing} data-testid="close-tabs-btn">{closing ? "Closing..." : "Close all bot tabs"}</button></div>
        </div>
      )}
      {part === "simple" && code && (
        <div className="paircode" data-testid="pair-code">
          <div className="note">Paste this code into the Claude Trader side panel in Chrome. It works once and ends in 10 minutes.</div>
          <div className="code">{code}</div>
          {api.kind === "demo" && <div className="note">DEMO: this code is not real.</div>}
        </div>
      )}
      {part === "advanced" && st && (
        <>
          <Toggle id="su-chrome" label="Open Chrome when Claude Trader starts" checked={st.openChrome} onChange={(v) => change({ openChrome: v })}>
            <p><b>What it does.</b> Starts Chrome for you so the extension can connect to the app. If Chrome is already open, nothing happens.</p>
            <p><b>A good value.</b> On.</p>
            <p><b>How to set it.</b> Tick or untick the box. It takes effect the next time the app starts.</p>
          </Toggle>
          <div className="field">
            <div className="lblrow"><label>Pages the extension may open</label></div>
            <div className="subtoggles">
              <Toggle id="su-pump" label="pump.fun home page (optional)" checked={st.pages.pumpFunHome} disabled={pagesOff} onChange={(v) => change({ pages: { ...st.pages, pumpFunHome: v } })}>
                <p><b>What it does.</b> Lets "Open missing pages" open pump.fun, where new coins appear, so you can watch. The bot does not read this tab: it gets new coins from its own feed. So it is not opened at launch, the checklist shows it as "Opens when needed", and a pump.fun tab the bot opened is closed after it sits unused (see below).</p>
                <p><b>A good value.</b> Your choice. The bot works the same either way.</p>
              </Toggle>
              <Toggle id="su-dex" label="Dexscreener chart of each coin the bot buys" checked={st.pages.dexscreenerHeld} disabled={pagesOff} onChange={(v) => change({ pages: { ...st.pages, dexscreenerHeld: v } })}>
                <p><b>What it does.</b> When the bot buys a coin, the extension opens that coin's Dexscreener chart in a background tab so you can watch it. One tab per coin, never duplicated.</p>
                <p><b>A good value.</b> On.</p>
              </Toggle>
            </div>
          </div>
          <Toggle id="su-close" label="Close a coin's tab when its trade closes" checked={st.closeTabOnClose} onChange={(v) => change({ closeTabOnClose: v })}>
            <p><b>What it does.</b> When the bot sells a coin for good, the extension closes the chart tab it opened for that coin. It never closes tabs you opened yourself, or a chart tab you clicked on.</p>
            <p><b>A good value.</b> On, to keep Chrome tidy. Off if you like to look at the chart after a trade.</p>
          </Toggle>
          <Toggle id="su-idle" label="Close tabs the bot is not using" checked={st.closeIdleTabs} onChange={(v) => change({ closeIdleTabs: v })}>
            <p><b>What it does.</b> The extension keeps a list of the tabs it opened itself. When the X reader has had no job for a while, its x.com tab is closed and opened again for the next job. An optional page it opened (like pump.fun home) is closed after it sits unused, unless the checklist still needs it.</p>
            <p><b>Your tabs are safe.</b> It never closes a tab you opened. If you switch to a bot tab or go to another site in it, that tab becomes yours and the bot never closes or reuses it. The side panel lists the bot tabs and has "Close all bot tabs".</p>
            <p><b>A good value.</b> On.</p>
          </Toggle>
          <div className="subtoggles">
            <MinutesField id="su-xidle" label="Close the X tab after (minutes without an X job)" value={st.xTabIdleMin} min={1} max={240} disabled={!st.closeIdleTabs} onSave={(v) => change({ xTabIdleMin: v })}>
              <p><b>What it does.</b> How long the X reader's tab stays open with no X job. It opens again by itself on the next job.</p>
              <p><b>A good value.</b> 3.</p>
              <p><b>How to set it.</b> Type a whole number from 1 to 240.</p>
            </MinutesField>
            <MinutesField id="su-pidle" label="Close other unused bot pages after (minutes)" value={st.pageIdleMin} min={1} max={240} disabled={!st.closeIdleTabs} onSave={(v) => change({ pageIdleMin: v })}>
              <p><b>What it does.</b> How long an optional page the bot opened (like pump.fun home) may sit unused before it is closed. Pages the checklist still needs stay open.</p>
              <p><b>A good value.</b> 10.</p>
              <p><b>How to set it.</b> Type a whole number from 1 to 240.</p>
            </MinutesField>
          </div>
          <Toggle id="su-auto" label="Start Claude Trader when you sign in to your computer" checked={st.autostart} onChange={autostart}>
            <p><b>What it does.</b> Opens the app by itself when you sign in to Windows or your Mac, so the bot is running without you remembering.</p>
            <p><b>A good value.</b> Your choice. Leave it off until you trust the bot.</p>
          </Toggle>
          <Toggle id="su-awake" label="Keep this computer awake while the bot runs" checked={st.keepAwake} onChange={(v) => change({ keepAwake: v })}>
            <p><b>What it does.</b> Stops Windows or your Mac from going to sleep while Claude Trader is open. A sleeping computer cannot watch coins or sell. The screen can still turn off. It is released when you close the app.</p>
            <p><b>A good value.</b> On.</p>
          </Toggle>
        </>
      )}
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role="status">{msg.text}</div>}

      {part === "simple" && <div className="field" data-anchor="extguide">
        <button className="btn ghost" style={{ width: "fit-content" }} aria-expanded={showGuide} onClick={() => setShowGuide(!showGuide)}>
          {showGuide ? "Hide" : "Show"}: Install the Chrome extension
        </button>
        {showGuide && (
          <div className="guide" data-testid="ext-guide">
            <p className="note">Do this once. Chrome does not let apps install extensions for you, so these steps are by hand. The app keeps a copy of the extension in a folder that never moves, and updates the files in it. Load the extension from THAT folder, not from the install folder. Then the extension updates by itself with the app.</p>
            <ol>
              <li>Press <b>Show the extension folder</b> below. A window opens with the extension files (File Explorer on Windows, Finder on a Mac).</li>
              <li>In Chrome, type <b>chrome://extensions</b> in the address bar and press Enter.</li>
              <li>Turn on <b>Developer mode</b> (switch at the top right).</li>
              <li>Press <b>Load unpacked</b> and pick the folder from step 1 (the one that holds manifest.json). On a Mac, in the file window press Command, Shift and G, paste the folder path shown below, and press Open.</li>
              <li>Click the puzzle icon in Chrome and pin <b>Claude Trader</b>. Click its icon to open the side panel.</li>
              <li>Here in the app, press <b>Get pairing code</b>. Paste the code into the side panel and press Connect.</li>
            </ol>
            <p className="note">The status above turns to Connected. After that it connects by itself every time. Chrome may show a "Disable developer mode extensions" notice at start. Choose Keep. The extension never gets your Helius key or any secret. It cannot buy or sell, only look, run a scam check, and press the kill switch.</p>
            <div className="btns">
              <button className="btn" onClick={folder}>Show the extension folder</button>
            </div>
            {st && <div className="note" data-testid="ext-folder">Folder to load: <code>{st.extensionFolder}</code> (extension v{st.extensionVersion || "?"}). Do not load the copy inside the install folder.</div>}
          </div>
        )}
      </div>}
    </div>
  );
}

// ------------------------------------------------------------------ About and updates

export function About() {
  const [info, setInfo] = useState<BuildInfo | null>(null);
  const [fb, setFb] = useState<UpdateCheck | null>(null);
  const u = useUpdater();
  const { phase, version, progress, message, current, fallback, kind } = u.state;
  useEffect(() => {
    api.buildInfo().then(setInfo).catch(() => {});
  }, []);
  // the old GitHub page is only looked up when the updater fails
  useEffect(() => {
    if (phase === "error" && fallback && !fb) api.checkUpdates().then(setFb).catch(() => {});
  }, [phase, fallback, fb]);
  const checking = phase === "checking";
  const active = ACTIVE.includes(phase);
  const shown = info?.version ?? current;
  return (
    <div className="acc-pad">
      <div className="kvrows" data-testid="about">
        <div><span className="k">App version</span><b>{info ? `${info.version} (${info.shortSha})` : "..."}</b> <span className="note">built {info?.builtAtText ?? "..."}</span></div>
      </div>
      <div className="btns">
        <button className="btn" onClick={u.check} disabled={checking || active || phase === "confirm"}>{checking ? "Checking" : "Check for updates"}</button>
        {phase === "ready" && <button className="btn" onClick={u.start}>Update and restart</button>}
      </div>
      <div className="inline-check" data-testid="auto-install" data-anchor="autoupdate">
        <label>
          <input type="checkbox" checked={u.autoInstall} onChange={(e) => u.setAutoInstall(e.target.checked)} /> Install updates by themselves
        </label>
        <Info label="Install updates by themselves">
          <p><b>What it does.</b> When the check (at start and every 6 hours) finds a signed update, the app waits until no position is open, then installs it and restarts. It never sells a position to make room, in paper or live mode. If an install fails it tries again at the next check.</p>
          <p><b>A good value.</b> On.</p>
          <p><b>How to set it.</b> Tick or untick. It applies at once.</p>
          <p><b>Safety.</b> Updates are signed. The app only installs an update that matches its built-in key. Your settings, trade history and learning live in the app data folder and stay.</p>
        </Info>
        <div className="row-help">Installs a signed update when no position is open.</div>
      </div>
      <details className="guide" data-testid="mac-install" style={{ marginTop: 10 }}>
        <summary><b>Install on Mac</b></summary>
        <ol className="steps">
          {MAC_INSTALL_STEPS.map((x) => <li key={x}>{x}</li>)}
        </ol>
        <div className="btns" style={{ marginBottom: 8 }}>
          <button className="btn" onClick={() => api.openLink(RELEASES_URL)}>Open the newest release</button>
        </div>
        <p className="note">{MAC_INSTALL_NOTE}</p>
      </details>
      {phase === "uptodate" && <div className="result ok" role="status">{u.state.message.startsWith("Your Mac") ? u.state.message : `You're up to date (version ${shown}).`}</div>}
      {(phase === "ready" || phase === "confirm") && <div className="result" role="status"><b>Version {version} is ready.</b> Press Update and restart. Open paper positions are closed the normal way first.{u.openPositions > 0 && ` ${u.openPositions} position${u.openPositions === 1 ? " is" : "s are"} open now.`}</div>}
      {active && (
        <div className="result" role="status">
          <div>{stageText(phase, version, u.openPositions, progress)}</div>
          <ProgressBar value={phase === "closing" ? null : progress} />
        </div>
      )}
      {phase === "error" && (
        <div className="result bad" role="alert">
          {message}
          {kind === "not-set-up" && (
            <>
              <p style={{ margin: "8px 0 4px" }}><b>To switch it on (once):</b></p>
              <ol className="steps">
                {NOT_SET_UP_STEPS.map((x) => <li key={x}>{x}</li>)}
              </ol>
              <div className="btns" style={{ marginTop: 8 }}>
                <button className="btn" onClick={() => api.openLink(SECRETS_URL)}>Open GitHub secrets page</button>
              </div>
            </>
          )}
          {fallback && kind !== "not-set-up" && (
            <>
              <div className="btns" style={{ marginTop: 8 }}>
                <button className="btn" onClick={() => api.openLink(fb?.latest?.url ?? FALLBACK_URL)}>Open download page</button>
              </div>
              <ol className="steps">
                {(fb?.steps ?? []).map((s) => <li key={s}>{s}</li>)}
              </ol>
            </>
          )}
        </div>
      )}

    </div>
  );
}

export function Appearance() {
  const [pref, setPref] = useState<ThemePref>(readThemePref);
  const opts: [ThemePref, string][] = [["light", "Light"], ["dark", "Dark"], ["system", "System"]];
  return (
    <div className="acc-pad">
      <div className="seg" role="radiogroup" aria-label="Appearance" style={{ width: "fit-content" }}>
        {opts.map(([v, label]) => (
          <button key={v} role="radio" aria-checked={pref === v} onClick={() => { setPref(v); saveThemePref(v); }}>{label}</button>
        ))}
      </div>
    </div>
  );
}

