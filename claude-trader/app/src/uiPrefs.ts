// Small screen preferences kept in this computer's browser storage (not in config.json, never sent to the engine).
import { useEffect, useState } from "react";

export const TAKEOVER_KEY = "claude-trader.cryptoTakeover";
const EVENT = "claude-trader-prefs";

/** Default on. Only the exact text "off" turns it off. */
export const parseTakeover = (raw: string | null | undefined): boolean => raw !== "off";

let memory: boolean | null = null; // used when storage is blocked
export function getTakeover(): boolean {
  if (memory !== null) return memory;
  try { return parseTakeover(localStorage.getItem(TAKEOVER_KEY)); } catch { return true; }
}
export function setTakeover(on: boolean) {
  memory = on;
  try { localStorage.setItem(TAKEOVER_KEY, on ? "on" : "off"); } catch { /* storage blocked: lasts until the page closes */ }
  window.dispatchEvent(new Event(EVENT));
}
export function useTakeover(): boolean {
  const [on, setOn] = useState(getTakeover);
  useEffect(() => {
    const f = () => setOn(getTakeover());
    window.addEventListener(EVENT, f);
    window.addEventListener("storage", f);
    return () => { window.removeEventListener(EVENT, f); window.removeEventListener("storage", f); };
  }, []);
  return on;
}
