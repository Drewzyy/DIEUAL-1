import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { api } from "./source";
import { updateErrorMessage } from "./updaterText";
import type { UpdateErrorKind } from "./updaterText";
import { AUTO_DONE_KEY, AUTO_KEY, autoInstallDecision, doneText, readAutoInstall } from "./autoUpdate";

export type UpdPhase = "idle" | "checking" | "uptodate" | "ready" | "confirm" | "closing" | "downloading" | "installing" | "error" | "autodone";

export interface UpdState {
  phase: UpdPhase;
  /** Version running now. */
  current: string;
  /** Version that is ready (or being installed). */
  version: string;
  /** 0..1, or null when the download size is unknown. */
  progress: number | null;
  message: string;
  /** The updater could not work: show the old GitHub download page as a fallback. */
  fallback: boolean;
  /** What kind of problem (only while phase is "error"). "not-set-up" means no signed release exists yet. */
  kind: UpdateErrorKind | "";
}

export interface Updater {
  state: UpdState;
  /** The Update icon: check, and when something is ready go on to install (after the open-position warning). */
  click: () => void;
  /** Settings button "Check for updates": only checks. */
  check: () => void;
  /** "Update and restart". */
  start: () => void;
  confirm: () => void;
  cancel: () => void;
  dismiss: () => void;
  openPositions: number;
  /** "Install updates by themselves": on by default. */
  autoInstall: boolean;
  setAutoInstall: (on: boolean) => void;
}

const SIX_HOURS = 6 * 60 * 60 * 1000;

