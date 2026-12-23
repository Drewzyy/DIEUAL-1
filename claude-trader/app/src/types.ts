export type AgentId =
  | "claude-bot"
  | "scam-shield"
  | "token-picker"
  | "executor"
  | "hold-timer"
  | "thesis-finder"
  | "memecoin-monitor"
  | "x-monitor"
  | "top-trader-monitor"
  | "top-gainers";

export type StatusColor = "green" | "amber" | "grey" | "red";

/** Mirrors engine/src/events.rs */
export type EngineEvent =
  | { type: "status"; agent: AgentId; color: StatusColor; line: string }
  | { type: "pulse"; from: AgentId; to: AgentId; text: string }
  | { type: "activity"; ts: number; agent: AgentId; text: string; mint: string | null; sourceUrl?: string | null }
  | { type: "decision"; ts: number; agent: AgentId; text: string }
  | { type: "token"; ts: number; mint: string; symbol: string; name: string; creator: string; mcapSol: number }
  | {
      type: "verdict";
      ts: number;
      mint: string;
      symbol: string;
      stage: string;
      outcome: "pass" | "block";
      reason: string;
      detail: string;
      verdict: RiskVerdict;
      evidence: Evidence[];
    }
  | {
      type: "score";
      ts: number;
      mint: string;
      symbol: string;
      score: number;
      minScore: number;
      picked: boolean;
      buyers: number;
      buys: number;
      sells: number;
      ratio: number;
      priceChangePct: number;
      curveSol: number;
      mcapSol: number;
      gates: string[];
    }
  | { type: "shield-summary"; ts: number; checked: number; blocked: number; passed: number; byReason: { reason: string; count: number }[] }
  | { type: "positions"; ts: number; positions: PositionView[] }
  | { type: "stats"; ts: number; balanceSol: number; bankrollSol: number; solUsd: number; replay: boolean; totalPnlTodaySol?: number; totalPnlSol?: number; tradesTodayAll?: number; openAll?: number; buysTodayAll?: number; sellsTodayAll?: number; unrealizedSol?: number; lanes: LaneStats[] }
  | ({ type: "kill" } & KillState)
  | ({ type: "learning" } & LearningSnapshot)
  | ({ type: "curriculum" } & CurriculumView)
  | { type: "links"; mint: string; website: string; twitter: string; telegram: string }
  | { type: "skipped"; executor: string; checks: { name: string; why: string }[] }
  | ({ type: "extension"; ts: number } & ExtensionStatus)
  | ({ type: "feed-health" } & FeedHealth)
  | ({ type: "funnel" } & Funnel)
  | ({ type: "lab" } & LabView)
  | ({ type: "lanes" } & LanesView)
  | ({ type: "insights" } & InsightsView)
  | ({ type: "flow" } & FlowView)
  | ({ type: "x-monitor" } & XMonitorView)
  | ({ type: "market" } & MarketView)
  | ({ type: "stocks" } & StocksView);

/** Mirrors engine/src/xmon/mod.rs XMonitorView: X Monitor and Thesis Finder. */
export interface XMonitorView {
  ts: number;
  enabled: boolean;
  paused: boolean;
  mode: string;
  /** working | waiting | paused | not-logged-in | off */
  state: string;
  statusLine: string;
  thesisLine: string;
  extAlive: boolean;
  /** The extension is connected to the app (separate from reading X). */
  extConnected: boolean;
  /** The extension's X reader: running | idle | error | "" (not reported yet). */
  extReader: string;
  extRunning: boolean | null;
  extEnabled: boolean | null;
  extLoopError: string;
  /** When the extension last checked in about X (0 = never since the app started). */
  extLastCheckinMs: number;
  loggedIn: boolean | null;
  pausedReason: string;
  pausedUntilMs: number;
  loadsLastHour: number;
  maxPerHour: number;
  jobs: { queued: number; running: number; done: number; failed: number; stale: number };
  checkedHour: number;
  rising: XRising[];
  latest: XCheckRow[];
  stories: XStory[];
  narratives: XNarrative[];
  /** The accounts followed as a thesis and narrative source (not copy trading). */
  follow?: FollowView;
  /** True for seeded screenshot data. */
  demo?: boolean;
}

/** Mirrors engine/src/xmon/follow.rs: the followed accounts, their signals and record, Auto-discover. */
export interface FollowAccount {
  handle: string;
  addedMs: number;
  /** user | auto */
  source: string;
  muted: boolean;
  mutedAuto: boolean;
  mutedMs: number;
  muteNote: string;
  lastPollMs: number;
  lastOkMs: number;
  lastError: string;
  postsSeen: number;
  signals: number;
  skipped: number;
  untracked: number;
  judged: number;
  hits: number;
  misses: number;
  flats: number;
  hitRatePct: number;
  avgEndPct: number;
  lastSignalMs: number;
  points: number;
  verdict: string;
}

