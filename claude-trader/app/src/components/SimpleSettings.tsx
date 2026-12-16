import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { api } from "../source";
import type { Config } from "../types";
import type { EngineState } from "../useEngine";
import { META } from "../settingsMeta";
import { TipsPage } from "../tips/Tips";
import { command, confirmBody, confirmTitle, lossLimitHelp, needsConfirm, OFF_STILL_ON, PAPER_NOTE } from "../riskText";
import { LowPowerSwitch } from "./LowPower";
import { About, Appearance, Connections, Info, StartupBrowser } from "./settingsParts";
import Connectors from "./Connectors";
import { FollowedSettings } from "./XMonitor";
import { StorageSection } from "./Storage";
import { StocksConnections } from "./StocksSettings";
import { LEARNING_MODE_HELP, LearningModeInfo, LearningModeSwitch } from "./LearningStage";

export interface Jump {
  anchor: string;
  lane?: string;
  nonce: number;
}

function metaBody(path: string): ReactNode {
  const m = META[path];
  if (!m) return <p>No explanation written yet for this setting.</p>;
  return (
    <>
      <p><b>What it does.</b> {m.what}</p>
      <p><b>A good value.</b> {m.good}</p>
      <p><b>How to set it.</b> {m.how}</p>
    </>
  );
}

/** One line in the Simple view: a name, its control, a one-line explanation and its ⓘ. */
function Item({ anchor, label, help, info, children }: { anchor: string; label: string; help: ReactNode; info: ReactNode; children?: ReactNode }) {
  return (
    <div className="s-item" data-anchor={anchor}>
      <div className="s-head">
        <span className="s-label">{label}</span>
        <Info label={label}>{info}</Info>
        <span className="s-ctl">{children}</span>
      </div>
      <div className="s-help">{help}</div>
    </div>
  );
}

function Card({ title, anchor, children }: { title: string; anchor?: string; children: ReactNode }) {
  return (
    <section className="card s-card" data-anchor={anchor}>
      <h2>{title}</h2>
      {children}
    </section>
  );
}

/** A closed-by-default block inside a card. It opens by itself when a search result points into it. */
function Disclosure({ anchor, title, summary, jump, children }: { anchor: string; title: string; summary: string; jump: Jump | null; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (jump && jump.anchor === anchor) setOpen(true);
  }, [jump, anchor]);
  return (
    <div className="s-disc" data-anchor={anchor}>
      <button className="s-disc-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span>{title}</span>
        <span className="sum">{summary}</span>
        <span className="chev" aria-hidden="true">&#9656;</span>
      </button>
      {open && <div className="s-disc-body">{children}</div>}
    </div>
  );
}

// ------------------------------------------------------------------ the daily loss limit

function DailyLoss({ config, onConfig }: { config: Config; onConfig: (c: Config) => void }) {
  const on = config.risk.dailyLossLimitEnabled !== false;
  const pct = config.risk.dailyLossLimitPct;
  const paper = config.mode !== "live";
  const [ask, setAsk] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const send = async (turningOn: boolean, confirmed: boolean) => {
    try {
      const r = await api.setDailyLoss(command(turningOn, confirmed));
      if (r !== "saved") throw new Error(r.startsWith("needs-confirm") ? "Please confirm first." : r);
      onConfig({ ...config, risk: { ...config.risk, dailyLossLimitEnabled: turningOn } } as Config);
      setMsg({ ok: true, text: turningOn ? "Saved. The daily loss limit is on." : "Saved. The daily loss limit is off." });
    } catch (e) {
      setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) });
    }
  };
  const flip = (turningOn: boolean) => {
    if (needsConfirm(config.mode, turningOn)) setAsk(true);
    else send(turningOn, false);
  };
  return (
    <Item
      anchor="dailyloss"
      label="Daily loss limit"
      help={<>{lossLimitHelp(on, pct, config.mode)} {paper && <span className="paper-note">{PAPER_NOTE}</span>}</>}
      info={
        <>
          {metaBody("risk.dailyLossLimitPct")}
          <p><b>The switch.</b> It turns only this stop on or off, for every lane, and it applies at once. {OFF_STILL_ON}</p>
          <p><b>Where it is written down.</b> Each change is logged in the activity feed and in your Obsidian Situations notes.</p>
        </>
      }
    >
      <b className={on ? "" : "neg"}>{on ? `${pct}%` : "Off"}</b>
      <label className="switch" title={on ? "Turn the daily loss limit off" : "Turn the daily loss limit on"}>
        <input type="checkbox" role="switch" aria-label="Daily loss limit" checked={on} onChange={(e) => flip(e.target.checked)} data-testid="loss-switch" />
        <span className="track" aria-hidden="true" />
      </label>
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role="status" style={{ flexBasis: "100%" }}>{msg.text}</div>}
      {ask && (
        <div className="kill-overlay" role="dialog" aria-modal="true" aria-labelledby="loss-confirm-title" data-testid="loss-confirm">
          <div className="kill-dialog">
            <h2 id="loss-confirm-title">{confirmTitle()}</h2>
            {confirmBody(pct).map((t) => <p key={t}>{t}</p>)}
            <div className="kill-actions">
              <button className="kill-btn" onClick={() => { setAsk(false); send(false, true); }}>Turn it off</button>
              <button className="kill-cancel" onClick={() => setAsk(false)} autoFocus>Keep it on</button>
            </div>
          </div>
        </div>
      )}
    </Item>
  );
}

