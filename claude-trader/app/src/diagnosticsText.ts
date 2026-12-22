/** The last hour of the "Why no trades?" card, as sent by the engine (`diagnostics`). */

export interface DiagItem { name: string; ok: boolean; text: string }
export interface DiagStage { label: string; count: number }
export interface DiagLane { lane: string; candidates: number; fills: number }
export interface DiagReason { code: string; count: number; text: string }

export interface Diagnostics {
  ts: number;
  headline: string;
  status: DiagItem[];
  stages: DiagStage[];
  lanes: DiagLane[];
  topReasons: DiagReason[];
  fills: number;
}

/** Null when the answer is not a report (no engine, or an older one). */
export function parseDiagnostics(json: string): Diagnostics | null {
  try {
    const d = JSON.parse(json) as Partial<Diagnostics>;
    if (typeof d.headline !== "string" || !Array.isArray(d.status) || !Array.isArray(d.stages) || !Array.isArray(d.topReasons)) return null;
    return { ts: d.ts ?? 0, headline: d.headline, status: d.status, stages: d.stages, lanes: d.lanes ?? [], topReasons: d.topReasons, fills: d.fills ?? 0 };
  } catch {
    return null;
  }
}

export function reasonLine(r: DiagReason): string {
  return `${r.text} (${r.count} time${r.count === 1 ? "" : "s"})`;
}

export function problems(d: Diagnostics): DiagItem[] {
  return d.status.filter((s) => !s.ok);
}
