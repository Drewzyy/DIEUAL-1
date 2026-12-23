// Learning mode (paper curriculum): the "Learning stage" dashboard card, the Simple switch and the Advanced fields.
// Nothing here can place a trade. It only starts the paper bot loose so it gets many trades to learn from, then lets it get pickier.
import { useEffect, useState } from "react";
import { api } from "../source";
import { useVisible } from "../useVisible";
import type { CurriculumView, ResourceUse } from "../types";
import type { EngineState } from "../useEngine";
import { LEARNING_HELP, averagePerDay, barHeights, changeText, qualityText, resourceLine, stage, strictnessText } from "../curriculumText";
import { Info } from "./settingsParts";

const sol = (x: number) => `${x >= 0 ? "+" : ""}${x.toFixed(3)}`;

function Bars({ days }: { days: CurriculumView["perDay"] }) {
  const h = barHeights(days.map((d) => d.learning + d.main), 0);
  const hl = barHeights(days.map((d) => d.learning), Math.max(1, ...days.map((d) => d.learning + d.main)));
  return (
    <div className="ls-bars" role="img" aria-label={`Trades per day for the last ${days.length} days. Average ${averagePerDay(days)} learning trades on the days it traded.`} data-testid="ls-bars">
      {days.map((d, i) => (
        <div key={d.day} className="ls-bar" title={`${d.day}: ${d.learning} learning trades, ${d.main} trades in the other lanes`}>
          <div className="ls-col" style={{ height: `${h[i]}%` }}>
            <div className="ls-main" style={{ height: h[i] ? `${((h[i] - hl[i]) / h[i]) * 100}%` : "0%" }} />
            <div className="ls-learn" style={{ height: h[i] ? `${(hl[i] / h[i]) * 100}%` : "0%" }} />
          </div>
        </div>
      ))}
    </div>
  );
}

export function LearningStageCard({ engine }: { engine: EngineState }) {
  const v = engine.curriculum;
  const [note, setNote] = useState("");
  const send = async (cmd: string) => {
    try {
      setNote(await api.learning(cmd));
    } catch (e) {
      setNote(`Could not send: ${String(e instanceof Error ? e.message : e)}`);
    }
  };
  return (
    <section className="card" data-testid="learning-stage-card" id="learning-stage">
      <h3>Learning stage <span className="hint">{v?.demo ? "DEMO data. " : ""}paper only, pretend money</span></h3>
      {!v ? (
        <div className="empty">Waiting for the first update from the engine.</div>
      ) : !v.active ? (
        <div className="empty">
          {v.enabled ? "Learning mode is off in live mode." : "Learning mode is switched off, so every lane uses its shipped settings."}{" "}
          {!v.enabled && <button className="btn small" onClick={() => send("lm-on")}>Switch it on</button>}
          {note && <div className="hint-saved">{note}</div>}
        </div>
      ) : (
        <>
          <div className="ls-stage">
            <span className="chip picked" data-testid="ls-stage-name">{stage(v).name}</span>
            <span className="ls-steps" aria-label={`Step ${stage(v).step} of ${stage(v).of}`}>
              {Array.from({ length: stage(v).of }, (_, i) => <i key={i} className={i < stage(v).step ? "on" : ""} />)}
            </span>
            <span className="hint">Starts loose to learn fast, then gets pickier as it learns.</span>
          </div>
          <div className="kvrows" data-testid="ls-stats">
            <div><span className="k">Trades collected</span><b>{v.tradesCollected} ({v.tradesToday} today, up to {v.capPerHour} an hour)</b></div>
            <div><span className="k">Strictness</span><b>{strictnessText(v.strictness)}</b></div>
            <div><span className="k">Model quality</span><b>{qualityText(v.auc, v.modelN)}</b></div>
            <div><span className="k">Learning P&amp;L</span><b className={v.explorerPnlSol >= 0 ? "lab-pos" : "lab-neg"}>{sol(v.explorerPnlSol)} SOL, {v.explorerWinPct.toFixed(0)}% won (not in the main profit and loss)</b></div>
          </div>
          <h4>What it has learned so far</h4>
          {v.top.length ? (
            <ul className="ls-list" data-testid="ls-top">{v.top.map((f) => <li key={f.label}>{f.text}</li>)}</ul>
          ) : (
            <p className="lab-note">Nothing yet. It needs a few hundred judged coins before it says what seems to matter.</p>
          )}
          <h4>Next step</h4>
          <p className="lab-note" data-testid="ls-next">{v.nextStep}{v.lastRefit ? ` ${v.lastRefit.text}` : ""}</p>
          <h4>Trades per day <span className="hint"><i className="ls-key learn" /> learning <i className="ls-key main" /> other lanes</span></h4>
          <Bars days={v.perDay} />
          {v.changes.length > 0 && (
            <>
              <h4>Changes it made</h4>
              <ul className="ls-list" data-testid="ls-changes">
                {v.changes.slice(0, 4).map((c) => (
                  <li key={c.id}>
                    {changeText(c)}{c.status === "undone" ? " (undone)" : ""}. {c.why}{" "}
                    {c.status === "applied" && <button className="btn ghost small" onClick={() => send(`lm-undo:${c.id}`)}>Undo</button>}
                  </li>
                ))}
              </ul>
            </>
          )}
          {note && <div className="hint-saved">{note}</div>}
        </>
      )}
    </section>
  );
}

