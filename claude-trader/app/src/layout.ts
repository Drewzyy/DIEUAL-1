// Dashboard layout: which widgets show, in what order, how wide. Pure functions, no React, so they can be tested.
// The top bar and the kill switch are NOT widgets: they are not in this list, so they can never be moved or hidden.

export type Span = "half" | "full";
export type Market = "crypto" | "stocks";
/** The grid has 12 columns: half is 6, full is 12. Height is in rows of ROW_PX; no height means "as tall as the content". */
export const COLS = 12;
export const ROW_PX = 60;
export const ROW_GAP = 16;
export interface WidgetDef {
  id: string; label: string; span: Span;
  /** Which market the widget is about. Shared widgets (the Markets box, the settings summary) have none. */
  market?: Market;
  minW?: number; maxW?: number; minH?: number; maxH?: number;
  /** Height in rows to start from when the user first makes an automatic height fixed. */
  defH?: number;
}
export interface Entry { id: string; span: Span; hidden: boolean; /** Width in columns, 1 to 12. Missing: from span. */ w?: number; /** Height in rows. Missing: automatic. */ h?: number }
export interface Layout { v: 1; items: Entry[] }

/** Default order and width. A widget added in a later version is placed after the one that precedes it here.
 *  Crypto and stocks versions sit next to each other so a new user sees them in pairs. */
export const WIDGETS: WidgetDef[] = [
  { id: "graph", label: "Agent graph", span: "full", minW: 6, minH: 6, defH: 9 },
  { id: "stocksbar", label: "Markets and Stocks", span: "full", minW: 4 },
  { id: "feed", label: "Crypto: activity feed", span: "full", market: "crypto" },
  { id: "stocksnews", label: "Stocks: news", span: "full", market: "stocks" },
  { id: "funnel", label: "Crypto: why no trades?", span: "full", market: "crypto" },
  { id: "xcommunity", label: "X community", span: "half" },
  { id: "thesis", label: "Thesis Finder", span: "half" },
  { id: "followed", label: "From accounts you follow", span: "full" },
  { id: "watchlist", label: "Crypto: watchlist", span: "full", market: "crypto" },
  { id: "stockswatch", label: "Stocks: watchlist", span: "full", market: "stocks" },
  { id: "positions", label: "Crypto: open positions", span: "half", market: "crypto" },
  { id: "stockspos", label: "Stocks: open positions", span: "half", market: "stocks" },
  { id: "recenttrades", label: "Crypto: recent trades", span: "half", market: "crypto" },
  { id: "stockstrades", label: "Stocks: recent trades", span: "half", market: "stocks" },
  { id: "performance", label: "Crypto: P/L and equity", span: "half", market: "crypto" },
  { id: "stockspnl", label: "Stocks: P/L and equity", span: "half", market: "stocks" },
  { id: "chart", label: "Crypto: position chart", span: "full", market: "crypto", minW: 4, minH: 5, defH: 8 },
  { id: "stockschart", label: "Stocks: position chart", span: "full", market: "stocks", minW: 4, minH: 5, defH: 8 },
  { id: "learningstage", label: "Crypto: learning stage", span: "full", market: "crypto" },
  { id: "stockslearning", label: "Stocks: learning stage", span: "full", market: "stocks" },
  { id: "learning", label: "Crypto: what it learned", span: "full", market: "crypto" },
  { id: "champion", label: "Crypto: best strategy right now", span: "full", market: "crypto" },
  { id: "stockslanes", label: "Stocks: strategies", span: "full", market: "stocks" },
  { id: "stockstimetravel", label: "Stocks: Time Travel", span: "half", market: "stocks" },
  { id: "stockspatterns", label: "Stocks: Pattern memory", span: "half", market: "stocks" },
  { id: "lab", label: "Crypto: Strategy Lab", span: "full", market: "crypto" },
  { id: "shield", label: "Crypto: Scam Shield", span: "half", market: "crypto" },
  { id: "fees", label: "Crypto: fees paid", span: "half", market: "crypto" },
  { id: "settings", label: "Settings summary", span: "full" },
];

