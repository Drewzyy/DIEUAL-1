// How Settings is laid out: the short Simple view and the Advanced page. Pure data and helpers (tested with node --test).
import type { Row } from "./settingsMeta";
import type { SearchEntry, Target } from "./settingsSearch";

export interface AdvSection {
  id: string;
  title: string;
  summary: string;
  blurb: string;
}

/** The Advanced sections, in order. A few clear groups, not dozens of dropdowns. */
export const ADV_SECTIONS: AdvSection[] = [
  { id: "buying", title: "Buying rules", summary: "Which coins, Scam Shield, the buy moment", blurb: "Which coins the app looks at, the Scam Shield checks a coin must pass, what a coin must show while it is watched, and the exact moment of a buy. Scam Shield cannot be loosened by the learning feature." },
  { id: "selling", title: "Selling rules", summary: "Stops, targets, hold time", blurb: "When and how a position is sold. Every position closes within 5 minutes unless a lane says otherwise." },
  { id: "risk", title: "Risk, fees and paper fills", summary: "Limits, costs, pretend fills", blurb: "Hard limits that protect your money, the costs the app expects to pay, and how pretend trades fail and slip. The learning feature can never raise trade size or loosen these." },
  { id: "strategies", title: "Strategies", summary: "Every lane: on or off, status, trades", blurb: "Each lane is one way of picking coins. Switch a lane on or off here. Click a lane to see and read its settings. All lanes are paper only." },
  { id: "learning", title: "Learning and market", summary: "Reviews, allocator, exploration, market mode, rules", blurb: "How the app reviews its closed trades, how it shares size between lanes, how it explores when trades are rare, and the Hot, Normal or Cold market dial." },
  { id: "xmon", title: "X Monitor", summary: "Pacing, scoring weights", blurb: "Reads X for each coin that links to it, through the Chrome extension. It is optional and it only reads." },
  { id: "browser", title: "Browser, data feed and recording", summary: "Chrome tabs, trade feed, recordings", blurb: "How the app starts, how it uses Chrome, how much trade data it reads, and the files it keeps for replay." },
  { id: "lab", title: "Lab tools", summary: "Replay every lane on recorded data", blurb: "Tools that replay recorded coins through every lane. Paper only." },
];

/** Config top-level key to the Advanced section that shows it. Keys not listed here are not shown as plain rows. */
export const SECTION_OF_KEY: Record<string, string> = {
  feed: "buying", observation: "buying", entry: "buying", filters: "buying",
  exits: "selling", slicing: "selling",
  risk: "risk", paper: "risk", fees: "risk", paperFill: "risk",
  strategies: "strategies",
  learning: "learning", marketMode: "learning",
  xMonitor: "xmon",
};

/** Config rows the Simple view already shows with its own control. They are not listed again in Advanced. */
export const SIMPLE_ROWS = new Set<string>([
  "mode",
  "risk.minTradeSol",
  "risk.maxTradeSol",
  "risk.dailyLossLimitPct",
  "risk.dailyLossLimitEnabled",
  "paper.maxLearning",
  "learning.explore.targetTradesPerDay",
]);

/** Where a Simple-only row is found when someone searches for it. */
export const SIMPLE_ANCHOR: Record<string, string> = {
  mode: "mode",
  "risk.minTradeSol": "tradesize",
  "risk.maxTradeSol": "tradesize",
  "risk.dailyLossLimitPct": "dailyloss",
  "risk.dailyLossLimitEnabled": "dailyloss",
  "paper.maxLearning": "papermax",
  "learning.explore.targetTradesPerDay": "target",
};

export function advancedRows(rows: Row[]): Row[] {
  return rows.filter((r) => !SIMPLE_ROWS.has(r.path) && SECTION_OF_KEY[r.section] !== undefined);
}

/** The section a config row is shown in, or null when it is shown in Simple or not as a row. */
export function sectionOfRow(r: Row): string | null {
  if (SIMPLE_ROWS.has(r.path)) return null;
  return SECTION_OF_KEY[r.section] ?? null;
}

/** A lane in the Strategies table: its config key (when it has parameters), name and style. */
export interface LaneDef {
  /** Lane style id, as the engine names it. */
  style: string;
  /** Prefix of its parameter rows, e.g. "strategies.gradConfirm." */
  prefixes: string[];
}

/** Lane definitions from the config: momentum (entry rules), the deep sprint and every strategy with a style. */
export function laneDefs(cfg: Record<string, unknown>): LaneDef[] {
  const out: LaneDef[] = [{ style: "momentum", prefixes: [] }];
  const sprint = cfg.sprint as { style?: string } | undefined;
  if (sprint && typeof sprint.style === "string") out.push({ style: sprint.style, prefixes: ["sprint."] });
  const st = (cfg.strategies ?? {}) as Record<string, unknown>;
  for (const [k, v] of Object.entries(st)) {
    if (v && typeof v === "object" && typeof (v as { style?: unknown }).style === "string") {
      out.push({ style: (v as { style: string }).style, prefixes: [`strategies.${k}.`] });
    }
  }
  return out;
}

