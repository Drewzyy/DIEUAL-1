// Strategy allocator (paper only): the "Best strategy right now" card and the Allocator settings.
// Nothing here can place a trade. The weights only change how big and how many PAPER positions a lane may open.
import { useState, type ReactNode } from "react";
import { api } from "../source";
import type { AllocRow } from "../types";
import type { EngineState } from "../useEngine";
import { MODE_LABEL, effectText, rangeText, statusClass, statusLabel, weightText } from "../allocText";

const sol = (x: number) => `${x >= 0 ? "+" : ""}${x.toFixed(3)}`;

function Row({ r }: { r: AllocRow }) {
  return (
    <tr data-testid="alloc-row">
      <td><b>{r.name}</b>{r.sharedWith.length > 0 && <span className="hint" title="These lanes keep buying the same coins, so they share one allocation"> shares with {r.sharedWith.join(", ")}</span>}</td>
      <td>{weightText(r.weight)}</td>
      <td><span className={`chip ${statusClass(r.status)}`}>{statusLabel(r.status)}</span> {r.reason}</td>
      <td>{r.trades}</td>
      <td>{rangeText(r.ciLowPct, r.ciHighPct)}</td>
      <td>{effectText(r)}</td>
      <td>{r.byMode.map((m) => `${MODE_LABEL[m.mode] ?? m.mode} ${weightText(m.weight)}`).join(", ")}</td>
    </tr>
  );
}

/** Dashboard widget: the lane with the best lower end of its 95% range, and the weight of every lane. */
export function ChampionCard({ engine, openSettings }: { engine: EngineState; openSettings: () => void }) {
  const a = engine.lanes?.allocator;
  const c = a?.champion;
  return (
    <section className="card" data-testid="champion-card">
      <h3>Best strategy right now <span className="hint">{a?.demo ? "DEMO data. " : ""}paper only, picked by the lower end of the 95% range</span></h3>
      {!a ? (
        <div className="empty">Waiting for the first lane update from the engine.</div>
      ) : !a.enabled ? (
        <div className="empty">
          The allocator is off, so every lane trades its own size. {" "}
          <button className="btn ghost small" onClick={openSettings}>Open the settings</button>
        </div>
      ) : (
        <>
          {c ? (
            <div className="kvrows" data-testid="champion-stats">
              <div><span className="k">Lane</span><b>{c.name} {c.proven ? "" : "(leading so far, not proven)"}</b></div>
              <div><span className="k">Trades and win rate</span><b>{c.trades} trades, {c.winRatePct.toFixed(0)}% won</b></div>
              <div><span className="k">Net P&amp;L after fees</span><b className={c.netPnlSol >= 0 ? "lab-pos" : "lab-neg"}>{sol(c.netPnlSol)} SOL</b></div>
              <div><span className="k">Mean return per trade</span><b>{c.meanRetPct >= 0 ? "+" : ""}{c.meanRetPct.toFixed(1)}%, 95% range {rangeText(c.ciLowPct, c.ciHighPct)}</b></div>
              <div><span className="k">Profit factor</span><b>{c.profitFactor == null ? "n/a" : c.profitFactor.toFixed(2)}</b></div>
              <div><span className="k">Weight now</span><b>{weightText(c.weight)} in {MODE_LABEL[a.mode] ?? a.mode} mode</b></div>
            </div>
          ) : (
            <div className="empty">No lane has 10 closed trades yet, so there is no best strategy to name. Every lane keeps trading at least {a.floorPct}% of its size until it has {a.minTrades}.</div>
          )}
          {c && <p className="lab-note">{c.text}</p>}
          <h4>Weight of every lane, market mode now: {MODE_LABEL[a.mode] ?? a.mode}</h4>
          <div className="lab-table">
            <table className="plain" data-testid="alloc-table">
              <thead>
                <tr className="lab-head"><th>Lane</th><th>Weight</th><th>Why</th><th>Trades</th><th>95% range of the mean</th><th>What it may do</th><th>Weight by market mode</th></tr>
              </thead>
              <tbody>{a.rows.map((r) => <Row key={r.lane} r={r} />)}</tbody>
            </table>
          </div>
          <p className="lab-note">
            A lane starts at {a.floorPct}% of its size and keeps trading while it explores. A lane whose whole range is above 0 after {a.minTrades} trades gets its full size; one whose whole range is below 0 goes back to the minimum or is paused. Lanes that keep buying the same coins share one allocation. Weights are kept for each market mode and change after every closed trade.
          </p>
        </>
      )}
    </section>
  );
}