const DEF_LIMITS = { minW: 3, maxW: COLS, minH: 3, maxH: 24 };
export const limitsOf = (d: WidgetDef | undefined) => ({
  minW: d?.minW ?? DEF_LIMITS.minW, maxW: d?.maxW ?? DEF_LIMITS.maxW, minH: d?.minH ?? DEF_LIMITS.minH, maxH: d?.maxH ?? DEF_LIMITS.maxH,
});
const clampInt = (n: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, Math.round(n)));
/** Width in columns of an entry. */
export const widthOf = (e: Entry): number => e.w ?? (e.span === "full" ? COLS : COLS / 2);
/** Pixel height of a fixed-height widget, or null for automatic. */
export const heightPx = (e: Entry): number | null => (e.h ? e.h * ROW_PX + (e.h - 1) * ROW_GAP : null);

/** Ids that can never be hidden. Empty today: the kill switch and top bar are outside the widget list altogether. */
export const NEVER_HIDDEN: string[] = [];

export const defaultLayout = (defs: WidgetDef[] = WIDGETS): Layout => ({ v: 1, items: defs.map((d) => ({ id: d.id, span: d.span, hidden: false })) });

const isSpan = (x: unknown): x is Span => x === "half" || x === "full";

/** Saved layout plus the current widget list. Unknown ids are dropped, repeats ignored, bad values fixed,
 *  and widgets the saved layout has not seen are inserted after their default predecessor. Never throws. */
export function mergeLayout(saved: unknown, defs: WidgetDef[] = WIDGETS): Layout {
  const known = new Map(defs.map((d) => [d.id, d]));
  const items: Entry[] = [];
  const seen = new Set<string>();
  const list = saved && typeof saved === "object" && Array.isArray((saved as { items?: unknown }).items) ? ((saved as { items: unknown[] }).items) : [];
  for (const raw of list) {
    if (!raw || typeof raw !== "object") continue;
    const r = raw as Record<string, unknown>;
    const def = typeof r.id === "string" ? known.get(r.id) : undefined;
    if (!def || seen.has(def.id)) continue;
    seen.add(def.id);
    const lim = limitsOf(def);
    const e: Entry = { id: def.id, span: isSpan(r.span) ? r.span : def.span, hidden: r.hidden === true && !NEVER_HIDDEN.includes(def.id) };
    if (typeof r.w === "number" && Number.isFinite(r.w)) { e.w = clampInt(r.w, lim.minW, lim.maxW); e.span = e.w >= COLS ? "full" : "half"; }
    if (typeof r.h === "number" && Number.isFinite(r.h) && r.h > 0) e.h = clampInt(r.h, lim.minH, lim.maxH);
    items.push(e);
  }
  defs.forEach((d, i) => {
    if (seen.has(d.id)) return;
    const entry: Entry = { id: d.id, span: d.span, hidden: false };
    let at = 0;
    for (let j = i - 1; j >= 0; j--) {
      const k = items.findIndex((e) => e.id === defs[j].id);
      if (k >= 0) { at = k + 1; break; }
    }
    items.splice(at, 0, entry);
    seen.add(d.id);
  });
  return { v: 1, items };
}

export function parseLayout(text: string | null | undefined, defs: WidgetDef[] = WIDGETS): Layout {
  if (!text) return defaultLayout(defs);
  try { return mergeLayout(JSON.parse(text), defs); } catch { return defaultLayout(defs); }
}

const patch = (l: Layout, id: string, f: (e: Entry) => Entry): Layout => ({ v: 1, items: l.items.map((e) => (e.id === id ? f(e) : e)) });

export const setSpan = (l: Layout, id: string, span: Span): Layout => patch(l, id, (e) => ({ id: e.id, span, hidden: e.hidden, ...(e.h ? { h: e.h } : {}) }));

/** Set width (columns) and/or height (rows; 0 or null means automatic), kept inside the widget's own limits. */
export function setSize(l: Layout, id: string, size: { w?: number; h?: number | null }, defs: WidgetDef[] = WIDGETS): Layout {
  const lim = limitsOf(defs.find((d) => d.id === id));
  return patch(l, id, (e) => {
    const n: Entry = { ...e };
    if (size.w !== undefined) { n.w = clampInt(size.w, lim.minW, lim.maxW); n.span = n.w >= COLS ? "full" : "half"; }
    if (size.h !== undefined) { if (!size.h) delete n.h; else n.h = clampInt(size.h, lim.minH, lim.maxH); }
    return n.w === e.w && n.h === e.h && n.span === e.span ? e : n;
  });
}

