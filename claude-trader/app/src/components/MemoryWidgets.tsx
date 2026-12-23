import { useEffect, useState } from "react";
import { slipLine } from "../stocksText";
import { api, isTauri } from "../source";
import type { EngineState } from "../useEngine";
import { useVisible } from "../useVisible";
import type { MemView } from "../memoryTypes";
import { barWidths, coverageText, liveLine, loaderLine, move, pct, storageNote, ttLine, usd, verdictLine, voteText } from "../memoryText";

const cls = (n: number) => (n < 0 ? "neg" : n > 0 ? "pos" : "");
const wrap = { overflowWrap: "anywhere" as const, minWidth: 0 };

/** Poll the engine for the pattern memory view while the widget is on screen. */
function useMemView(): MemView | null {
  const [v, setV] = useState<MemView | null>(null);
  const visible = useVisible();
  useEffect(() => {
    if (!isTauri() || !visible) return;
    let dead = false;
    const load = () => {
      api.learning("stocks-memory-view").then((t) => { if (!dead) { try { setV(JSON.parse(t) as MemView); } catch { /* not json: keep the last view */ } } }).catch(() => {});
    };
    load();
    const id = setInterval(load, 4000);
    return () => { dead = true; clearInterval(id); };
  }, [visible]);
  return v;
}

function Bar({ w, up }: { w: number; up: boolean }) {
  return (
    <div style={{ height: 8, background: "var(--line, #2a2a2a)", borderRadius: 4, overflow: "hidden", minWidth: 40, flex: 1 }} aria-hidden="true">
      <div style={{ width: `${w}%`, height: "100%", background: up ? "var(--pos, #3fb27f)" : "var(--neg, #d4574e)" }} />
    </div>
  );
}

/** Stocks: Time Travel. Replays past days after hours through the same lanes, in a separate ledger. */
export function TimeTravelCard({ engine }: { engine: EngineState }) {
  const v = useMemView();
  const stocksOn = !!engine.stocks?.enabled;
  if (!isTauri()) return <section className="card"><h3>Stocks: Time Travel</h3><div className="empty">This works in the desktop app.</div></section>;
  if (!v) return <section className="card"><h3>Stocks: Time Travel</h3><div className="empty">Loading.</div></section>;
  const t = v.tt;
  const tot = v.ttTotals;
  return (
    <section className="card">
      <h3>Stocks: Time Travel <span className="hint">practice on past days, replay dollars only</span></h3>
      <div className="s-help" style={wrap}>{ttLine(t, v.timeTravelOn, stocksOn)}</div>
      {t.running && (
        <div style={{ display: "flex", gap: 8, alignItems: "center", margin: "6px 0" }}>
          <Bar w={t.pct} up />
          <span className="hint">{t.pct}%</span>
        </div>
      )}
      <div className="s-help" style={wrap}>This replay: {t.tradesDay} trades, {usd(t.pnlDay)}. Nothing here touches your real paper balance, the top bar or the 100 trade review. The multi-day swing lane is not replayed, and the pattern vote is only recorded in replay, never applied.</div>
      {tot && (
        <>
          <div className="s-help" style={wrap}><b>All replays so far:</b> {tot.days} days, {tot.trades} trades, {pct(tot.winRate)} won, <span className={cls(tot.pnl)}>{usd(tot.pnl)}</span> replay dollars.</div>
          {tot.lanes.length > 0 && (
            <table className="plain" style={{ tableLayout: "fixed", width: "100%" }}>
              <thead><tr><th>Lane (best first)</th><th className="num">Trades</th><th className="num">Won</th><th className="num">Replay P/L</th><th className="num" title="Result per trade after costs, in hundredths of a percent, weighted to how common each kind of day is. Hover a number to see it with other slippage.">Per trade</th></tr></thead>
              <tbody>
                {tot.lanes.slice(0, 6).map((l) => (
                  <tr key={l.lane}><td style={wrap}>{l.lane}</td><td className="num">{l.trades}</td><td className="num">{pct(l.winRate)}</td><td className={`num ${cls(l.pnl)}`}>{usd(l.pnl)}</td><td className="num" title={slipLine(l.netBps, l.atSlip)}>{l.netBps == null ? "n/a" : `${l.netBps.toFixed(1)} bp`}</td></tr>
                ))}
              </tbody>
            </table>
          )}
          {tot.regimes.length > 0 && <div className="hint" style={wrap}>Kinds of day replayed: {tot.regimes.map((r) => `${r.regime} ${r.days}`).join(", ")}. It picks the kinds it does worst on more often.</div>}
        </>
      )}
    </section>
  );
}

/** Stocks: Pattern memory. What the stored past says about right now. */
export function PatternMemoryCard({ engine }: { engine: EngineState }) {
  const v = useMemView();
  void engine;
  if (!isTauri()) return <section className="card"><h3>Stocks: Pattern memory</h3><div className="empty">This works in the desktop app.</div></section>;
  if (!v) return <section className="card"><h3>Stocks: Pattern memory</h3><div className="empty">Loading.</div></section>;
  return (
    <section className="card">
      <h3>Stocks: Pattern memory <span className="hint">{v.voteMode === "active" ? "vote active" : "vote in shadow"}</span></h3>
      <div className="s-help" style={wrap}>{storageNote(v.memory)} {coverageText(v.memory)}</div>
      <div className="s-help" style={wrap}><b>Loading.</b> {loaderLine(v.loader)}</div>
      <div className="s-help" style={wrap}><b>Vote.</b> {verdictLine(v.verdict, v.voteMode)}</div>
      {v.live.length === 0 && <div className="empty">No live read yet. It updates every 5 minutes while the market is open and the history is loaded.</div>}
      {v.live.map((l) => {
        const w = barWidths(l.similar);
        return (
          <div key={l.symbol} style={{ marginTop: 8 }}>
            <div style={wrap}><b>{l.symbol}</b> <span className="hint">{voteText(l.vote)}</span></div>
            <div className="s-help" style={wrap}>{liveLine(l)}</div>
            {l.similar.map((s, i) => (
              <div key={`${s.date}-${s.time}`} style={{ display: "flex", gap: 8, alignItems: "center", minWidth: 0 }}>
                <span className="hint" style={{ flex: "0 0 auto" }}>{s.date} {s.time}</span>
                <Bar w={w[i] ?? 0} up={s.after30 >= 0} />
                <span className={`hint ${cls(s.after30)}`} style={{ flex: "0 0 auto" }}>{move(s.after30)}</span>
              </div>
            ))}
          </div>
        );
      })}
      <div className="hint" style={{ ...wrap, marginTop: 8 }}>Pattern matching often finds noise. The vote is applied to paper trades only after a check on replayed lane trades says it helps; until then it is only shown. {v.eventNote}</div>
    </section>
  );
}
