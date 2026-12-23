// Strategy Lab (SPEC 6d): replay the recorded feed through every lane, and the live paper leaderboard of all lanes.
// Paper only. Nothing on this screen can place a trade: the buttons only start or stop a replay and switch paper lanes on or off.
import { Fragment, useEffect, useState, type ReactNode } from "react";
import { api } from "../source";
import type { Board, LabLane, LabView, LaneLive, TwinTable } from "../types";
import { ALL_LANES, lanesOf, diffText, rangeText, rowsOf, signed, verdictText } from "../twinsText";
import type { EngineState } from "../useEngine";
import { InsightsSettings } from "./Insights";

const sol = (x: number) => `${x >= 0 ? "+" : ""}${x.toFixed(3)}`;
const pct = (x: number | null) => (x == null ? "n/a" : `${x >= 0 ? "+" : ""}${x.toFixed(1)}%`);
const ci = (b: Board) => (b.ciLowPct == null || b.ciHighPct == null ? "n/a" : `${pct(b.ciLowPct)} to ${pct(b.ciHighPct)}`);
const pf = (x: number | null) => (x == null ? "n/a" : x.toFixed(2));

export const UPPER_BOUND = "These replay numbers are an upper bound: the replay skips the checks that need the network (RugCheck, X, funder chain, holders, metadata), so the real bot would take fewer of these trades.";

function VerdictChip({ b }: { b: Board }) {
  const cls = b.verdict === "promising" ? "picked" : b.verdict === "losing" ? "blocked" : "checking";
  return <span className={`chip ${cls}`}>{b.verdictText}</span>;
}

function BoardRows({ rows }: { rows: { key: string; name: string; b: Board; slow?: Board; extra?: ReactNode }[] }) {
  return (
    <div className="lab-table" role="table">
      <div className="lab-row lab-head" role="row">
        <span>Lane</span><span>Trades</span><span>Win rate</span><span>Net P&amp;L (SOL)</span><span>Average (SOL)</span>
        <span>Profit factor</span><span>Max drawdown</span><span>95% range of mean</span><span>At 2.5 s</span><span>Verdict</span>
      </div>
      {rows.map((r) => (
        <div className="lab-row" role="row" key={r.key}>
          <span><b>{r.name}</b>{r.extra}</span>
          <span>{r.b.trades}</span>
          <span>{r.b.trades ? `${r.b.winRatePct.toFixed(0)}%` : "n/a"}</span>
          <span className={r.b.netPnlSol >= 0 ? "lab-pos" : "lab-neg"}>{sol(r.b.netPnlSol)}</span>
          <span>{r.b.trades ? sol(r.b.avgPnlSol) : "n/a"}</span>
          <span>{pf(r.b.profitFactor)}</span>
          <span>{r.b.maxDrawdownSol.toFixed(3)}</span>
          <span>{ci(r.b)}</span>
          <span>{r.slow ? `${sol(r.slow.netPnlSol)} (${r.slow.trades})` : "live"}</span>
          <span><VerdictChip b={r.b} /></span>
        </div>
      ))}
    </div>
  );
}

const labRows = (lanes: LabLane[]) => lanes.map((l) => ({ key: l.lane, name: l.name, b: l.board, slow: l.slow }));

function Progress({ lab }: { lab: LabView }) {
  return (
    <div className="lab-progress">
      <div className="bar"><div style={{ width: `${Math.min(100, Math.max(0, lab.progressPct))}%` }} /></div>
      <span>{lab.progressPct.toFixed(0)}% {lab.stage}</span>
    </div>
  );
}

function useLabCommand() {
  const [note, setNote] = useState("");
  const send = async (cmd: string) => {
    try {
      setNote(await api.learning(cmd));
    } catch (e) {
      setNote(`Could not send: ${String(e)}`);
    }
  };
  return { note, send };
}

