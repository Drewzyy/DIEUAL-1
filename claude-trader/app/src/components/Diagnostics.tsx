import { useEffect, useState } from "react";
import { api } from "../source";
import { parseDiagnostics, problems, reasonLine } from "../diagnosticsText";
import type { Diagnostics } from "../diagnosticsText";

/** The last hour, stage by stage, with a report to copy. Read-only. */
export default function DiagnosticsSection() {
  const [d, setD] = useState<Diagnostics | null>(null);
  const [report, setReport] = useState("");
  const [msg, setMsg] = useState("");
  useEffect(() => {
    let alive = true;
    const load = () => api.learning("diagnostics").then((j) => { if (alive) setD(parseDiagnostics(j)); }).catch(() => {});
    load();
    const t = window.setInterval(() => { if (!document.hidden) load(); }, 10_000);
    return () => { alive = false; window.clearInterval(t); };
  }, []);
  if (!d) return null;
  const copy = async () => {
    try {
      const text = await api.learning("diagnostics-report");
      setReport(text);
      await navigator.clipboard.writeText(text);
      setMsg("Copied. It holds no keys.");
    } catch {
      setMsg("Could not copy by itself. Select the text below and copy it, or take a screenshot.");
    }
  };
  const bad = problems(d);
  return (
    <div data-testid="diagnostics" style={{ marginTop: 12 }}>
      <p className="acc-blurb"><b>Last 60 minutes</b></p>
      <p className="fhl" data-testid="diag-headline">{d.headline}</p>
      {bad.map((s) => <div className="result bad" role="alert" key={s.name}><b>{s.name}:</b> {s.text}</div>)}
      <table className="plain">
        <tbody>
          {d.stages.map((s) => <tr key={s.label}><td>{s.label}</td><td className="num">{s.count}</td></tr>)}
        </tbody>
      </table>
      {d.lanes.length > 0 && (
        <table className="plain" style={{ marginTop: 8 }}>
          <thead><tr><th>Lane</th><th>Coins it wanted</th><th>Positions opened</th></tr></thead>
          <tbody>{d.lanes.map((l) => <tr key={l.lane}><td>{l.lane}</td><td className="num">{l.candidates}</td><td className="num">{l.fills}</td></tr>)}</tbody>
        </table>
      )}
      {d.topReasons.length > 0 && (
        <>
          <p className="fx">Top reasons coins were stopped:</p>
          <ol>{d.topReasons.map((r) => <li key={r.code}>{reasonLine(r)}</li>)}</ol>
        </>
      )}
      <ul className="note">{d.status.filter((s) => s.ok).map((s) => <li key={s.name}>{s.name}: {s.text}</li>)}</ul>
      <div className="btns">
        <button className="btn ghost" onClick={copy}>Copy diagnostics report</button>
      </div>
      {msg && <div className="note" role="status">{msg}</div>}
      {report && <textarea readOnly aria-label="Diagnostics report" rows={10} style={{ width: "100%" }} value={report} onFocus={(e) => e.currentTarget.select()} />}
    </div>
  );
}
