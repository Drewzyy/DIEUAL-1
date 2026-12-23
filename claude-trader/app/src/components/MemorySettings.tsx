import { useEffect, useState } from "react";
import { api, isTauri } from "../source";
import type { MemView } from "../memoryTypes";

/** Settings for Time Travel and the pattern memory (Settings, Stocks). Saved with the same stocks-config command as the other stock options. */
export function MemorySettings() {
  const [v, setV] = useState<MemView | null>(null);
  const [msg, setMsg] = useState("");
  const [speed, setSpeed] = useState("60");
  const load = () => api.learning("stocks-memory-view").then((t) => { const j = JSON.parse(t) as MemView; setV(j); setSpeed(String(j.settings.timeTravel.speed)); }).catch(() => {});
  useEffect(() => { if (isTauri()) void load(); }, []);
  const send = async (patch: object) => {
    try {
      setMsg(await api.learning(`stocks-config:${JSON.stringify(patch)}`));
      await load();
    } catch (e) {
      setMsg(e instanceof Error ? e.message : String(e));
    }
  };
  const tt = v?.settings.timeTravel;
  const mem = v?.settings.memory;
  const sw = (label: string, on: boolean, f: (b: boolean) => object) => (
    <label className="switch"><input type="checkbox" role="switch" aria-label={label} checked={on} onChange={(e) => void send(f(e.target.checked))} /><span className="track" aria-hidden="true" /></label>
  );
  return (
    <div className="field" data-anchor="timetravel" style={{ marginTop: 14 }}>
      <div className="lblrow"><b>Time Travel and pattern memory</b></div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Time Travel after hours</span><span className="s-ctl">{sw("Time Travel", tt?.enabled ?? true, (b) => ({ timeTravel: { enabled: b } }))}</span></div>
        <div className="s-help">When the US market is closed (and Stocks is on), the app replays past trading days through the same strategies, fees and fill rules, in a separate replay ledger. It never touches your paper balance, the top bar or the 100 trade review. It stops 30 minutes before the open. With extended hours trading on, it waits for the whole extended day: it runs only between 8:00 pm and 4:00 am New York time and on weekends.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Replay speed (times real time)</span><span className="s-ctl"><input aria-label="Replay speed" style={{ width: 80 }} value={speed} onChange={(e) => setSpeed(e.target.value)} onBlur={() => { const n = Number(speed); if (Number.isFinite(n)) void send({ timeTravel: { speed: n } }); }} /></span></div>
        <div className="s-help">1 to 600. At 60, one replayed minute takes one second, so a day takes about 6 and a half minutes. Lower is lighter on the laptop.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Pause on battery</span><span className="s-ctl">{sw("Pause on battery", tt?.pauseOnBattery ?? true, (b) => ({ timeTravel: { pauseOnBattery: b } }))}</span></div>
        <div className="s-help">On: Time Travel and history loading wait until the laptop is plugged in. If the app cannot tell, it counts as plugged in.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Pattern memory</span><span className="s-ctl">{sw("Pattern memory", mem?.enabled ?? true, (b) => ({ memory: { enabled: b } }))}</span></div>
        <div className="s-help">Loads years of SPY and QQQ history after hours (free Alpaca data), stores it as compact scenarios, and compares the market now with the past. Needs your Alpaca keys.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Let the strategies consult the pattern vote</span><span className="s-ctl">{sw("Pattern vote", mem?.vote ?? true, (b) => ({ memory: { vote: b } }))}</span></div>
        <div className="s-help">The vote is always computed and shown. It changes paper trade sizes only after a weekly check on the lane trades of replayed days, after costs, says it clearly helps. Until then it stays in shadow.</div>
      </div>
      <div className="s-item">
        <div className="s-head"><span className="s-label">Years of history to keep</span><span className="s-ctl"><input aria-label="Years of history" style={{ width: 80 }} defaultValue={mem?.retentionYears ?? 10} key={mem?.retentionYears} onBlur={(e) => { const n = Number(e.target.value); if (Number.isFinite(n)) void send({ memory: { retentionYears: n } }); }} /></span></div>
        <div className="s-help">1 to 15. Ten years of SPY and QQQ is roughly 60 to 150 MB on disk and about 40 MB of memory. Older days are deleted.</div>
      </div>
      {msg && <div className="note" role="status">{msg}</div>}
    </div>
  );
}