export interface FollowSignal {
  id: number;
  ts: number;
  handle: string;
  postId: string;
  postUrl: string;
  postText: string;
  postMs: number;
  /** ca | ticker | theme */
  kind: string;
  mint: string;
  symbol: string;
  theme: string;
  /** open | judged | unknown | untracked */
  state: string;
  skipReason: string;
  price0: number;
  mcap0: number;
  preRisePct: number | null;
  points: number;
  /** hit | miss | flat | "" */
  outcome: string;
  peakPct: number;
  lowPct: number;
  endPct: number;
  resolvedMs: number;
  tradeId: number;
}

export interface FollowSuggestion {
  handle: string;
  coins: number;
  winners: number;
  posts: { url: string; symbol: string; peakSol: number }[];
  reason: string;
}

export interface FollowView {
  enabled: boolean;
  accounts: FollowAccount[];
  signals: FollowSignal[];
  suggestions: FollowSuggestion[];
  discover: boolean;
  sharePct: number;
  minPollMins: number;
  maxAccounts: number;
  pagesHour: number;
  pagesBudget: number;
  muted: number;
  demo?: boolean;
}

/** Mirrors engine/src/flow.rs: paper trades per day, why a lane did not trade, the exploration budget. */
export interface FlowBlocker { gate: string; count: number }
export interface FlowExploreChange { id: number; ts: number; key: string; label: string; before: number; after: number }
export interface LaneFlow {
  lane: string;
  name: string;
  on: boolean;
  offReason: string;
  trades24h: number;
  trades6h: number;
  lastTradeMs: number;
  turnedDown: number;
  blockers: FlowBlocker[];
  explore: FlowExploreChange[];
}
export interface FlowView {
  ts: number;
  total24h: number;
  target: number;
  exploreEnabled: boolean;
  exploreIdleHours: number;
  exploreStepPct: number;
  minViableSol: number;
  lanes: LaneFlow[];
  demo?: boolean;
}

export interface XRising {
  handle: string;
  name: string;
  url: string;
  followers: number;
  gain: number;
  gainPct: number;
  minutes: number;
  why: string;
  symbol: string;
}

export interface XCheckRow {
  ts: number;
  mint: string;
  symbol: string;
  kind: string;
  handle: string;
  url: string;
  linkLabel: string;
  /** ready | unknown | blocked | nolink | off */
  status: string;
  score: number;
  points: number;
  reason: string;
  flags: string[];
  blocks: string[];
  rank: number;
  clones: number;
}

export interface XStory {
  mint: string;
  symbol: string;
  name: string;
  ts: number;
  kind: string;
  url: string;
  handle: string;
  author: string;
  text: string;
  reach: number;
  views: number;
  tweetAgeMin: number | null;
  rank: number;
  clones: number;
  cluster: string;
}

export interface XNarrative {
  key: string;
  label: string;
  kind: string;
  url: string;
  count: number;
  symbols: string[];
  firstMs: number;
  lastMs: number;
  text: string;
}

/** Mirrors engine/src/xmon/mod.rs XSettings (the user's X Monitor choices). */
export interface XSettings {
  enabled: boolean;
  paused: boolean;
  minGapSecs: number;
  maxGapSecs: number;
  maxLoadsPerHour: number;
  cacheMinutes: number;
}

/** Mirrors engine/src/events.rs FeedHealthView: is buy/sell data reaching the Token Picker? */
export interface FeedHealth {
  ts: number;
  coinsConnected: boolean;
  tradesConnected: boolean;
  watched: number;
  subsActive: number;
  tradesLastMin: number;
  tradesTotal: number;
  lastTradeMs: number;
  lastError: string;
  /** Plain warning, empty when all is well. */
  warn: string;
  rugRequests: number;
  rugFailures: number;
  /** "Watch all pump.fun trades" is on. */
  allTrades?: boolean;
  /** Coins with live buy/sell state right now. */
  coinsTracked?: number;
  /** Coins the strategy lanes follow over their life right now. */
  lifecycleCoins?: number;
  /** Data at the current rate, per day, and its Helius cost in credits per day. */
  mbPerDay?: number;
  creditsPerDay?: number;
}

/** Settings > Connections: the trade feed mode and what its data costs. */
export interface FeedMode {
  allTrades: boolean;
  coinsTracked: number;
  mbPerDay: number;
  creditsPerDay: number;
  freeCreditsPerMonth: number;
  programSubscribed: boolean;
}

