// Dashboard layout: which widgets show, in what order, how wide. Pure functions, no React, so they can be tested.
// The top bar and the kill switch are NOT widgets: they are not in this list, so they can never be moved or hidden.

export type Span = "half" | "full";
export interface WidgetDef { id: string; label: string; span: Span }
export interface Entry { id: string; span: Span; hidden: boolean }
export interface Layout { v: 1; items: Entry[] }

/** Default order and width. A widget added in a later version is placed after the one that precedes it here. */
export const WIDGETS: WidgetDef[] = [
  { id: "graph", label: "Agent graph", span: "full" },
  { id: "feed", label: "Activity feed", span: "full" },
  { id: "funnel", label: "Why no trades?", span: "full" },
  { id: "stocksbar", label: "Markets and Stocks", span: "full" },
  { id: "xcommunity", label: "X community", span: "half" },
  { id: "thesis", label: "Thesis Finder", span: "half" },
  { id: "followed", label: "From accounts you follow", span: "full" },
  { id: "watchlist", label: "Watchlist", span: "full" },
  { id: "positions", label: "Open positions", span: "half" },
  { id: "shield", label: "Scam Shield", span: "half" },
  { id: "chart", label: "Position chart", span: "full" },
  { id: "learningstage", label: "Learning stage", span: "full" },
  { id: "learning", label: "What it learned", span: "full" },
  { id: "champion", label: "Best strategy right now", span: "full" },
  { id: "lab", label: "Strategy Lab", span: "full" },
  { id: "fees", label: "Fees paid", span: "half" },
  { id: "performance", label: "Performance", span: "half" },
  { id: "stockspos", label: "Stocks: positions", span: "half" },
  { id: "stockslanes", label: "Stocks: strategies", span: "half" },
  { id: "stockswatch", label: "Stocks: watchlist", span: "full" },
  { id: "stocksnews", label: "Stocks: news", span: "full" },
  { id: "settings", label: "Settings summary", span: "full" },
];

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
    items.push({ id: def.id, span: isSpan(r.span) ? r.span : def.span, hidden: r.hidden === true && !NEVER_HIDDEN.includes(def.id) });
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

export const setSpan = (l: Layout, id: string, span: Span): Layout => patch(l, id, (e) => ({ ...e, span }));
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