/** Dashboard widget: the live paper leaderboard and the last Lab result in short. */
export function LabCard({ engine, openSettings }: { engine: EngineState; openSettings: () => void }) {
  const { note, send } = useLabCommand();
  const lab = engine.lab;
  const live = engine.lanes;
  return (
    <section className="card" data-testid="lab-card">
      <h3>Strategy Lab <span className="hint">paper only, every lane side by side</span></h3>
      <p className="lab-note">Most strategies lose after fees. The Lab finds out which ones work on your own recorded data.</p>
      <div className="btns">
        <button className="btn small" disabled={!!lab?.running} onClick={() => send("lab-run")}>Run on recorded data</button>
        {lab?.running && <button className="btn ghost small" onClick={() => send("lab-cancel")}>Stop</button>}
        <button className="btn ghost small" onClick={openSettings}>Open the Lab page</button>
      </div>
      {note && <p className="hint-saved">{note}</p>}
      {lab?.running && <Progress lab={lab} />}
      {lab?.error && <p className="lab-err">{lab.error}</p>}
      {lab && !lab.running && lab.lanes.length > 0 && (
        <>
          <h4>Replay result <span className="hint">{lab.range}, {lab.coinsWithTrades} coins, fills at 1 s and 2.5 s</span></h4>
          <Coverage lab={lab} />
          <BoardRows rows={labRows(lab.lanes)} />
          <p className="lab-note">{UPPER_BOUND}</p>
        </>
      )}
      <h4>Live paper leaderboard</h4>
      {!live || live.lanes.length === 0 ? (
        <div className="empty">No paper trades closed yet. Each lane fills this table as it trades.</div>
      ) : (
        <>
          <BoardRows rows={live.lanes.map((l) => ({ key: l.lane, name: l.name, b: l.board, extra: laneTag(l) }))} />
          {live.variantsNote ? <p className="lab-note">{live.variantsNote}</p> : null}
        </>
      )}
    </section>
  );
}

function vsText(v: LaneLive["vsControl"]) {
  if (!v) return null;
  return <span className="chip lab-tag" title={`${v.laneTrades} lane trades and ${v.controlTrades} random control trades in the same hours`}>{pct(v.diffPct)} vs random</span>;
}

function laneTag(l: LaneLive) {
  const state = !l.on ? <span className="chip checking lab-tag">off</span> : l.paused ? <span className="chip blocked lab-tag" title={l.paused}>paused</span> : null;
  return <>{state}{vsText(l.vsControl)}</>;
}

/** Settings page section: run options, the full result, the score check, and the lane switches. */
/** The replay tools, with the live leaderboard. The lane switches are in Settings, Advanced, Strategies (one place). */
export function LabSettings({ engine }: { engine: EngineState }) {
  const { note, send } = useLabCommand();
  const [days, setDays] = useState(0);
  const lab = engine.lab;
  const live = engine.lanes;
  const sc = lab?.scoreCheck;
  return (
    <div data-testid="lab-settings">
      <p className="acc-blurb">
        Run on recorded data replays every coin the recorder saved through every lane (Momentum, Dip variant, Deep sprint, Graduation confirm, Early crowd, Breakout, Second wave, Sweep and reclaim, Break and gap, Momentum after proof, Dip reclaim, Attention early, Attention early clean, Quick scalp, Community dip, the two Pullback entries, Meta beta, Meta runner dip, and Momentum behind the Setuh preset and behind the TJR and Insentos preset), filled 1 s and 2.5 s after the signal, with fees and the paper fail rates. It runs in the background. Everything here is paper: no lane can trade real money.
      </p>
      <div className="btns">
        <label>Days to replay (0 = everything recorded){" "}
          <input type="number" min={0} max={60} value={days} onChange={(e) => setDays(Math.max(0, Number(e.target.value) || 0))} style={{ width: 70 }} />
        </label>
        <button className="btn small" disabled={!!lab?.running} onClick={() => send(days ? `lab-run:${JSON.stringify({ days })}` : "lab-run")}>Run on recorded data</button>
        {lab?.running && <button className="btn ghost small" onClick={() => send("lab-cancel")}>Stop</button>}
      </div>
      {note && <p className="hint-saved">{note}</p>}
      {lab?.running && <Progress lab={lab} />}
      {lab?.error && <p className="lab-err">{lab.error}</p>}
      {lab && lab.lanes.length > 0 && (
        <>
          <p className="acc-blurb">
            {lab.range}. {lab.files} files, {lab.launches} launches, {lab.coinsWithTrades} coins with trades, {lab.gaps} feed gaps skipped. Buy fail {lab.buyFailPct}%, sell fail {lab.sellFailPct}%. A lane needs {lab.minTrades} trades before it gets a verdict.
          </p>
          <Coverage lab={lab} />
          <BoardRows rows={labRows(lab.lanes)} />
          <div className="rows">
            {lab.lanes.map((l) => (
              <div className="row" key={l.lane}>
                <span className="l">{l.name}</span>
                <span className="r">
                  {l.coins} coins looked at, {l.rejected} rejected by its rules, {l.failedBuys} failed buys{l.costRejected ? `, ${l.costRejected} setups turned away because the round-trip cost was too high` : ""}{l.nearGradSkips ? `, ${l.nearGradSkips} skipped near graduation` : ""}. Price moved {pct(l.drift1sPct)} after 1 s and {pct(l.drift25sPct)} after 2.5 s ({l.driftSignals} signals). Newest 30%: {l.holdoutNote}{l.vsControl ? ` Against the random control over the same hours: ${pct(l.vsControl.diffPct)} per trade.` : ""}{l.cheap && l.cheap.trades > 0 ? ` At PumpPortal's 0.5% Local rate: ${pct(l.cheap.meanRetPct)} per trade (${l.cheap.verdictText}).` : ""}
                </span>
              </div>
            ))}
          </div>
          <p className="lab-note">{lab.limits || UPPER_BOUND}</p>
        </>
      )}
      <TwinsBox engine={engine} />
      <SignalCardBox lab={lab} />
      <ExitCompareBox lab={lab} engine={engine} send={send} days={days} />
      <InsightsSettings engine={engine} send={send} days={days} />
      {sc && (
        <>
          <h4>Why the momentum score sits low</h4>
          <div className="rows">
            <div className="row"><span className="l">Coins scored</span><span className="r">{sc.coins} ({sc.silentCoins} had no trade in their first 60 s)</span></div>
            <div className="row"><span className="l">Score</span><span className="r">average {sc.meanScore.toFixed(0)}, top 10% {sc.p90Score.toFixed(0)}, best {sc.maxScore.toFixed(0)}. {sc.reachBarPct.toFixed(1)}% reach the bar</span></div>
            <div className="row"><span className="l">Typical coin</span><span className="r">{sc.medianTrades.toFixed(0)} trades and {sc.medianWallets.toFixed(0)} wallets in its first minute. {sc.coinsWith5Buyers} coins had 5 or more buyers</span></div>
            <div className="row"><span className="l">Average points per part</span><span className="r">{sc.partNames.map((n, i) => `${n} ${(sc.parts[i] ?? 0).toFixed(1)}`).join(", ")}</span></div>
            {sc.blockers.slice(0, 5).map((b) => <div className="row" key={b.label}><span className="l">Stopped by</span><span className="r">{b.label}: {b.count}</span></div>)}
          </div>
        </>
      )}
      {live && live.lanes.length > 0 && (
        <>
          <h4>Live leaderboard</h4>
          <p className="acc-blurb">How every paper lane is doing after fees. Switch lanes on or off in Strategies.</p>
          <BoardRows rows={live.lanes.map((l) => ({ key: l.lane, name: l.name, b: l.board, extra: laneTag(l) }))} />
          {live.variantsNote ? <p className="lab-note">{live.variantsNote}</p> : null}
        </>
      )}
    </div>
  );
}