/** Mirrors engine/src/events.rs FunnelView: where coins dropped off today. */
export interface Funnel {
  ts: number;
  /** Coins whose buys and sells reach the app right now. */
  feedCoins?: number;
  /** Coins the strategy lanes follow right now. */
  lanesFollowing?: number;
  allTrades?: boolean;
  seen: number;
  blocked: number;
  blockedReasons: { reason: string; count: number }[];
  inProgress: number;
  scored: number;
  scoredNoTrades: number;
  bestScore: number;
  bestSymbol: string;
  minScore: number;
  bestBlockedBy: { reason: string; count: number }[];
  picked: number;
  bought: number;
  rugFallbackPassed: number;
  rugFallbackBlocked: number;
  /** True for seeded screenshot data. */
  demo?: boolean;
}

/** One line of the "pages the bot needs" checklist (engine/src/events.rs PageStatus). */
export interface PageStatus {
  id: string;
  label: string;
  state: "open" | "missing" | "loggedout" | "off" | "standby";
  url: string;
}

/** Chrome extension link (EngineEvent::Extension without the type and time). */
export interface ExtensionStatus {
  paired: boolean;
  connected: boolean;
  lastSeenMs: number;
  /** Version the extension reported. */
  version: string;
  /** Version of the extension files in the stable folder. */
  diskVersion: string;
  /** This app's version. */
  appVersion: string;
  /** Last time the extension said anything (ms). 0 = not since the app started. */
  heartbeatMs: number;
  /** "ok", "reloading" (the app asked it to reload) or "manual" (load it from the stable folder once). */
  link: "ok" | "reloading" | "manual";
  /** Set for 30 minutes after the extension came back with a newer version. */
  updatedTo: string;
  updatedAt: number;
  pages: PageStatus[];
  pagesTs: number;
}

/** Answer of "Test connection". */
export interface ExtTest {
  ok: boolean;
  latencyMs?: number;
  extVersion?: string;
  error?: string;
}

/** Mirrors engine/src/startup.rs plus what the app adds. */
export interface StartupView {
  openChrome: boolean;
  pages: { pumpFunHome: boolean; dexscreenerHeld: boolean };
  closeTabOnClose: boolean;
  keepAwake: boolean;
  /** Close tabs the extension opened once nothing uses them. */
  closeIdleTabs: boolean;
  xTabIdleMin: number;
  pageIdleMin: number;
  autostart: boolean;
  chromeFound: boolean;
  extensionId: string;
  /** The stable folder to load in Chrome (in the app data, it never moves). */
  extensionFolder: string;
  /** Version of the files in that folder. */
  extensionVersion: string;
  /** The copy inside the install folder. Do not load this one. */
  extensionBundledFolder: string;
}

/** Mirrors engine/src/learning.rs */
export interface JournalRow {
  id: number;
  ts: number;
  positionId: number;
  lane: string;
  tradeNo: number;
  symbol: string;
  mint: string;
  pnlSol: number;
  pnlPct: number;
  feesSol: number;
  grossSol: number;
  holdSeconds: number;
  exitReason: string;
  score: number;
  buyers: number;
  ratio: number;
  curveSol: number;
  ageSeconds: number;
  peakPct: number;
  exitPct: number;
  fillSeconds: number;
  observations: string[];
  sourceUrl: string;
  headline: string;
}

export interface ChangeRow {
  id: number;
  ts: number;
  lane?: string;
  key: string;
  label: string;
  before: number;
  after: number;
  status: "shadow" | "applied" | "rejected" | "undone" | "awaiting-approval";
  why: string;
  evidence: string[];
  result: string;
  startMs: number;
  mainStart: number;
  target: number;
  doneMs: number;
}

export interface ArmStat {
  trades: number;
  netSol: number;
  wins: number;
  profitFactor: number | null;
}

export interface NoteRow {
  id: number;
  ts: number;
  kind: string;
  text: string;
  sourceUrl: string;
}

export interface LearningSnapshot {
  ts: number;
  enabled: boolean;
  liveMode: boolean;
  demo: boolean;
  closedTrades: number;
  reviewEvery: number;
  nextReviewIn: number;
  journal: JournalRow[];
  changes: ChangeRow[];
  shadow: ChangeRow | null;
  shadowProgress: { mainDone: number; target: number; shadow: ArmStat; main: ArmStat } | null;
  lastReview: { ts: number; tradesReviewed: number; result: { tradesReviewed: number; findings: { text: string }[]; exitLines: string[]; proposal: { label: string; before: number; after: number; why: string; evidence: string[] } | null; notes: string[] } } | null;
  efficiency: {
    fills: number;
    avgPickToFillS: number;
    failedBuys: number;
    failedTxCostSol: number;
    feesSol: number;
    grossProfitSol: number;
    feeSharePct: number | null;
    missed: number;
    notes: NoteRow[];
  };
  lanes?: LaneLearning[];
  crossLane?: NoteRow[];
  rules?: RulesView;
  memoryUrl?: string;
}