/** One step wider or narrower, shorter or taller. Automatic height starts from the widget's default rows. */
export function stepSize(l: Layout, id: string, axis: "w" | "h", dir: -1 | 1, defs: WidgetDef[] = WIDGETS): Layout {
  const e = l.items.find((x) => x.id === id);
  if (!e) return l;
  if (axis === "w") return setSize(l, id, { w: widthOf(e) + dir }, defs);
  const base = e.h ?? defs.find((d) => d.id === id)?.defH ?? 8;
  return setSize(l, id, { h: e.h ? e.h + dir : base }, defs);
}

export const sizeText = (e: Entry): string => `${widthOf(e)} of ${COLS} columns, ${e.h ? `${e.h} rows` : "automatic height"}`;

export interface ArrangeCtx { stocksOn: boolean; stocksClosed: boolean; takeOver: boolean; /** Pre-market or after hours with extended hours on: stock widgets stay bright, slightly muted. */ stocksExtended?: boolean }
export interface Shown extends Entry { dim: boolean; /** An extended hours session: bright but slightly muted, with a badge. */ muted?: boolean }

/** What to draw, worked out at render time from the saved layout. The saved layout is never changed by this.
 *  Stocks off: stock widgets are left out (and returned so the picker can offer them).
 *  Stocks closed and takeover on: stock widgets move after the others, keeping their saved order; open again: the saved order.
 *  Stocks closed: stock widgets are dimmed either way. `stocksClosed` means fully closed: an extended hours session that is being traded is not closed. `editing` shows the true saved order. */
export function arrange(l: Layout, ctx: ArrangeCtx, editing = false, defs: WidgetDef[] = WIDGETS): { shown: Shown[]; offered: Entry[] } {
  const market = new Map(defs.map((d) => [d.id, d.market]));
  const isStock = (e: Entry) => market.get(e.id) === "stocks";
  const vis = l.items.filter((e) => !e.hidden);
  const offered = ctx.stocksOn ? [] : l.items.filter(isStock);
  const list = ctx.stocksOn ? vis : vis.filter((e) => !isStock(e));
  const moved = !editing && ctx.stocksOn && ctx.stocksClosed && ctx.takeOver ? [...list.filter((e) => !isStock(e)), ...list.filter(isStock)] : list;
  return { shown: moved.map((e) => ({ ...e, dim: ctx.stocksOn && ctx.stocksClosed && isStock(e), muted: ctx.stocksOn && !ctx.stocksClosed && ctx.stocksExtended === true && isStock(e) })), offered };
}


export const setHidden = (l: Layout, id: string, hidden: boolean): Layout =>
  NEVER_HIDDEN.includes(id) ? l : patch(l, id, (e) => ({ ...e, hidden }));

/** Move one step up (-1) or down (+1), skipping hidden widgets. Unchanged at the ends. */
export function moveBy(l: Layout, id: string, dir: -1 | 1): Layout {
  const from = l.items.findIndex((e) => e.id === id);
  if (from < 0) return l;
  let to = from + dir;
  while (to >= 0 && to < l.items.length && l.items[to].hidden) to += dir;
  if (to < 0 || to >= l.items.length) return l;
  const items = l.items.slice();
  [items[from], items[to]] = [items[to], items[from]];
  return { v: 1, items };
}

/** Drag and drop: the dragged widget takes the place of the one it is dropped on. */
export function moveTo(l: Layout, id: string, targetId: string): Layout {
  const from = l.items.findIndex((e) => e.id === id);
  const to = l.items.findIndex((e) => e.id === targetId);
  if (from < 0 || to < 0 || from === to) return l;
  const items = l.items.slice();
  const [e] = items.splice(from, 1);
  items.splice(to, 0, e);
  return { v: 1, items };
}

export const resetLayout = (defs: WidgetDef[] = WIDGETS): Layout => defaultLayout(defs);
export const visible = (l: Layout) => l.items.filter((e) => !e.hidden);
export const hiddenItems = (l: Layout) => l.items.filter((e) => e.hidden);
export const sameLayout = (a: Layout, b: Layout) => JSON.stringify(a) === JSON.stringify(b);