/** "Same trade, different strategies": every paper trade was also followed with other exits on the same entry (paper only). */
function TwinsBox({ engine }: { engine: EngineState }) {
  const [t, setT] = useState<TwinTable | null>(null);
  const [err, setErr] = useState("");
  const names = new Map((engine.lanes?.lanes ?? []).map((l) => [l.lane, l.name]));
  useEffect(() => {
    let off = false;
    const load = () => api.twinsTable().then((x) => { if (!off) { setT(x); setErr(""); } }).catch((e) => { if (!off) setErr(String(e instanceof Error ? e.message : e)); });
    load();
    const id = window.setInterval(() => { if (!document.hidden) load(); }, 60_000);
    return () => { off = true; window.clearInterval(id); };
  }, []);
  const lines = t?.lines ?? [];
  const lanes = lanesOf(lines);
  return (
    <div data-testid="twins-box">
      <h4>Same trade, different strategies</h4>
      <p className="acc-blurb">{t?.note || "Every paper trade is also followed with other exits on the same coin and entry price. What-if numbers only: they never touch your balance."}</p>
      {err && <p className="lab-err">{err}</p>}
      {lanes.length === 0 && !err && <div className="empty">No results yet. They appear as paper trades close, with the take-every-trade switch on.</div>}
      {lanes.map((lane) => {
        const rows = rowsOf(lines, lane);
        return (
          <div key={lane}>
            <h5>{lane === ALL_LANES ? "All lanes together" : names.get(lane) ?? lane}</h5>
            <div className="lab-table" role="table">
              <div className="lab-row lab-head" role="row" style={{ gridTemplateColumns: "minmax(200px, 2fr) repeat(5, minmax(70px, 1fr)) minmax(160px, 1.6fr) minmax(180px, 1.8fr)" }}>
                <span>Exit</span><span>Trades</span><span>Win rate</span><span>Average (SOL)</span><span>Average return</span><span>Cut short</span><span>95% range of the average</span><span>Against the own exit, same trades</span>
              </div>
              {rows.map((r) => (
                <div className="lab-row" role="row" key={r.variant} style={{ gridTemplateColumns: "minmax(200px, 2fr) repeat(5, minmax(70px, 1fr)) minmax(160px, 1.6fr) minmax(180px, 1.8fr)", fontWeight: r.best ? 700 : undefined }} data-best={r.best ? "true" : undefined}>
                  <span>{r.label}{r.best && <span className="chip picked lab-tag">best</span>}</span>
                  <span>{r.trades}</span>
                  <span>{r.winRatePct.toFixed(0)}%</span>
                  <span className={r.avgPnlSol >= 0 ? "lab-pos" : "lab-neg"}>{signed(r.avgPnlSol, 4)}</span>
                  <span className={r.meanRetPct >= 0 ? "lab-pos" : "lab-neg"}>{signed(r.meanRetPct)}%</span>
                  <span>{r.cutShort}</span>
                  <span>{rangeText(r)}</span>
                  <span>{diffText(r)}</span>
                </div>
              ))}
            </div>
            <p className="lab-note">{verdictText(rows)}</p>
          </div>
        );
      })}
    </div>
  );
}

