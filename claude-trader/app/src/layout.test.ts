import test from "node:test";
import assert from "node:assert/strict";
import { WIDGETS, defaultLayout, mergeLayout, parseLayout, setHidden, setSpan, moveBy, moveTo, resetLayout, visible, hiddenItems } from "./layout.ts";

const ids = (l: { items: { id: string }[] }) => l.items.map((e) => e.id);

test("default layout lists every widget once, none hidden", () => {
  const l = defaultLayout();
  assert.deepEqual(ids(l), WIDGETS.map((w) => w.id));
  assert.equal(hiddenItems(l).length, 0);
  assert.equal(new Set(ids(l)).size, WIDGETS.length);
});

test("merge keeps saved order, width and hidden", () => {
  const saved = { v: 1, items: [{ id: "fees", span: "full", hidden: true }, { id: "graph", span: "half", hidden: false }] };
  const l = mergeLayout(saved);
  assert.equal(ids(l)[0], "fees");
  assert.ok(ids(l).indexOf("graph") > 0);
  assert.equal(l.items[0].hidden, true);
  assert.equal(l.items[0].span, "full");
  assert.equal(l.items.find((e) => e.id === "graph")!.span, "half");
  assert.equal(l.items.length, WIDGETS.length);
});

test("merge: new widgets go after their default predecessor", () => {
  const defs = [{ id: "a", label: "A", span: "full" as const }, { id: "b", label: "B", span: "half" as const }, { id: "c", label: "C", span: "half" as const }];
  const saved = { v: 1, items: [{ id: "c", span: "half", hidden: false }, { id: "a", span: "full", hidden: false }] };
  const l = mergeLayout(saved, defs);
  assert.deepEqual(ids(l), ["c", "a", "b"]);
  // a new first widget goes to the front
  const defs2 = [{ id: "z", label: "Z", span: "full" as const }, ...defs];
  assert.deepEqual(ids(mergeLayout(saved, defs2)), ["z", "c", "a", "b"]);
});

test("merge: unknown ids, repeats and bad values never break it", () => {
  const saved = { items: [{ id: "kill", span: "full", hidden: true }, { id: "topbar" }, { id: "feed", span: "wide", hidden: "yes" }, { id: "feed" }, null, 5, { id: 3 }] };
  const l = mergeLayout(saved);
  assert.ok(!ids(l).includes("kill") && !ids(l).includes("topbar"));
  assert.equal(ids(l).filter((i) => i === "feed").length, 1);
  const feed = l.items.find((e) => e.id === "feed")!;
  assert.equal(feed.span, WIDGETS.find((w) => w.id === "feed")!.span);
  assert.equal(feed.hidden, false);
  for (const bad of [null, undefined, 7, "x", [], {}, { items: "no" }]) assert.deepEqual(mergeLayout(bad), defaultLayout());
});

test("parse: bad or empty text gives the default", () => {
  assert.deepEqual(parseLayout(null), defaultLayout());
  assert.deepEqual(parseLayout("{not json"), defaultLayout());
  const l = setHidden(defaultLayout(), "shield", true);
  assert.deepEqual(parseLayout(JSON.stringify(l)), l);
});

test("hide and show", () => {
  let l = setHidden(defaultLayout(), "watchlist", true);
  assert.equal(visible(l).length, WIDGETS.length - 1);
  assert.deepEqual(hiddenItems(l).map((e) => e.id), ["watchlist"]);
  l = setHidden(l, "watchlist", false);
  assert.equal(hiddenItems(l).length, 0);
  // position is kept while hidden
  assert.deepEqual(ids(l), WIDGETS.map((w) => w.id));
});

test("the kill switch and top bar are not widgets, so they cannot be hidden or moved", () => {
  const l = defaultLayout();
  for (const id of ["kill", "kill-switch", "topbar"]) {
    assert.ok(!ids(l).includes(id));
    assert.deepEqual(setHidden(l, id, true), l);
    assert.deepEqual(moveBy(l, id, 1), l);
  }
});

test("width toggle", () => {
  const l = setSpan(defaultLayout(), "graph", "half");
  assert.equal(l.items[0].span, "half");
  assert.equal(setSpan(l, "graph", "full").items[0].span, "full");
});