/** A small ⓘ button with its own explanation. */
function Tip({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="info inline-i" aria-expanded={open} aria-label={`Explain ${label}`} onClick={() => setOpen(!open)}>i</button>
      {open && <div className="explain" style={{ borderRadius: 10, border: "1px solid var(--line)", marginTop: 6 }}>{children}</div>}
    </>
  );
}

/** Settings > Strategy Lab > Allocator: on or off, the exploration floor, and the trades a lane needs before it is judged. */
export function AllocatorSettings({ engine }: { engine: EngineState }) {
  const a = engine.lanes?.allocator;
  const [note, setNote] = useState("");
  const [floor, setFloor] = useState<string | null>(null);
  const [min, setMin] = useState<string | null>(null);
  const send = async (cmd: string) => {
    try {
      setNote(await api.learning(cmd));
    } catch (e) {
      setNote(`Could not send: ${String(e)}`);
    }
  };
  const on = a?.enabled ?? true;
  return (
    <div data-testid="allocator-settings">
      <h4>Allocator</h4>
      <p className="acc-blurb">
        The allocator gives each paper lane a weight from how its trades did after fees, for each market mode, and uses it to scale the size and the open positions of that lane. It never goes above a lane's own size and never touches real money.
      </p>
      <div className="rows">
        <div className="row">
          <span className="l">Allocator on<Tip label="Allocator on">
            <p>Switches the allocator on or off. On: lanes that are winning keep their full size, lanes that lose are cut back, and new lanes explore at a small size until they have enough trades. Off: every lane trades its own configured size, as before. Default: on. It only changes paper trades.</p>
          </Tip></span>
          <span className="r">
            <button className="btn ghost small" aria-pressed={on} onClick={() => send(`alloc-set:enabled:${on ? "off" : "on"}`)}>{on ? "On" : "Off"}</button>
          </span>
        </div>
        <div className="row">
          <span className="l">Exploration floor (%)<Tip label="Exploration floor">
            <p>The smallest share of its size a lane keeps while it is new or losing, so it keeps getting trades and can prove itself. The size never drops under the smallest amount that passes the fee check, and a lane that is exploring keeps at least half of its open slots. Default: 5. Higher explores more, lower puts less paper money on unproven lanes.</p>
          </Tip></span>
          <span className="r">
            <input type="number" min={1} max={50} step={1} aria-label="Exploration floor in percent" value={floor ?? String(a?.floorPct ?? 5)} onChange={(e) => setFloor(e.target.value)} style={{ width: 70 }} />{" "}
            <button className="btn small" onClick={() => send(`alloc-set:floor:${floor ?? a?.floorPct ?? 5}`)}>Save</button>
          </span>
        </div>
        <div className="row">
          <span className="l">Trades before a lane is judged<Tip label="Trades before a lane is judged">
            <p>How many closed paper trades a lane needs, overall and in each market mode, before the allocator calls it a winner or a loser. Until then it is exploring. Higher is safer because a lucky streak is less likely to fool it, but it takes longer. Default: 30. Allowed 10 to 500.</p>
          </Tip></span>
          <span className="r">
            <input type="number" min={10} max={500} step={5} aria-label="Trades before a lane is judged" value={min ?? String(a?.minTrades ?? 30)} onChange={(e) => setMin(e.target.value)} style={{ width: 70 }} />{" "}
            <button className="btn small" onClick={() => send(`alloc-set:min:${min ?? a?.minTrades ?? 30}`)}>Save</button>
          </span>
        </div>
        <div className="row">
          <span className="l">Count recent trades more<Tip label="Count recent trades more">
            <p>Off: every trade a lane ever made counts the same. On: a trade counts half as much after 150 newer ones, so a lane that stops working is cut back sooner, but verdicts are less certain. Default: off, because it has only been tried on made up trades so far.</p>
          </Tip></span>
          <span className="r">
            <button className="btn ghost small" aria-pressed={!!a?.halfLifeTrades} onClick={() => send(`alloc-set:halfLife:${a?.halfLifeTrades ? 0 : 150}`)}>{a?.halfLifeTrades ? "On" : "Off"}</button>
          </span>
        </div>
      </div>
      {note && <p className="hint-saved">{note}</p>}
    </div>
  );
}