export interface GateStat { lane: string; gate: string; label: string; n: number; missedWinners: number; dodgedLosers: number; unknown: number; meanSimPct: number }
export interface TunedValue { key: string; label: string; kind: string; default: number; value: number; lo: number; hi: number; reason: string; evidence: string[]; changeId: number }
export interface LaneLearning {
  lane: string; closed: number; wins: number; netSol: number; reviewEvery: number; nextReviewIn: number; reviews: number;
  lastReview: { ts: number; tradesReviewed: number; result: { findings: { text: string }[]; notes: string[] } } | null;
  tuned: TunedValue[]; test: ChangeRow | null; testProgress: { mainDone: number; target: number; shadow: ArmStat; main: ArmStat } | null;
  gates: GateStat[]; watching: number;
}
export type RuleDirective = { type: "lane"; lane: string; on: boolean } | { type: "never"; field: string; over: boolean; value: number };
export interface RulesRead { hash: string; readMs: number; directives: RuleDirective[]; refused: { line: string; why: string }[]; ignored: string[]; ignoredCount: number }
export interface RulesView { vaultConnected: boolean; pending: RulesRead | null; applied: RulesRead | null; message: string }

export interface SourceLinks {
  website: string;
  twitter: string;
  telegram: string;
}

export interface KeyStatus {
  saved: boolean;
  hint: string;
  storage: string;
  envOverride: boolean;
  /** True in a plain browser tab: key storage only works in the desktop app. */
  unavailable?: boolean;
}

export interface ConnTest {
  ok: boolean;
  latencyMs: number | null;
  message: string;
}

export interface BuildInfo {
  version: string;
  sha: string;
  shortSha: string;
  branch: string;
  builtAt: number;
  builtAtText: string;
}

export interface UpdateCheck {
  verdict: "up-to-date" | "update-available" | "unknown";
  message: string;
  current: BuildInfo;
  latest: { sha: string; shortSha: string; url: string; kind: string; title: string; createdAt: string; createdUnix: number } | null;
  steps: string[];
  demo?: boolean;
}

export interface KillItem {
  symbol: string;
  lane: string;
  status: string;
}

export interface KillState {
  ts: number;
  killed: boolean;
  killedAtMs: number;
  closing: number;
  closed: number;
  items: KillItem[];
  text: string;
}

export interface ExitMark {
  ts: number;
  price: number;
  reason: string;
}

/** Mirrors engine/src/events.rs PositionView */
export interface PositionView {
  id: number;
  lane: string;
  mint: string;
  symbol: string;
  state: "OPEN" | "SELLING" | "CLOSED";
  entryTs: number;
  entryPrice: number;
  currentPrice: number;
  sizeSol: number;
  tokensRemaining: number;
  pnlSol: number;
  pnlPct: number;
  pricePct: number;
  holdSeconds: number;
  nextAction: string;
  softStop: number;
  hardStop: number;
  takeProfits: number[];
  tranchesDone: number;
  exits: ExitMark[];
  exitReason: string;
  ticks: [number, number][];
  replay: boolean;
}

export interface FeeBreakdown {
  pumpFun: number;
  creator: number;
  pumpPortal: number;
  tx: number;
  priority: number;
  jito: number;
}

export interface LaneStats {
  lane: string;
  /** The equity line did not change since the last event: keep the one you have. */
  equitySame?: boolean;
  trades: number;
  wins: number;
  losses: number;
  winRatePct: number;
  avgWinSol: number;
  avgLossSol: number;
  profitFactor: number | null;
  maxDrawdownSol: number;
  totalPnlSol: number;
  bestSol: number;
  worstSol: number;
  tradesPerDay: number;
  equity: [number, number][];
  feesToday: FeeBreakdown;
  feesAll: FeeBreakdown;
  rentLockedSol: number;
  feePerTrade: number;
  pnlToday: number;
  tradesToday: number;
  buysToday: number;
  sellsToday: number;
  failedBuys: number;
  open: number;
  halted: string | null;
  paused: boolean;
}

export interface StatsState {
  /** Bankroll plus the realized and open P/L of every paper lane (the shadow test lane left out), minus rent locked. */
  balanceSol: number;
  /** Totals across every paper lane except the shadow test lane. Missing from an older engine: the app falls back to the first lane. */
  totalPnlTodaySol?: number;
  totalPnlSol?: number;
  tradesTodayAll?: number;
  openAll?: number;
  buysTodayAll?: number;
  sellsTodayAll?: number;
  unrealizedSol?: number;
  bankrollSol: number;
  solUsd: number;
  replay: boolean;
  lanes: LaneStats[];
}