/** Rows that belong to a lane's parameters. */
export function laneRows(def: LaneDef, rows: Row[]): Row[] {
  // the on/off switch and the style name are in the table row already
  return rows.filter((r) => def.prefixes.some((p) => r.display.startsWith(p)) && !/\.(enabled|style)$/.test(r.display));
}

/** Strategy rows that are not one lane's parameters (presets, structure, re-check, allocator, auto-pause, lab). */
export function sharedStrategyRows(rows: Row[], defs: LaneDef[]): Row[] {
  const lanePrefixes = defs.flatMap((d) => d.prefixes).filter((p) => p.startsWith("strategies."));
  return rows.filter((r) => r.section === "strategies" && !lanePrefixes.some((p) => r.display.startsWith(p)));
}

/** Which lane (style) a config row belongs to, if any. */
export function laneOfRow(r: Row, defs: LaneDef[]): string | undefined {
  if (r.section === "strategies" || r.section === "sprint") return defs.find((d) => d.prefixes.some((p) => r.display.startsWith(p)))?.style;
  return undefined;
}

/** Old `openSection(id)` callers (top bar chip, update message, storage steps) mapped to the new layout. */
export function routeFor(id: string): Target {
  switch (id) {
    case "lab": return { view: "advanced", section: "lab", anchor: "lab" };
    case "startup": return { view: "simple", anchor: "extension" };
    case "storage": return { view: "simple", anchor: "datafolder" };
    case "about": return { view: "simple", anchor: "updates" };
    case "stocks": return { view: "simple", anchor: "stocks" };
    case "connections": return { view: "simple", anchor: "connections" };
    case "connectors": return { view: "simple", anchor: "connectors" };
    case "tips": return { view: "simple", anchor: "tips" };
    case "appearance": return { view: "simple", anchor: "appearance" };
    case "xmonitor": return { view: "advanced", section: "xmon", anchor: "xmon" };
    case "recording": return { view: "advanced", section: "browser", anchor: "recording" };
    case "rules": return { view: "advanced", section: "learning", anchor: "rules" };
    default: {
      if (ADV_SECTIONS.some((s) => s.id === id)) return { view: "advanced", section: id, anchor: id };
      return { view: "simple", anchor: id };
    }
  }
}

const label = (r: Row) => r.meta?.label ?? r.display;

/** Search entries for every plain config row shown in Advanced (one per setting, not one per ladder step). */
export function configEntries(rows: Row[], defs: LaneDef[]): SearchEntry[] {
  const seen = new Set<string>();
  const out: SearchEntry[] = [];
  for (const r of rows) {
    const sec = sectionOfRow(r);
    if (!sec) continue;
    if (seen.has(r.path)) continue;
    seen.add(r.path);
    const s = ADV_SECTIONS.find((x) => x.id === sec)!;
    const lane = laneOfRow(r, defs);
    out.push({
      id: `cfg:${r.display}`,
      title: label(r),
      where: `Advanced > ${s.title}${lane ? ` > ${lane}` : ""}`,
      keywords: `${r.display.replace(/\./g, " ")} ${lane ?? ""}`,
      text: r.meta ? `${r.meta.what} ${r.meta.good}` : "",
      target: { view: "advanced", section: sec, lane, anchor: r.display },
    });
  }
  return out;
}

const simple = (anchor: string, title: string, text: string, keywords = ""): SearchEntry => ({
  id: `simple:${anchor}`,
  title,
  where: "Simple",
  text,
  keywords,
  target: { view: "simple", anchor },
});

const adv = (section: string, anchor: string, title: string, text: string, keywords = ""): SearchEntry => ({
  id: `adv:${anchor}`,
  title,
  where: `Advanced > ${ADV_SECTIONS.find((s) => s.id === section)?.title ?? section}`,
  text,
  keywords,
  target: { view: "advanced", section, anchor },
});