/** Coins seen and trades decoded per recorded day, so it is clear how much of pump.fun the replay really covers. */
function Coverage({ lab }: { lab: LabView }) {
  if (!lab.days?.length) return null;
  return (
    <div className="kvrows" data-testid="lab-coverage">
      {lab.days.map((d) => (
        <div key={d.day}><span className="k">{d.day}</span><b>{d.coins} coins seen, {d.trades.toLocaleString("en-US")} trades decoded, {d.launches} launches</b></div>
      ))}
    </div>
  );
}

/** Scam checks report card: per signal, what it flagged or blocked and how those coins did over the next 15 minutes. */
function SignalCardBox({ lab }: { lab: LabView | null | undefined }) {
  const c = lab?.signalCard;
  if (!c) return null;
  const cell = (t: { missedWinners: number; dodgedLosers: number; unknown: number }) => `${t.missedWinners} / ${t.dodgedLosers} / ${t.unknown}`;
  return (
    <div data-testid="signal-card">
      <h4>Scam checks report card</h4>
      <p className="acc-blurb">
        For each scam check: how many coins it flagged or blocked, and what those coins did over the next {c.windowMins} minutes. A missed winner is a coin that would have made money after costs; a dodged loser is a coin that would have lost. The three numbers are missed winners / dodged losers / unknown (no price data after). {c.coins} coins had their checks logged. A check needs {c.minJudged} followed coins before it gets a verdict.
      </p>
      <div className="lab-table">
        <table className="plain" data-testid="signal-card-table">
          <thead>
            <tr className="lab-head"><th>Check</th><th>Measured</th><th>Flagged</th><th>Flagged coins: winners / losers / unknown</th><th>Flagged average</th><th>Blocked</th><th>Blocked coins: winners / losers / unknown</th><th>Verdict</th></tr>
          </thead>
          <tbody>
            {c.rows.map((r) => (
              <tr key={r.signal}>
                <td>{r.name}</td><td>{r.measured}</td><td>{r.flagged.n}</td><td>{cell(r.flagged)}</td><td>{pct(r.flagged.meanPct)}</td><td>{r.blocked.n}</td><td>{cell(r.blocked)}</td><td>{r.verdict}</td>
              </tr>
            ))}
            <tr><td>All coins</td><td>{c.all.n}</td><td></td><td>{cell(c.all)}</td><td>{pct(c.all.meanPct)}</td><td></td><td></td><td>For comparison</td></tr>
          </tbody>
        </table>
      </div>
      <p className="lab-note">{c.note}</p>
    </div>
  );
}