export type RiskVerdict = "LOW_SIGNAL" | "ELEVATED" | "HIGH";

export interface Evidence {
  label: string;
  url: string;
}

export type WatchStatus = "checking" | "blocked" | "observing" | "scored" | "picked";

export interface WatchRow {
  mint: string;
  /** Coin's own website, X and Telegram from its metadata (empty until known). */
  links?: SourceLinks;
  symbol: string;
  name: string;
  ts: number;
  status: WatchStatus;
  /** Plain-language reason or detail for the current status. */
  reason: string;
  code: string;
  verdict: RiskVerdict | null;
  score: number | null;
  evidence: Evidence[];
}

export interface ShieldSummary {
  checked: number;
  blocked: number;
  passed: number;
  byReason: { reason: string; count: number }[];
}

export interface LatestVerdict {
  mint: string;
  symbol: string;
  stage: string;
  outcome: "pass" | "block";
  reason: string;
  verdict: RiskVerdict;
  evidence: Evidence[];
  ts: number;
}

export interface AgentState {
  color: StatusColor;
  line: string;
}

export interface ActivityItem {
  ts: number;
  agent: AgentId;
  text: string;
  mint: string | null;
  /** Where to read about it (a coin's website, X or Telegram; later an X post or thesis link). */
  sourceUrl?: string | null;
}

export interface Pulse {
  id: number;
  from: AgentId;
  to: AgentId;
  text: string;
}

export type Config = typeof import("../../config.json");

export interface UpdaterInfo {
  available: boolean;
  version: string;
  notes: string;
}

export interface VaultSettings {
  path: string;
  trades: boolean;
  coins: boolean;
  days: boolean;
  lessons: boolean;
  situations: boolean;
}

export interface VaultStatus {
  settings: VaultSettings;
  folderExists: boolean;
  looksLikeObsidian: boolean;
  notesFolder: string;
  lastError: string;
}

export interface VaultTest {
  ok: boolean;
  message: string;
}

export interface BackfillResult {
  trades: number;
  days: number;
  coins: number;
  lessons: number;
  situations: number;
  keptYours: number;
}

export interface NotifyEvents {
  buy: boolean;
  sell: boolean;
  dailySummary: boolean;
  learningChange: boolean;
  killSwitch: boolean;
  lossLimit: boolean;
  health: boolean;
  updateInstalled: boolean;
}

export type ConnName = "discord" | "webhook";

/** What a connector card may know. Secrets never come back: only masked hints. */
export interface ConnStatus {
  conn: ConnName;
  configured: boolean;
  hints: Record<string, string>;
  events: NotifyEvents;
  lastError: string;
  lastOkMs: number;
}

// ------------------------------------------------------------------ Strategy Lab (SPEC 6d)

export type BoardVerdict = "promising" | "losing" | "unclear" | "not-enough";

export interface Board {
  trades: number;
  wins: number;
  winRatePct: number;
  netPnlSol: number;
  avgPnlSol: number;
  meanRetPct: number;
  ciLowPct: number | null;
  ciHighPct: number | null;
  profitFactor: number | null;
  maxDrawdownSol: number;
  verdict: BoardVerdict;
  verdictText: string;
}

export interface LabLane {
  lane: string;
  name: string;
  delayMs: number;
  board: Board;
  slowDelayMs: number;
  slow: Board;
  coins: number;
  rejected: number;
  skippedGap: number;
  skippedOther: number;
  failedBuys: number;
  costRejected?: number;
  nearGradSkips?: number;
  driftSignals: number;
  drift1sPct: number;
  drift25sPct: number;
  holdoutOk: boolean;
  holdoutNote: string;
  /** The fast fill again at PumpPortal's 0.5% Local rate. */
  cheap?: Board | null;
  vsControl?: VsControl | null;
}

/** A lane minus the random-entry control over the same hours. */
export interface VsControl {
  diffPct: number;
  laneTrades: number;
  controlTrades: number;
}

export interface ScoreCheck {
  coins: number;
  silentCoins: number;
  medianTrades: number;
  medianWallets: number;
  meanScore: number;
  p90Score: number;
  maxScore: number;
  minScore: number;
  reachBarPct: number;
  parts: number[];
  partNames: string[];
  blockers: { label: string; count: number }[];
  coinsWith5Buyers: number;
}