/** The one Simple setting: a switch with one line of help. */
export function LearningModeSwitch({ engine }: { engine: EngineState }) {
  const v = engine.curriculum;
  const on = v ? v.enabled : true;
  const [msg, setMsg] = useState("");
  const flip = async (next: boolean) => {
    try {
      setMsg(await api.learning(next ? "lm-on" : "lm-off"));
    } catch (e) {
      setMsg(String(e instanceof Error ? e.message : e));
    }
  };
  return (
    <>
      <b>{on ? "On" : "Off"}</b>
      <label className="switch" title={on ? "Turn learning mode off" : "Turn learning mode on"}>
        <input type="checkbox" role="switch" aria-label="Learning mode" checked={on} onChange={(e) => flip(e.target.checked)} data-testid="learning-switch" />
        <span className="track" aria-hidden="true" />
      </label>
      {msg && <div className="hint-saved" style={{ flexBasis: "100%" }}>{msg}</div>}
    </>
  );
}

export const LEARNING_MODE_HELP = LEARNING_HELP;

export function LearningModeInfo() {
  return (
    <>
      <p><b>What it does.</b> The bot makes very few trades on the real market, so it cannot learn anything. In paper mode, learning mode adds a small lane that takes many tiny pretend trades on coins that pass only the hard safety checks, and it loosens the picky entry rules of every lane a little. Each entry, and a sample of the coins turned away, is judged by the same simple exit (sell at +50%, stop at -30%, or after 5 minutes) and teaches a small model what seems to matter. As the model proves itself on trades it never saw, the rules tighten again step by step.</p>
      <p><b>What it never touches.</b> The safety checks (mint and freeze authority, rug warnings, blacklisted creators, mayhem coins, bundles), the trade size, the fees and the loss limits. It does nothing in live mode.</p>
      <p><b>A good value.</b> On.</p>
      <p><b>How to set it.</b> Use the switch. Every change it makes is listed on the Learning stage card with an Undo button.</p>
    </>
  );
}