test("move by one step skips hidden widgets and stops at the ends", () => {
  let l = setHidden(defaultLayout(), "stocksbar", true);
  l = moveBy(l, "graph", 1);
  assert.deepEqual(ids(l).slice(0, 3), ["feed", "stocksbar", "graph"]);
  assert.deepEqual(moveBy(defaultLayout(), "graph", -1), defaultLayout());
  const last = WIDGETS[WIDGETS.length - 1].id;
  assert.deepEqual(moveBy(defaultLayout(), last, 1), defaultLayout());
});

test("drag and drop moves a widget to the place of the one it is dropped on", () => {
  let l = moveTo(defaultLayout(), "fees", "graph");
  assert.equal(ids(l)[0], "fees");
  assert.equal(ids(l)[1], "graph");
  l = moveTo(defaultLayout(), "graph", "stocksbar");
  assert.deepEqual(ids(l).slice(0, 2), ["stocksbar", "graph"]);
  assert.deepEqual(moveTo(defaultLayout(), "graph", "graph"), defaultLayout());
  assert.deepEqual(moveTo(defaultLayout(), "nope", "graph"), defaultLayout());
  assert.equal(moveTo(defaultLayout(), "fees", "graph").items.length, WIDGETS.length);
});

test("reset gives the default whatever was changed", () => {
  let l = moveTo(defaultLayout(), "fees", "graph");
  l = setHidden(setSpan(l, "feed", "half"), "shield", true);
  assert.notDeepEqual(l, defaultLayout());
  assert.deepEqual(resetLayout(), defaultLayout());
});

import { COLS, arrange, heightPx, limitsOf, setSize, stepSize, widthOf, sizeText } from "./layout.ts";

test("every widget has a clear market tag where it is market specific, and crypto and stocks come in pairs", () => {
  const byId = new Map(WIDGETS.map((w) => [w.id, w]));
  for (const pair of [["positions", "stockspos"], ["chart", "stockschart"], ["performance", "stockspnl"], ["learningstage", "stockslearning"], ["recenttrades", "stockstrades"], ["watchlist", "stockswatch"], ["feed", "stocksnews"]]) {
    assert.equal(byId.get(pair[0])!.market, "crypto", pair[0]);
    assert.equal(byId.get(pair[1])!.market, "stocks", pair[1]);
  }
  assert.equal(byId.get("stocksbar")!.market, undefined);
  assert.equal(new Set(WIDGETS.map((w) => w.id)).size, WIDGETS.length);
  for (const w of WIDGETS) assert.doesNotMatch(w.label, /\u2014/);
});

test("size: width in columns and height in rows stay inside each widget's limits", () => {
  const l = defaultLayout();
  const a = setSize(l, "chart", { w: 99, h: 99 });
  const lim = limitsOf(WIDGETS.find((w) => w.id === "chart"));
  const e = a.items.find((x) => x.id === "chart")!;
  assert.equal(e.w, lim.maxW);
  assert.equal(e.h, lim.maxH);
  assert.equal(e.span, "full");
  const b = setSize(a, "chart", { w: 1, h: 1 });
  const e2 = b.items.find((x) => x.id === "chart")!;
  assert.equal(e2.w, lim.minW);
  assert.equal(e2.h, lim.minH);
  assert.equal(e2.span, "half");
  assert.equal(widthOf(e2), lim.minW);
  // automatic height again
  assert.equal(setSize(b, "chart", { h: 0 }).items.find((x) => x.id === "chart")!.h, undefined);
  // the other widgets are not touched
  assert.deepEqual(b.items.filter((x) => x.id !== "chart"), l.items.filter((x) => x.id !== "chart"));
});

test("size: steps and the width of a default entry", () => {
  const l = defaultLayout();
  assert.equal(widthOf(l.items.find((e) => e.id === "positions")!), COLS / 2);
  assert.equal(widthOf(l.items.find((e) => e.id === "graph")!), COLS);
  const w = stepSize(l, "positions", "w", 1);
  assert.equal(widthOf(w.items.find((e) => e.id === "positions")!), COLS / 2 + 1);
  const h = stepSize(l, "chart", "h", -1);
  assert.equal(h.items.find((e) => e.id === "chart")!.h, 8); // from automatic: the widget's default rows
  assert.equal(heightPx({ id: "x", span: "full", hidden: false, h: 3 }), 3 * 60 + 2 * 16);
  assert.equal(heightPx({ id: "x", span: "full", hidden: false }), null);
  assert.match(sizeText({ id: "x", span: "half", hidden: false }), /6 of 12 columns, automatic height/);
});