/** Settings > Strategy Lab > Trades per day: the soft goal, the exploration budget and its reverts (paper only). */
export function ExploreSettings({ engine, hideTarget }: { engine: EngineState; hideTarget?: boolean }) {
  const f = engine.flow;
  const [note, setNote] = useState("");
  const [target, setTarget] = useState<string | null>(null);
  const send = async (cmd: string) => {
    try {
      setNote(await api.learning(cmd));
    } catch (e) {
      setNote(`Could not send: ${String(e)}`);
    }
  };
  const steps = (f?.lanes ?? []).filter((l) => l.explore.length > 0);
  return (
    <div data-testid="explore-settings">
      <h4>{hideTarget ? "Exploration budget" : "Trades per day and exploration"}</h4>
      <p className="acc-blurb">
        Paper trading needs volume to learn from. The target is a soft goal for all lanes together: the allocator gives lanes that are still exploring all their open slots while the last day is under half the goal, and the exploration budget only looks at lanes while the goal is not met. Nothing here changes a risk limit, and nothing here runs in live mode.
      </p>
      <div className="rows">
        {!hideTarget && <div className="row">
          <span className="l">Target trades per day<Tip label="Target trades per day">
            <p>A soft goal for paper trades across all lanes in 24 hours. It is not a limit and not a quota: no trade is made just to reach it. Default: 30. Allowed 1 to 500.</p>
          </Tip></span>
          <span className="r">
            <input type="number" min={1} max={500} step={1} aria-label="Target trades per day" value={target ?? String(f?.target ?? 30)} onChange={(e) => setTarget(e.target.value)} style={{ width: 70 }} />{" "}
            <button className="btn small" onClick={() => send(`target-set:${target ?? f?.target ?? 30}`)}>Save</button>
          </span>
        </div>}
        <div className="row">
          <span className="l">Exploration budget<Tip label="Exploration budget">
            <p>If a lane makes no trade for {f?.exploreIdleHours ?? 6} hours while the goal is not met, the learning loop may loosen that lane's most-blocking entry gate by one step ({f?.exploreStepPct ?? 5}% of its shipped value), at most once an hour, never past the usual 20% limit. It never touches Scam Shield, sizes or loss limits. Every step is logged and can be reverted. When the lane trades again no more steps are taken and normal learning goes on. Paper mode only.</p>
          </Tip></span>
          <span className="r">
            <button className="btn ghost small" aria-pressed={f?.exploreEnabled ?? true} onClick={() => send(`explore-set:${f?.exploreEnabled ? "off" : "on"}`)}>{f?.exploreEnabled ? "On" : "Off"}</button>
          </span>
        </div>
      </div>
      {steps.length === 0 ? <p className="hint">No exploration step is in force.</p> : (
        <div data-testid="explore-steps">
          {steps.map((l) => (
            <div className="row" key={l.lane}>
              <span className="l"><b>{l.name}</b>: {l.explore.map((c) => `${c.label} ${c.before} to ${c.after}`).join("; ")}</span>
              <span className="r"><button className="btn ghost small" onClick={() => send(`explore-revert:${l.lane}`)}>Revert</button></span>
            </div>
          ))}
          <button className="btn ghost small" onClick={() => send("explore-revert:all")}>Revert all exploration steps</button>
        </div>
      )}
      {note && <p className="hint-saved">{note}</p>}
    </div>
  );
}