// ------------------------------------------------------------------ paper: take every trade

function PaperMax({ config, onConfig }: { config: Config; onConfig: (c: Config) => void }) {
  const on = config.paper.maxLearning !== false;
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  if (config.mode === "live") return null; // paper only: live mode keeps every limit
  const flip = async (turningOn: boolean) => {
    try {
      const r = await api.setPaperMaxLearning(turningOn ? "on" : "off");
      if (r !== "saved") throw new Error(r);
      onConfig({ ...config, paper: { ...config.paper, maxLearning: turningOn } } as Config);
      setMsg({ ok: true, text: turningOn ? "Saved. Practice mode takes every trade it can." : "Saved. The normal daily limits are back on." });
    } catch (e) {
      setMsg({ ok: false, text: String(e instanceof Error ? e.message : e) });
    }
  };
  return (
    <Item
      anchor="papermax"
      label="Paper: take every trade it can (no daily loss or trade limits)"
      help={on ? "On. Practice mode keeps trading after losses and tests many strategies on the same coin, so it learns faster. Pretend money only." : "Off. Practice mode follows the normal daily limits."}
      info={metaBody("paper.maxLearning")}
    >
      <b className={on ? "" : "neg"}>{on ? "On" : "Off"}</b>
      <label className="switch" title={on ? "Turn it off to bring the daily limits back" : "Turn it on to take every trade"}>
        <input type="checkbox" role="switch" aria-label="Paper: take every trade it can" checked={on} onChange={(e) => flip(e.target.checked)} data-testid="papermax-switch" />
        <span className="track" aria-hidden="true" />
      </label>
      {msg && <div className={`result ${msg.ok ? "ok" : "bad"}`} role="status" style={{ flexBasis: "100%" }}>{msg.text}</div>}
    </Item>
  );
}

// ------------------------------------------------------------------ target trades per day

function Target({ config, engine }: { config: Config; engine: EngineState }) {
  const current = engine.flow?.target ?? config.learning.explore.targetTradesPerDay;
  const [text, setText] = useState<string | null>(null);
  const [note, setNote] = useState("");
  const save = async () => {
    try {
      setNote(await api.learning(`target-set:${text ?? current}`));
    } catch (e) {
      setNote(`Could not send: ${String(e)}`);
    }
  };
  return (
    <Item
      anchor="target"
      label="Target trades per day"
      help="A soft goal for pretend trades in a day. Nothing is bought just to reach it."
      info={
        <>
          <p><b>What it does.</b> A soft goal for paper trades across all lanes in 24 hours. It is not a limit and not a quota: no trade is made just to reach it. While the goal is not met, lanes that are still exploring get all their open slots, and the exploration budget may look at quiet lanes.</p>
          <p><b>A good value.</b> 30. Allowed 1 to 500.</p>
          <p><b>How to set it.</b> Type a whole number and press Save.</p>
        </>
      }
    >
      <input type="number" min={1} max={500} step={1} aria-label="Target trades per day" value={text ?? String(current)} onChange={(e) => setText(e.target.value)} style={{ width: 76 }} />
      <button className="btn small" onClick={save}>Save</button>
      {note && <div className="hint-saved" style={{ flexBasis: "100%" }}>{note}</div>}
    </Item>
  );
}

// ------------------------------------------------------------------ the page