/** Settings > Advanced: the numbers behind learning mode, and the Resource use line. */
export function LearningModeAdvanced({ engine }: { engine: EngineState }) {
  const s = engine.curriculum?.settings;
  const [f, setF] = useState<{ start: string; cap: string; refit: string; loose: string; bounds: string } | null>(null);
  const [msg, setMsg] = useState("");
  useEffect(() => {
    if (s && !f) setF({ start: String(s.startStrictness), cap: String(s.capPerHour), refit: String(s.refitEvery), loose: String(s.looseFactor), bounds: s.looseBounds });
  }, [s, f]);
  const save = async () => {
    if (!f) return;
    try {
      setMsg(await api.learning(`lm-save:${JSON.stringify({ startStrictness: Number(f.start), capPerHour: Number(f.cap), refitEvery: Number(f.refit), looseFactor: Number(f.loose), looseBounds: f.bounds })}`));
    } catch (e) {
      setMsg(String(e instanceof Error ? e.message : e));
    }
  };
  if (!f) return <p className="acc-blurb">Waiting for the engine.</p>;
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });
  return (
    <div className="set-list" data-anchor="learningmode" data-testid="learning-mode-advanced">
      <div className="s-item"><div className="s-head"><span className="s-label">Starting strictness</span><Info label="Starting strictness"><p><b>What it does.</b> How loose the soft entry rules are when learning starts. 0 is the loosest, 1 is the shipped rules. It only takes effect before the first refit has moved the dial.</p><p><b>A good value.</b> 0.3.</p></Info><span className="s-ctl"><input type="number" min={0} max={1} step={0.05} aria-label="Starting strictness" value={f.start} onChange={set("start")} style={{ width: 76 }} /></span></div></div>
      <div className="s-item"><div className="s-head"><span className="s-label">Learning trades per hour, at most</span><Info label="Learning trades per hour"><p><b>What it does.</b> The most pretend trades the explorer lane may open in any hour.</p><p><b>A good value.</b> 12, which is about 290 a day. Allowed 1 to 120.</p></Info><span className="s-ctl"><input type="number" min={1} max={120} step={1} aria-label="Learning trades per hour" value={f.cap} onChange={set("cap")} style={{ width: 76 }} /></span></div></div>
      <div className="s-item"><div className="s-head"><span className="s-label">Check the model every</span><Info label="Refit interval"><p><b>What it does.</b> After this many closed trades the model is refit on the stored trades and checked on newer trades it never saw. Only that check can move the strictness dial.</p><p><b>A good value.</b> 100 trades. At least 10.</p></Info><span className="s-ctl"><input type="number" min={10} step={10} aria-label="Refit interval in trades" value={f.refit} onChange={set("refit")} style={{ width: 76 }} /> trades</span></div></div>
      <div className="s-item"><div className="s-head"><span className="s-label">How loose it starts</span><Info label="Loose factor"><p><b>What it does.</b> At strictness 0 every soft entry rule is this share of its shipped value looser. 0.6 means a minimum is 60% lower and a maximum 60% higher. Rules listed below use their own value.</p><p><b>A good value.</b> 0.6.</p></Info><span className="s-ctl"><input type="number" min={0} max={0.95} step={0.05} aria-label="How loose it starts" value={f.loose} onChange={set("loose")} style={{ width: 76 }} /></span></div></div>
      <div className="s-item"><div className="s-head"><span className="s-label">Loose value per rule</span><Info label="Loose bounds"><p><b>What it does.</b> Optional. One line per rule, written key=value, for example observation.minScore=30. The value is what the rule is at strictness 0. A value that is stricter than the shipped one is ignored.</p></Info></div><textarea aria-label="Loose value per rule" rows={3} style={{ width: "100%" }} value={f.bounds} onChange={set("bounds")} placeholder="observation.minScore=30" /></div>
      <div className="s-item"><button className="btn small" onClick={save}>Save</button> {msg && <span className="hint-saved">{msg}</span>}</div>
      <ResourceLine />
    </div>
  );
}

/** The "Resource use" line: engine memory, database size and events a second. Read from the engine every 10 seconds. */
export function ResourceLine() {
  const [r, setR] = useState<ResourceUse | null>(null);
  const visible = useVisible();
  useEffect(() => {
    let dead = false;
    const read = async () => {
      try {
        const t = await api.learning("resource-use");
        const j = JSON.parse(t) as ResourceUse;
        if (!dead) setR(j);
      } catch {
        /* the engine is not there (browser mode): the line stays empty */
      }
    };
    if (!visible) return;
    read();
    const id = setInterval(read, 10_000);
    return () => { dead = true; clearInterval(id); };
  }, [visible]);
  return (
    <div className="s-item" data-anchor="resource" data-testid="resource-use">
      <div className="s-head"><span className="s-label">Resource use</span><span className="s-ctl">{r ? resourceLine(r) : "Not available here."}</span></div>
      {r && <div className="s-help">{r.coinsTracked} coins and {r.tradesStored} trades are held in memory. The goal is under 300 MB.</div>}
    </div>
  );
}
