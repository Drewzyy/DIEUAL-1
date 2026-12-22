import { useState } from "react";
import { api } from "../source";
import { BRAIN_HELP, MODE_TEXT, doneText, fromText, openText } from "../brainText";
import type { BrainCheck, BrainMode } from "../brainText";
import { bytesText } from "./Storage";

const err = (e: unknown) => String(e instanceof Error ? e.message : e);

/** Export everything learned to one file, and import such a file from another computer. */
export default function BrainTransfer() {
  const [patterns, setPatterns] = useState(false);
  const [vault, setVault] = useState(false);
  const [mode, setMode] = useState<BrainMode>("merge");
  const [chosen, setChosen] = useState<BrainCheck | null>(null);
  const [busy, setBusy] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const run = async (label: string, f: () => Promise<void>) => {
    setBusy(label);
    setMsg(null);
    try {
      await f();
    } catch (e) {
      setMsg({ ok: false, text: err(e) });
    }
    setBusy("");
  };
  const doExport = () => run("Saving the file.", async () => {
    const dest = await api.brainPickExport();
    if (!dest) return;
    const s = await api.brainExport(dest, { patternMemory: patterns, vault });
    setMsg({ ok: true, text: `Saved ${s.file} (${bytesText(s.bytes)}). Copy that file to the other computer and import it there.` });
  });
  const choose = () => run("Reading the file.", async () => {
    const path = await api.brainPickImport();
    if (!path) return;
    setChosen(await api.brainCheck(path));
  });
  const doImport = (c: BrainCheck) => run("Importing. Trading pauses and starts again by itself.", async () => {
    const r = await api.brainImport(c.summary.file, mode);
    setChosen(null);
    setMsg({ ok: true, text: doneText(r) });
  });

  return (
    <div data-testid="brain" data-anchor="brain" style={{ marginTop: 14 }}>
      <p className="acc-blurb"><b>Export and import the brain</b></p>
      <p className="hint">{BRAIN_HELP}</p>
      <label className="check"><input type="checkbox" checked={patterns} onChange={(e) => setPatterns(e.target.checked)} /> Include the stock price history and patterns (a big file)</label>
      <label className="check"><input type="checkbox" checked={vault} onChange={(e) => setVault(e.target.checked)} /> Include the Claude Trader notes in your Obsidian vault</label>
      <div className="btns" style={{ marginTop: 6 }}>
        <button className="btn" disabled={!!busy} onClick={doExport}>Export brain...</button>
        <button className="btn ghost" disabled={!!busy} onClick={choose}>Import brain...</button>
      </div>
      {chosen && (
        <div className="result" data-testid="brain-summary" style={{ marginTop: 8 }}>
          <b>This file holds</b>
          <div className="note">{fromText(chosen.summary)}</div>
          <table className="plain"><tbody>{chosen.summary.items.map((i) => <tr key={i.label}><td>{i.label}</td><td className="num">{i.count}</td></tr>)}</tbody></table>
          {(["merge", "replace"] as BrainMode[]).map((m) => (
            <label className="check" key={m}><input type="radio" name="brain-mode" checked={mode === m} onChange={() => setMode(m)} /> {MODE_TEXT[m]}</label>
          ))}
          <div className="note">{openText(chosen.openPositions)}</div>
          <div className="btns" style={{ marginTop: 6 }}>
            <button className="btn" disabled={!!busy} onClick={() => doImport(chosen)}>{chosen.openPositions > 0 ? "Close positions and import" : "Import"}</button>
            <button className="kill-cancel" disabled={!!busy} onClick={() => setChosen(null)}>Cancel</button>
          </div>
        </div>
      )}
      {busy && <div className="note" role="status">{busy}</div>}
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role={msg.ok ? "status" : "alert"}>{msg.text}</div>}
    </div>
  );
}