/** Pick a lane, replay its entries with three exit sets, and read them side by side. */
function ExitCompareBox({ lab, engine, send, days }: { lab: LabView | null | undefined; engine: EngineState; send: (c: string) => void; days: number }) {
  const lanes = (engine.lanes?.lanes ?? []).filter((l) => l.switchable);
  const [lane, setLane] = useState("");
  const chosen = lane || lanes[0]?.lane || "breakout";
  const c = lab?.exitCompare;
  const fmt = (x: number | null | undefined, d = 1) => (x == null ? "n/a" : x.toFixed(d));
  return (
    <div data-testid="exit-compare">
      <h4>Exit comparison</h4>
      <p className="acc-blurb">
        Pick a lane. The Lab replays the same entries three times with different ways out, all with a -30% stop, and shows what each way out earned per trade (expectancy) and how much of the big moves it kept (tail capture, on trades that reached 3x). The idea of comparing exits came from a trader's public talk; he published no exact rules, so these three sets are our own.
      </p>
      <div className="btns">
        <label>Lane{" "}
          <select value={chosen} onChange={(e) => setLane(e.target.value)}>
            {(lanes.length ? lanes : [{ lane: "breakout", name: "Breakout" }]).map((l) => <option key={l.lane} value={l.lane}>{l.name}</option>)}
          </select>
        </label>
        <button className="btn small" disabled={!!lab?.running} onClick={() => send(`lab-compare:${JSON.stringify({ lane: chosen, days })}`)}>Compare exits</button>
      </div>
      {c && c.rows.length > 0 && (
        <>
          <p className="acc-blurb">{c.name}</p>
          <div className="rows">
            {c.rows.map((r) => (
              <div className="row" key={r.label}>
                <span className="l">{r.label}</span>
                <span className="r">
                  {r.trades} trades, win rate {fmt(r.winRatePct, 0)}%, expectancy {fmt(r.expectancySol, 4)} SOL per trade ({fmt(r.meanRetPct)}%, 95% range {fmt(r.ciLowPct)} to {fmt(r.ciHighPct)}%), total {fmt(r.totalPnlSol, 3)} SOL. {r.bigWinners} trades reached 3x; tail capture {r.tailCapturePct == null ? "n/a" : `${fmt(r.tailCapturePct, 0)}%`}.
                </span>
              </div>
            ))}
          </div>
          <p className="lab-note">{c.note}</p>
        </>
      )}
    </div>
  );
}

const PRESETS = [
  { id: "none", label: "No preset" },
  { id: "setuh", label: "Setuh preset" },
  { id: "tjr", label: "TJR and Insentos preset" },
];

/** Trader presets and the per-lane entry and exit options (SPEC 6e). A lane can run behind a trader's Axiom filter set. */
export function TraderPresets({ engine, send }: { engine: EngineState; send: (c: string) => void }) {
  const lanes = (engine.lanes?.lanes ?? []).filter((l) => l.opts);
  return (
    <div data-testid="trader-presets">
      <h4>Trader presets and lane options</h4>
      <p className="acc-blurb">
        A preset is a set of Axiom filters a trader says they use; a lane behind a preset only buys a coin that passes it too. Setuh: new pairs market cap at least $7k; final stretch age at most 40 min, dev at most 5%, insiders at most 20%, pro traders at least 10, market cap at least $8k. TJR and Insentos: new pairs volume at least $50; final stretch market cap at least $15k; migrated liquidity at least $1k and market cap at least $35k; global fees paid at least 1.5 SOL. These are what the traders say, not verified results. Axiom has a list of pro traders and we do not, so real traders on the coin stand in for it. Our lanes only buy on the curve, so the migrated lines never apply. The lanes Momentum behind the Setuh preset and Momentum behind the TJR and Insentos preset run the same entry as the baseline momentum lane plus a preset, so the Lab can compare them.
      </p>
      <p className="acc-blurb">
        Structure filter (Spyzer): buy only when the 15 second candles are not making lower highs and lower lows and the last higher low still holds. On by default for the dip lanes. Re-check while holding (Spyzer): every 30 seconds the lane asks if it would buy the coin now, and sells half once if it would now fail badly. On by default for the slow lanes.
      </p>
      {lanes.length === 0 ? (
        <div className="empty">The engine has not sent its lanes yet.</div>
      ) : (
        <div className="lane-opts" role="table">
          <span className="lo-head">Lane</span><span className="lo-head">Preset</span><span className="lo-head">Structure filter</span><span className="lo-head">Re-check while holding</span>
          {lanes.map((l) => (
            <Fragment key={l.lane}>
              <span><b>{l.name}</b></span>
              <select aria-label={`Preset for ${l.name}`} value={l.opts!.preset} onChange={(e) => send(`lane-opt:${l.lane}:preset:${e.target.value}`)}>
                {PRESETS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
              </select>
              <button className="btn ghost small" aria-pressed={l.opts!.requireStructure} onClick={() => send(`lane-opt:${l.lane}:structure:${l.opts!.requireStructure ? "off" : "on"}`)}>{l.opts!.requireStructure ? "On" : "Off"}</button>
              <button className="btn ghost small" aria-pressed={l.opts!.recheck} onClick={() => send(`lane-opt:${l.lane}:recheck:${l.opts!.recheck ? "off" : "on"}`)}>{l.opts!.recheck ? "On" : "Off"}</button>
            </Fragment>
          ))}
        </div>
      )}
    </div>
  );
}