function safeStore(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

const clean = (e: unknown) => String(e instanceof Error ? e.message : e);

const Ctx = createContext<Updater | null>(null);
export const useUpdater = () => useContext(Ctx)!;

export function UpdaterProvider({ openPositions, children }: { openPositions: number; children: ReactNode }) {
  const [state, setState] = useState<UpdState>({ phase: "idle", current: "", version: "", progress: null, message: "", fallback: false, kind: "" });
  const busy = useRef(false);
  const [autoInstall, setAuto] = useState(() => readAutoInstall(safeStore()));
  const checkCount = useRef(0);
  const failedAt = useRef<number | null>(null);
  const auto = useRef(false);
  const [checks, setChecks] = useState(0);
  const posRef = useRef(openPositions);
  posRef.current = openPositions;
  const set = useCallback((p: Partial<UpdState>) => setState((s) => ({ ...s, ...p })), []);

  const currentVersion = useCallback(async () => {
    try {
      return (await api.buildInfo()).version;
    } catch {
      return "";
    }
  }, []);

  /** Look for an update. `quiet` (startup and every 6 hours) never shows a spinner or an error. Returns true when one is ready. */
  const doCheck = useCallback(
    async (quiet: boolean): Promise<boolean> => {
      if (busy.current) return false;
      busy.current = true;
      if (!quiet) set({ phase: "checking", message: "", fallback: false, kind: "" });
      try {
        const cur = await currentVersion();
        const r = await api.updaterCheck();
        if (r.available) {
          setState((s) => (["downloading", "installing", "closing", "confirm"].includes(s.phase) ? s : { ...s, phase: "ready", current: cur, version: r.version, message: "", fallback: false, kind: "" }));
          return true;
        }
        if (!quiet) set({ phase: "uptodate", current: cur, version: "", message: `Up to date (v${cur})` });
        else setState((s) => (s.phase === "ready" ? { ...s, phase: "idle" } : s));
        return false;
      } catch (e) {
        const m = updateErrorMessage(clean(e));
        if (m.kind === "no-platform") {
          // not an error: keep the normal schedule and show a calm note only when the person pressed Check
          if (!quiet) set({ phase: "uptodate", current: await currentVersion(), version: "", message: m.message, kind: "", fallback: false });
          else setState((s) => (s.phase === "ready" ? { ...s, phase: "idle" } : s));
        } else if (!quiet) {
          set({ phase: "error", current: await currentVersion(), message: m.message, kind: m.kind, fallback: true });
        }
        return false;
      } finally {
        busy.current = false;
        checkCount.current += 1;
        setChecks(checkCount.current);
      }
    },
    [currentVersion, set],
  );

  const run = useCallback(async () => {
    const open = posRef.current;
    set({ phase: open > 0 ? "closing" : "downloading", progress: null, message: "", fallback: false });
    try {
      await api.updaterInstall((stage, progress) => set({ phase: stage, progress }));
    } catch (e) {
      if (auto.current) failedAt.current = checkCount.current;
      auto.current = false;
      try {
        safeStore()?.removeItem(AUTO_DONE_KEY);
      } catch {
        /* ignore */
      }
      set({ phase: "error", message: `The update did not install: ${clean(e)}. Trading carries on. You can use the download page instead.`, fallback: true, kind: "other", progress: null });
    }
  }, [set]);

  const start = useCallback(() => {
    if (posRef.current > 0) set({ phase: "confirm" });
    else void run();
  }, [run, set]);

  const click = useCallback(() => {
    setState((s) => {
      if (["checking", "closing", "downloading", "installing", "confirm"].includes(s.phase)) return s;
      if (s.phase === "ready") {
        queueMicrotask(start);
        return s;
      }
      void doCheck(false).then((found) => {
        if (found) start();
      });
      return s;
    });
  }, [doCheck, start]);

  const cancel = useCallback(() => {
    void api.cancelUpdate().catch(() => {});
    set({ phase: "ready" });
  }, [set]);

  // quiet check at startup and every 6 hours; an update installs by itself when no position is open (see autoUpdate.ts), unless switched off
  useEffect(() => {
    const t0 = setTimeout(() => void doCheck(true), 4000);
    const t = setInterval(() => void doCheck(true), SIX_HOURS);
    return () => {
      clearTimeout(t0);
      clearInterval(t);
    };
  }, [doCheck]);

  // install by itself: when a signed update is ready and no position is open (it never sells anything to make room)
  useEffect(() => {
    const d = autoInstallDecision({ enabled: autoInstall, phase: state.phase, version: state.version, openPositions, checkCount: checks, failedAtCheck: failedAt.current });
    if (d !== "install" || busy.current) return;
    auto.current = true;
    try {
      safeStore()?.setItem(AUTO_DONE_KEY, state.version);
    } catch {
      /* ignore */
    }
    void run();
  }, [autoInstall, state.phase, state.version, openPositions, checks, run]);

  // after the relaunch: say so once, in a toast and in the activity feed
  useEffect(() => {
    void (async () => {
      let want = "";
      try {
        want = safeStore()?.getItem(AUTO_DONE_KEY) ?? "";
      } catch {
        want = "";
      }
      if (!want) return;
      const cur = await currentVersion();
      if (cur && cur === want) {
        try {
          safeStore()?.removeItem(AUTO_DONE_KEY);
        } catch {
          /* ignore */
        }
        set({ phase: "autodone", current: cur, version: cur, message: doneText(cur) });
        void api.learning(`activity-note:${doneText(cur)}`).catch(() => {});
      }
    })();
  }, [currentVersion, set]);

  useEffect(() => {
    if (state.phase !== "autodone") return;
    const t = setTimeout(() => setState((s) => (s.phase === "autodone" ? { ...s, phase: "idle" } : s)), 8000);
    return () => clearTimeout(t);
  }, [state.phase]);

  // "Up to date" is a brief toast
  useEffect(() => {
    if (state.phase !== "uptodate") return;
    const t = setTimeout(() => setState((s) => (s.phase === "uptodate" ? { ...s, phase: "idle" } : s)), state.message.startsWith("Your Mac") ? 12000 : 4000);
    return () => clearTimeout(t);
  }, [state.phase]);

  const value: Updater = {
    state,
    click,
    check: () => void doCheck(false),
    start,
    confirm: () => void run(),
    cancel,
    dismiss: () => set({ phase: "idle", message: "", kind: "" }),
    openPositions,
    autoInstall,
    setAutoInstall: (on: boolean) => {
      try {
        safeStore()?.setItem(AUTO_KEY, on ? "on" : "off");
      } catch {
        /* ignore */
      }
      setAuto(on);
    },
  };
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