/** Entries for the Simple items and for the Advanced controls that are not plain config rows. */
export function manualEntries(): SearchEntry[] {
  return [
    simple("mode", "Mode", "Paper means pretend money. Live trading is locked.", "paper live pretend practice trading mode"),
    simple("tradesize", "Trade size", "How much SOL each trade uses, from the smallest to the largest.", "amount bankroll sol position size min max"),
    simple("dailyloss", "Daily loss limit", "Stops new trades after a bad day. A switch turns the stop on or off.", "drawdown halt stop for the day switch on off loss limit"),
    simple("killswitch", "Kill switch", "Shows whether the kill switch is on. The red button at the top stops all trading.", "emergency stop panic halt"),
    simple("target", "Target trades per day", "A soft goal for paper trades across all lanes in a day.", "goal volume explore trades a day"),
    simple("learningmode", "Learning mode", "Starts loose to learn fast, then gets pickier as it learns. Paper only.", "learn explorer strictness dial curriculum collect trades loose tighten model"),
    simple("appearance", "Appearance", "Light, dark or follow the computer.", "theme dark light colors system"),
    simple("lowpower", "Low power when hidden", "Stops screen redraws and timers while the window is minimized or hidden. Trading keeps running.", "battery hidden minimized background cpu performance idle power saver"),
    simple("autoupdate", "Install updates by themselves", "Installs a signed update when no position is open.", "auto update upgrade install restart"),
    simple("updates", "Updates and version", "The app version and the Check for updates button.", "version build check update"),
    simple("helius", "Helius key", "A free key that gives the app a faster, steadier line to Solana.", "key api rpc connection secret test save remove"),
    simple("stocks", "Stocks: Alpaca keys, Finnhub and SEC email", "Paste your Alpaca paper keys, test the connection, add the optional news key and the SEC contact email.", "stocks stock market alpaca finnhub sec edgar email key secret paper keys test shares etf"),
    { ...simple("stocks", "Crypto takes over when stocks are closed", "While the US stock market is closed the stock widgets dim and crypto widgets move to the top of the dashboard. Turn it off to only dim them. It is in the Stocks box.", "dashboard layout stocks closed after hours market hours dim crypto main page widgets order resize"), id: "simple:cryptotakeover", where: "Simple > Stocks" },
    simple("stocks", "Time Travel and pattern memory", "Replay past stock days after hours to practice, load years of SPY and QQQ history, speed, battery pause and the pattern vote.", "time travel replay practice pattern memory history scenarios vote shadow battery speed spy qqq after hours"),
    simple("extension", "Chrome extension", "Status and pairing of the Chrome extension.", "chrome browser pair pairing code unpair side panel install extension"),
    simple("followed", "Followed X accounts", "Accounts you trust to name coins early. Only a thesis signal, never a buy by itself.", "x twitter follow kol handle account thesis"),
    simple("connectors", "Obsidian, Discord and webhook", "Optional links that copy recorded facts to other apps. They cannot place a trade.", "obsidian vault notes discord webhook notify alert connector markdown"),
    simple("datafolder", "Data folder", "Where the app keeps its database, logs and recordings. You can move it.", "storage disk drive path move folder files export import brain backup transfer windows mac"),
    simple("tips", "Tips and help", "Plain explanations, a glossary and the walkthrough.", "help glossary walkthrough guide explain faq"),
    adv("strategies", "strategies", "Strategies table", "Every lane with an on or off switch, its status and its trades. Click a lane for its settings.", "lanes lane strategy on off switch resume pause"),
    adv("risk", "fillpreset", "Paper fill realism preset", "Optimistic, Realistic or Harsh: how often pretend trades fail and how late they fill.", "paper fill failure slippage delay preset harsh optimistic realistic"),
    adv("learning", "allocator", "Allocator", "Gives each lane a size from how its trades did after fees.", "weight size exploration floor lane judged trades"),
    adv("learning", "explore", "Exploration budget", "Loosens one entry gate of a quiet lane, a step at a time, while the day's goal is not met.", "explore idle loosen step budget"),
    adv("strategies", "presets", "Trader presets", "Run a lane behind the Setuh or TJR preset, the structure filter or the re-check.", "setuh tjr preset structure recheck re-check"),
    adv("learning", "learningmode", "Learning mode numbers", "Starting strictness, learning trades per hour, how often the model is checked, and how loose each rule starts.", "learning mode strictness explorer cap refit interval loose bounds"),
    adv("learning", "resource", "Resource use", "How much memory the engine holds, how big the database is, and events a second.", "ram memory cpu database size events performance slow light"),
    adv("learning", "rules", "My rules (Rules.md)", "Lane on or off and never-trade filters read from your vault.", "rules.md vault never trade filter lane switch"),
    adv("xmon", "xmon", "X Monitor pacing", "How fast and how often pages are read, and the pause button.", "x twitter pacing pause seconds pages hour cache spare account"),
    adv("browser", "startup", "Chrome and startup options", "Open Chrome at start, close idle tabs, start at sign-in, keep the computer awake.", "chrome tabs autostart windows mac macos awake sleep pages dexscreener pump.fun home"),
    adv("browser", "feedmode", "Watch all pump.fun trades", "One data line for every trade instead of one per coin. Uses many Helius credits.", "feed bandwidth credits program subscription mode data"),
    adv("browser", "recording", "Recording", "Keeps the live feed in compressed files for replay. Days to keep and size limit.", "recorder retention days size megabytes replay backtest"),
    adv("lab", "lab", "Strategy Lab", "Replay every lane on your recorded data with fees and failed trades.", "replay backtest recorded days run compare exits insights deployer boost block0"),
  ];
}

/** Every entry the search looks through. */
export function allEntries(rows: Row[], cfg: Record<string, unknown>): SearchEntry[] {
  const defs = laneDefs(cfg);
  const lanes: SearchEntry[] = defs.map((d) => ({
    id: `lane:${d.style}`,
    title: `Lane: ${d.style}`,
    where: "Advanced > Strategies",
    keywords: `${d.style.replace(/-/g, " ")} lane strategy`,
    text: "On or off, status, trades and parameters of this lane.",
    target: { view: "advanced", section: "strategies", lane: d.style, anchor: `lane-${d.style}` } as Target,
  }));
  return [...manualEntries(), ...lanes, ...configEntries(rows, defs)];
}