export default function SimpleSettings({ config, engine, onConfig, replay, jump }: { config: Config; engine: EngineState; onConfig: (c: Config) => void; replay: () => void; jump: Jump | null }) {
  const killed = !!engine.kill?.killed;
  const r = config.risk;
  return (
    <div className="simple" data-testid="simple-settings">
      <Card title="Trading" anchor="trading">
        <Item anchor="mode" label="Mode" help="Paper means pretend money. Live trading is locked." info={metaBody("mode")}>
          <span className="chip picked">{config.mode === "paper" ? "Paper" : "Live"}</span>
        </Item>
        <Item
          anchor="tradesize"
          label="Trade size"
          help={`Each trade uses about ${r.maxPctBankrollPerTrade}% of your pretend balance, kept between these amounts.`}
          info={
            <>
              <p><b>What it does.</b> How much SOL one trade uses. The app works it out from your balance, then keeps it between the smallest and the largest amount. After a loss the next trade is never bigger, and after 3 wins in a row the next one is half size.</p>
              <p><b>A good value.</b> {r.minTradeSol} to {r.maxTradeSol} SOL. Small trades keep a bad streak cheap.</p>
              <p><b>How to set it.</b> The numbers come from config.json. The learning feature can never raise them. Fine detail is in Advanced, Risk, fees and paper fills.</p>
            </>
          }
        >
          <b>{r.minTradeSol} to {r.maxTradeSol} SOL</b>
        </Item>
        <DailyLoss config={config} onConfig={onConfig} />
        <PaperMax config={config} onConfig={onConfig} />
        <Item
          anchor="killswitch"
          label="Kill switch"
          help="The red button at the top stops all trading and sells everything. Ctrl+Shift+K does the same."
          info={
            <>
              <p><b>What it does.</b> Stops all trading at once: no new buys, and every open position is sold now. It stays on, even after a restart, until you press Resume trading and confirm.</p>
              <p><b>A good value.</b> Off, unless something looks wrong.</p>
              <p><b>How to set it.</b> Use the red button at the top of the app. This line only shows the state.</p>
            </>
          }
        >
          <b className={killed ? "neg" : "pos"} data-testid="kill-status">{killed ? "On, trading stopped" : "Off"}</b>
        </Item>
        <Target config={config} engine={engine} />
        {config.mode !== "live" && (
          <Item anchor="learningmode" label="Learning mode" help={LEARNING_MODE_HELP} info={<LearningModeInfo />}>
            <LearningModeSwitch engine={engine} />
          </Item>
        )}
      </Card>

      <Card title="Look and updates" anchor="looks">
        <div className="s-item" data-anchor="appearance">
          <div className="s-head">
            <span className="s-label">Appearance</span>
            <Info label="Appearance">
              <p><b>What it does.</b> Chooses light colors, dark colors, or whatever your computer uses. It only changes colors on this device and does not affect trading.</p>
              <p><b>A good value.</b> System.</p>
            </Info>
            <span className="s-ctl"><Appearance /></span>
          </div>
          <div className="s-help">Light, dark or follow the computer.</div>
        </div>
        <div className="s-item" data-anchor="lowpower">
          <div className="s-head">
            <span className="s-label">Low power when hidden</span>
            <Info label="Low power when hidden">
              <p><b>What it does.</b> When the window is minimized or hidden, the app stops redrawing the screen, the clock and the charts, and the engine sends the screen only what matters (kill switch, positions, extension). Trading, the Chrome extension and notifications keep running exactly the same.</p>
              <p><b>A good value.</b> On. It saves battery and keeps the computer cool while you work in other windows. When you come back the screen catches up at once.</p>
            </Info>
            <span className="s-ctl"><LowPowerSwitch /></span>
          </div>
          <div className="s-help">Saves battery while the window is minimized. Trading is not affected.</div>
        </div>
        <div data-anchor="updates">
          <About />
        </div>
      </Card>

      <Card title="Connections" anchor="connections">
        <div className="s-item" data-anchor="helius">
          <div className="s-help" style={{ marginBottom: 4 }}>The Helius key gives the app a steadier line to Solana. A free key is enough.</div>
          <Connections engine={engine} part="key" />
        </div>
        <div className="s-item" data-anchor="extension">
          <h3 className="s-sub">Chrome extension <span className="hint">optional</span></h3>
          <div className="s-help">Adds a side panel and a coin check to the pages you browse. Pair it once with a code.</div>
          <StartupBrowser engine={engine} part="simple" />
        </div>
        <Disclosure anchor="stocks" title="Stocks (Alpaca, Finnhub, SEC email)" summary="Paper trading US stocks and ETFs" jump={jump}>
          <StocksConnections engine={engine} />
        </Disclosure>
        <Disclosure anchor="connectors" title="Obsidian, Discord and webhook" summary="Optional links to other apps" jump={jump}>
          <p className="acc-blurb">Optional links to other apps. They only copy facts the app has really recorded. Nothing here can place a trade.</p>
          <Connectors />
        </Disclosure>
      </Card>

      <Card title="Followed X accounts" anchor="followed-card">
        <FollowedSettings engine={engine} title={false} />
      </Card>

      <Card title="Data folder" anchor="datafolder">
        <StorageSection compact openPositions={engine.positions.filter((p) => p.state !== "CLOSED" && !p.replay).length} />
      </Card>

      <Card title="Tips and help" anchor="tips-card">
        <Disclosure anchor="tips" title="Tips, glossary and walkthrough" summary="Plain explanations" jump={jump}>
          <TipsPage config={config} replay={replay} />
        </Disclosure>
      </Card>
    </div>
  );
}