export interface ExitRow {
  label: string;
  trades: number;
  winRatePct: number;
  meanRetPct: number;
  expectancySol: number;
  totalPnlSol: number;
  ciLowPct: number | null;
  ciHighPct: number | null;
  bigWinners: number;
  tailCapturePct: number | null;
}

export interface ExitCompare {
  lane: string;
  name: string;
  rows: ExitRow[];
  note: string;
}

export interface SignalTally {
  n: number;
  missedWinners: number;
  dodgedLosers: number;
  unknown: number;
  meanPct: number;
}

export interface SignalStat {
  signal: string;
  name: string;
  measured: number;
  flagged: SignalTally;
  blocked: SignalTally;
  verdict: string;
}

/** The scam checks report card: per signal, the coins it flagged or blocked and how they did over the next 15 minutes. */
export interface SignalCard {
  builtMs: number;
  windowMins: number;
  minJudged: number;
  coins: number;
  rows: SignalStat[];
  all: SignalTally;
  note: string;
}

export interface LabView {
  running: boolean;
  cancelled: boolean;
  startedMs: number;
  finishedMs: number;
  progressPct: number;
  stage: string;
  error: string;
  daysAsked: number;
  range: string;
  files: number;
  launches: number;
  coinsWithTrades: number;
  /** Coins seen and trades decoded per recorded day (coverage). */
  days?: { day: string; launches: number; coins: number; trades: number }[];
  gaps: number;
  minTrades: number;
  buyFailPct: number;
  sellFailPct: number;
  lanes: LabLane[];
  scoreCheck: ScoreCheck | null;
  exitCompare?: ExitCompare | null;
  exitSweep?: SweepResult | null;
  signalCard?: SignalCard | null;
  limits: string;
}

/** Mirrors engine/src/config.rs ResolvedOpts: what a strategy lane runs with (SPEC 6e). */
export interface LaneOpts {
  requireStructure: boolean;
  recheck: boolean;
  /** none | setuh | tjr */
  preset: string;
}

/** Mirrors engine/src/market_mode.rs MarketView: the market conditions risk dial and the active metas (SPEC 6e). */
export interface MarketFactor {
  name: string;
  points: number;
  text: string;
}

export interface MetaCoin {
  mint: string;
  symbol: string;
  mcapSol: number;
  runnerPct: number;
  isRunner: boolean;
  gaining: boolean;
}

export interface Meta {
  theme: string;
  label: string;
  active: boolean;
  coins: MetaCoin[];
  runnerMint: string;
  runnerSymbol: string;
  runnerMcapSol: number;
  runnerDropPct: number;
  volumeSol: number;
  firstMs: number;
  lastMs: number;
  /** x (a shared X post, community or account) or words (name, ticker and description). */
  source: string;
}

export interface MarketView {
  ts: number;
  enabled: boolean;
  mode: "hot" | "normal" | "cold";
  sinceMs: number;
  updatedMs: number;
  points: number;
  factors: MarketFactor[];
  sizeMult: number;
  openMult: number;
  pausedLanes: string[];
  solUsd: number;
  metas: Meta[];
  demo: boolean;
}

export interface LaneLive {
  opts?: LaneOpts | null;
  lane: string;
  name: string;
  on: boolean;
  paused: string;
  open: number;
  board: Board;
  driftSignals: number;
  drift1sPct: number;
  drift25sPct: number;
  switchable: boolean;
  vsControl?: VsControl | null;
}

export interface ModeWeight { mode: string; weight: number; status: string; reason: string; trades: number }

export interface AllocRow {
  lane: string;
  name: string;
  weight: number;
  sizeSol: number;
  maxOpen: number;
  status: string;
  reason: string;
  trades: number;
  ciLowPct: number | null;
  ciHighPct: number | null;
  byMode: ModeWeight[];
  sharedWith: string[];
}

export interface Champion {
  lane: string;
  name: string;
  proven: boolean;
  trades: number;
  winRatePct: number;
  netPnlSol: number;
  meanRetPct: number;
  ciLowPct: number | null;
  ciHighPct: number | null;
  profitFactor: number | null;
  weight: number;
  text: string;
}

/** The Strategy allocator: the best strategy right now and a weight for every lane (paper only). */
export interface AllocView {
  enabled: boolean;
  floorPct: number;
  minTrades: number;
  halfLifeTrades?: number;
  mode: string;
  champion: Champion | null;
  rows: AllocRow[];
  demo?: boolean;
}

export interface LanesView {
  ts: number;
  minTrades: number;
  lanes: LaneLive[];
  allocator?: AllocView;
  variantsTried?: number;
  variantsNote?: string;
}

// ---- SPEC 6g: launch metadata boost, deployer reputation, block-0 fee impact, post-grad-boost, exit sweep

