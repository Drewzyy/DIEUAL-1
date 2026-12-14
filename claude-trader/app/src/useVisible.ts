// "Is the window on screen?" for the low-power mode. One shared store, so every timer and chart asks the same question.
// Hidden means: the page is hidden (minimized, covered, other virtual desktop) or the desktop app says its window is hidden.
// While hidden (and "Low power when hidden" is on) the app stops its own UI work. The trading engine is not affected.
import { useSyncExternalStore } from "react";
import { api, isTauri } from "./source";

const KEY = "claude-trader.lowPowerHidden";
const readLow = (): boolean => {
  try {
    return localStorage.getItem(KEY) !== "off"; // on unless switched off
  } catch {
    return true;
  }
};

let lowPower = readLow();
let docHidden = typeof document !== "undefined" && document.visibilityState === "hidden";
let appHidden = false; // the desktop window events (minimized, hidden)
const subs = new Set<() => void>();
const visibleNow = () => !(lowPower && (docHidden || appHidden));
let last = visibleNow();

/** Tell Rust whether the page is visible (it also watches the window itself) and what the switch says. */
function report() {
  if (!isTauri()) return;
  void api.setUiState(!docHidden, lowPower).catch(() => {});
}

function recompute() {
  const v = visibleNow();
  if (v === last) return;
  last = v;
  if (typeof document !== "undefined") document.documentElement.toggleAttribute("data-ui-hidden", !v);
  subs.forEach((f) => f());
}

if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => {
    docHidden = document.visibilityState === "hidden";
    report();
    recompute();
  });
  if (isTauri()) {
    import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<boolean>("ui-active", (ev) => {
          appHidden = !ev.payload;
          recompute();
        })
      )
      .catch(() => {});
    report();
  }
}

export const isVisible = () => visibleNow();

/** Run `f` whenever visibility flips (not for React: use the hook below). Returns the unsubscribe. */
export function onVisibleChange(f: (visible: boolean) => void): () => void {
  const g = () => f(visibleNow());
  subs.add(g);
  return () => subs.delete(g);
}

const subscribe = (f: () => void) => {
  subs.add(f);
  return () => subs.delete(f);
};

/** True while the window is on screen, or when "Low power when hidden" is switched off. */
export function useVisible(): boolean {
  return useSyncExternalStore(subscribe, visibleNow, () => true);
}

export const getLowPower = () => lowPower;
export function setLowPower(on: boolean) {
  lowPower = on;
  try {
    localStorage.setItem(KEY, on ? "on" : "off");
  } catch {
    /* storage blocked: the choice lasts until the page closes */
  }
  report();
  recompute();
  lowSubs.forEach((f) => f()); // the Settings switch re-reads
}

const lowSubs = new Set<() => void>();

export function useLowPower(): boolean {
  return useSyncExternalStore((f) => { lowSubs.add(f); return () => lowSubs.delete(f); }, () => lowPower, () => true);
}
