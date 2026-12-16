import { createContext, useLayoutEffect, useState, type RefObject } from "react";

/** Pixel height the dashboard gave the widget (when the user fixed its height), or null for automatic. */
export const SizeCtx = createContext<number | null>(null);

/** Height left for a chart inside a card of `box` pixels (header, legend and padding taken off). */
export const chartHeight = (box: number | null, auto: number, chrome = 150): number => (box ? Math.max(140, Math.min(900, box - chrome)) : auto);

/** The element's width, updated on resize at most about 8 times a second so a drag does not redraw the chart on every pixel. */
export function useBoxWidth(ref: RefObject<HTMLElement>, min = 240, fallback = 600): number {
  const [w, setW] = useState(fallback);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let last = 0;
    const apply = () => { timer = null; last = Date.now(); setW(Math.max(min, Math.round(el.clientWidth - 12))); };
    const fit = () => {
      if (timer) return;
      const wait = Math.max(0, 120 - (Date.now() - last));
      if (wait === 0) apply(); else timer = setTimeout(apply, wait);
    };
    apply();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => { ro.disconnect(); if (timer) clearTimeout(timer); };
  }, [ref, min]);
  return w;
}