export interface LaunchBoostView {
  enabled: boolean;
  maxPoints: number;
  coins: number;
  telegramPct: number;
  meanSocials: number;
  overMcapPct: number;
  meanBoost: number;
  serialSkips: number;
  creatorBlocks: number;
  note: string;
}

export interface DeployerRow {
  creator: string;
  launches: number;
  bonds: number;
  lifetimeRatePct: number;
  recentLaunches: number;
  recentRatePct: number;
  tier: string;
}

export interface DeployerView {
  enabled: boolean;
  building: boolean;
  historyDays: number;
  daysNeeded: number;
  creators: number;
  launches: number;
  bonds: number;
  proven: number;
  good: number;
  blocked: number;
  rows: DeployerRow[];
  gradRate24hPct: number | null;
  note: string;
}

export interface Block0Period {
  label: string;
  days: number;
  coins: number;
  measured: number;
  bundledPct: number | null;
  meanBlock0SupplyPct: number | null;
  medianFirstBuyOffsetSlots: number | null;
  graduationPct: number | null;
}

export interface Block0Day {
  day: string;
  coins: number;
  bundledPct: number | null;
  graduationPct: number | null;
  afterFee: boolean;
}

export interface Block0View {
  enabled: boolean;
  feeStartDate: string;
  started: boolean;
  before: Block0Period;
  after: Block0Period;
  days: Block0Day[];
  note: string;
}

export interface BoostView {
  enabled: boolean;
  detecting: boolean;
  status: string;
  watched: number;
  coinsWithBoost: number;
  needs: number;
  open: number;
  board: { trades: number; winRatePct: number; netPnlSol: number; meanRetPct: number; verdictText: string };
  note: string;
}

export interface InsightsView {
  ts: number;
  launchBoost: LaunchBoostView;
  deployers: DeployerView;
  block0: Block0View;
  boost: BoostView;
  demo?: boolean;
}

export interface SweepRow {
  trailPct: number;
  hardPct: number;
  timeMin: number;
  trades: number;
  winRatePct: number;
  meanRetPct: number;
  expectancySol: number;
  diffPct: number;
  pRaw: number;
  pHolm: number;
  holdoutDiffPct: number;
  survives: boolean;
}

export interface SweepResult {
  lane: string;
  name: string;
  trades: number;
  tests: number;
  alpha: number;
  baseline: { trailPct: number; hardPct: number; timeMin: number };
  baselineMeanRetPct: number;
  baselineExpectancySol: number;
  rows: SweepRow[];
  survivors: number;
  suggested: SweepRow | null;
  status: string;
  note: string;
  builtMs: number;
}

// ---------------------------------------------------------------- learning mode (paper curriculum)

export interface CurriculumFeature { label: string; up: boolean; text: string; strength: number }
export interface CurriculumChange { id: number; ts: number; kind: string; before: number; after: number; why: string; status: string }
export interface CurriculumDay { day: string; learning: number; main: number }
export interface CurriculumRefit { ts: number; rows: number; train: number; holdout: number; auc: number | null; baseWinPct: number; holdoutMeanPct: number; gainNowPct: number | null; gainNowLowPct: number | null; gainNextPct: number | null; gainNextLowPct: number | null; decision: string; text: string }
export interface CurriculumSettings { startStrictness: number; refitEvery: number; looseFactor: number; capPerHour: number; looseBounds: string; explorerSizeSol: number }

/** The "Learning stage" card (paper only). */
export interface CurriculumView {
  ts: number;
  enabled: boolean;
  active: boolean;
  strictness: number;
  startStrictness: number;
  tradesCollected: number;
  tradesToday: number;
  capPerHour: number;
  lastHour: number;
  explorerPnlSol: number;
  explorerWinPct: number;
  modelN: number;
  auc: number | null;
  filterOn: boolean;
  refits: number;
  nextRefitIn: number;
  top: CurriculumFeature[];
  nextStep: string;
  lastRefit: CurriculumRefit | null;
  perDay: CurriculumDay[];
  changes: CurriculumChange[];
  settings: CurriculumSettings;
  demo: boolean;
}

export interface ResourceUse { ramMb: number; dbMb: number; eventsPerSec: number; sentPerSec: number; coinsTracked: number; tradesStored: number; lifeCoins: number; heliusCredits?: number; heliusBudget?: number; line: string }

/** Helius use today, counted on this computer (an estimate; the Helius dashboard has the real number). */
export interface HeliusUsage {
  estimate: boolean; totalCredits: number; rpcCredits: number; rpcCalls: number; streamMb: number; streamCredits: number; connections: number;
  budget: number; level: number; levelText: string; freePerDay: number;
  top: { method: string; calls: number; credits: number }[];
  /** Live data today since the app started: the busiest coins, the liveness clock and the rest. */
  coins?: { mint: string; mb: number; credits: number }[];
  slotMb?: number; otherMb?: number;
  /** Reads of quiet held coins that were checked, and how many found a change the live feed had missed. */
  quietReads?: number; missedReads?: number;
}