test("size is saved with the layout and bad saved sizes are repaired", () => {
  const l = setSize(defaultLayout(), "fees", { w: 4, h: 5 });
  const back = parseLayout(JSON.stringify(l));
  assert.deepEqual(back.items.find((e) => e.id === "fees"), l.items.find((e) => e.id === "fees"));
  const bad = mergeLayout({ items: [{ id: "fees", span: "half", hidden: false, w: "wide", h: -3 }, { id: "chart", span: "half", hidden: false, w: 500, h: 500 }] });
  const fees = bad.items.find((e) => e.id === "fees")!;
  assert.equal(fees.w, undefined);
  assert.equal(fees.h, undefined);
  assert.equal(bad.items.find((e) => e.id === "chart")!.w, COLS);
});

const opened = { stocksOn: true, stocksClosed: false, takeOver: true };
const stockIds = WIDGETS.filter((w) => w.market === "stocks").map((w) => w.id);

test("arrange: market open keeps the saved order and nothing dims", () => {
  const l = defaultLayout();
  const r = arrange(l, opened);
  assert.deepEqual(r.shown.map((e) => e.id), l.items.map((e) => e.id));
  assert.ok(r.shown.every((e) => !e.dim));
});

test("arrange: market closed dims stock widgets and puts crypto first, without changing the saved layout", () => {
  const l = defaultLayout();
  const before = JSON.stringify(l);
  const r = arrange(l, { ...opened, stocksClosed: true });
  assert.equal(JSON.stringify(l), before);
  const ids = r.shown.map((e) => e.id);
  const firstStock = ids.findIndex((i) => stockIds.includes(i));
  assert.ok(ids.slice(0, firstStock).every((i) => !stockIds.includes(i)));
  assert.ok(ids.slice(firstStock).every((i) => stockIds.includes(i)));
  assert.ok(r.shown.every((e) => e.dim === stockIds.includes(e.id)));
  // stock widgets keep their saved order among themselves; the shared Markets box stays with the first group
  assert.deepEqual(ids.slice(firstStock), l.items.map((e) => e.id).filter((i) => stockIds.includes(i)));
  assert.ok(ids.slice(0, firstStock).includes("stocksbar"));
  // the next render with the market open gives the saved order again
  assert.deepEqual(arrange(l, opened).shown.map((e) => e.id), l.items.map((e) => e.id));
});

test("arrange: with the takeover switch off, closed stock widgets only dim; editing shows the saved order", () => {
  const l = defaultLayout();
  const off = arrange(l, { ...opened, stocksClosed: true, takeOver: false });
  assert.deepEqual(off.shown.map((e) => e.id), l.items.map((e) => e.id));
  assert.ok(off.shown.some((e) => e.dim));
  const editing = arrange(l, { ...opened, stocksClosed: true }, true);
  assert.deepEqual(editing.shown.map((e) => e.id), l.items.map((e) => e.id));
});

test("arrange: Stocks off hides the stock widgets and offers them for the picker", () => {
  const l = setHidden(defaultLayout(), "stockschart", true);
  const r = arrange(l, { stocksOn: false, stocksClosed: true, takeOver: true });
  assert.ok(r.shown.every((e) => !stockIds.includes(e.id)));
  assert.deepEqual(r.offered.map((e) => e.id).sort(), stockIds.slice().sort());
  assert.ok(r.shown.some((e) => e.id === "stocksbar"), "the Markets box stays so Stocks can be turned on");
  assert.equal(r.offered.find((e) => e.id === "stockschart")!.hidden, true);
});

test("arrange: an extended hours session keeps stock widgets bright but muted, crypto takes over only when fully closed", () => {
  const l = defaultLayout();
  const ext = arrange(l, { ...opened, stocksExtended: true });
  assert.deepEqual(ext.shown.map((e) => e.id), l.items.map((e) => e.id), "the saved order stays");
  assert.ok(ext.shown.every((e) => !e.dim));
  assert.ok(ext.shown.every((e) => e.muted === stockIds.includes(e.id)));
  // regular hours: nothing muted
  assert.ok(arrange(l, opened).shown.every((e) => !e.muted));
  // fully closed: dim and takeover, nothing muted
  const closed = arrange(l, { ...opened, stocksClosed: true, stocksExtended: false });
  assert.ok(closed.shown.every((e) => !e.muted) && closed.shown.some((e) => e.dim));
});