/** Strategy Lab, "Same trade, different exits" (paper only). Mirrors engine/src/twins.rs. */
export interface TwinLine {
  /** A lane name, or "all" for every lane together. */
  lane: string;
  variant: string;
  label: string;
  trades: number;
  winRatePct: number;
  avgPnlSol: number;
  meanRetPct: number;
  ciLowPct: number | null;
  ciHighPct: number | null;
  cutShort: number;
  /** This exit minus the lane's own exit on the same trades, percent of trade size: all, only finished, only cut short. */
  pairs?: number; diffPct?: number | null; diffLowPct?: number | null; diffHighPct?: number | null;
  fullPairs?: number; fullDiffPct?: number | null; cutPairs?: number; cutDiffPct?: number | null;
  best: boolean;
  clearlyBetter: boolean;
}

export interface TwinTable {
  lines: TwinLine[];
  minTrades: number;
  note: string;
}

/** Mirrors engine/src/stocks/view.rs: the stock venue (paper only). */
export interface StockLane { id: string; name: string; evidence: string; enabled: boolean; swing: boolean; trades: number; wins: number; open: number; pnl: number; pnlToday: number; avgRet: number | null; ciLow: number | null; ciHigh: number | null; verdict: string; /** Whether the lane runs in extended hours. */ extNote?: string; /** Live paper result per trade. */ score?: StockScore }
/** Yardsticks on the same days: random entries, and buy at 9:30 and sell before the close. Basis points after costs. */
export interface StockCompareSide { days: number; controlBps: number | null; holdBps: number | null }
export interface StockScore { trades: number; netBps: number | null; /** Net result at 0.5, 2 and 4 basis points of slippage per side. */ atSlip: number[] | null; slipTrades: number }
export interface StockPosition { id: number; lane: string; symbol: string; shares: number; entryPx: number; lastPx: number; stop: number; target: number | null; pnl: number; entryMs: number; swing: boolean; /** Last one minute bars: [start ms, open, high, low, close]. */ bars?: number[][] }
export interface StockWatch { symbol: string; price: number; spreadBps: number; rvol: number | null; gapPct: number | null; vwap: number | null; vwapDistPct: number | null; rsi2: number | null; ema9: number | null; ema20: number | null; atrPct: number | null; or5High: number | null; or5Low: number | null; dayHigh: number | null; inPlay: boolean; stale: boolean; gapper: boolean }
export interface StockNews { id: string; ts: number; source: string; headline: string; url: string; symbols: string[]; score: number; class: string; flags: string[]; ret5: number | null; ret15: number | null; ret60: number | null }
export interface StockTwin { lane: string; exit: string; trades: number; avgRet: number }
export interface StockClosed { lane: string; symbol: string; shares: number; entryMs: number; exitMs: number; entryPx: number; exitPx: number; fees: number; pnl: number; ret: number; reason: string }
export interface StocksView {
  ts: number; enabled: boolean; cryptoEnabled: boolean; money: string; realLocked: string; keysSaved: boolean; emailSaved: boolean; finnhubSaved: boolean;
  connected: boolean; status: string; session: string; /** The current pre-market or after hours session is being traded. */ extendedActive?: boolean; /** Extended hours trading is on for at least one session. */ extendedOn?: boolean; extendedMinutesLeft?: number | null; minutesToClose: number | null; nextOpenMs: number | null; symbols: number; cap: number;
  cash: number; unsettled: number; equity: number; startCash: number; unrealized: number; pnlToday: number; pnlTotal: number;
  tradesToday: number; tradesTotal: number; openCount: number; paperUnlimited: boolean; account: string; halted: boolean; killed: boolean; reviewed: number; reviewTarget: number;
  lanes: StockLane[]; positions: StockPosition[]; watch: StockWatch[]; news: StockNews[]; twins: StockTwin[]; recent: StockClosed[];
  /** Short summary of the pattern memory and Time Travel for the agent graph. */
  mem?: { patternLine: string; voteActive: boolean; memoryReady: boolean; ttLine: string; ttRunning: boolean };
  compare?: { live: StockCompareSide; replay: StockCompareSide };
}
export interface StockKeys { alpacaSaved: boolean; alpacaHint: string; finnhubSaved: boolean; finnhubHint: string; secEmail: string }
export interface StockConnTest { ok: boolean; message: string; equity: number; buyingPower: number; marketOpen: boolean }
