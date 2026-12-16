import { Fragment, useState } from "react";
import { api } from "../source";
import { openSection } from "../nav";
import type { Config, StocksView } from "../types";
import type { EngineState } from "../useEngine";
import { MONEY_NOTE, SETUP_STEPS, ageText, laneLine, moneyChoices, nextStep, num, pct, retPct, reviewProgress, sessionText, stocksStatusLine, usd } from "../stocksText";

const cls = (n: number) => (n < 0 ? "neg" : n > 0 ? "pos" : "");

function Empty({ children }: { children: string }) {
  return <div className="empty">{children}</div>;
}

function Switch({ on, label, onChange, disabled }: { on: boolean; label: string; onChange: (on: boolean) => void; disabled?: boolean }) {
  return (
    <label className="switch" title={disabled ? "Not available" : on ? `Turn ${label} off` : `Turn ${label} on`}>
      <input type="checkbox" role="switch" aria-label={label} checked={on} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span className="track" aria-hidden="true" />
    </label>
  );
}

/** Markets: the Crypto and Stocks switches, Money per market, status, balances and the setup steps. */
export function StocksBar({ engine, config }: { engine: EngineState; config: Config }) {
  const v = engine.stocks;
  const [msg, setMsg] = useState("");
  const send = async (cmd: string) => {
    try {
      setMsg(await api.learning(cmd));
    } catch (e) {
      setMsg(String(e instanceof Error ? e.message : e));
    }
  };
  const cryptoOn = v?.cryptoEnabled ?? true;
  const stocksOn = v?.enabled ?? false;
  const money = moneyChoices(v);
  const step = nextStep(v);
  return (
    <section className="card" data-testid="markets-card">
      <h3>Markets <span className="hint">{MONEY_NOTE}</span></h3>
      <div className="mkt-grid">
        <div className="mkt" data-market="crypto">
          <div className="mkt-head">
            <b>Crypto</b>
            <Switch on={cryptoOn} label="Crypto" onChange={(on) => send(`crypto-market:${on ? "on" : "off"}`)} />
          </div>
          <div className="mkt-money">Money: <span className={`badge ${config.mode === "live" ? "live" : ""}`}>{config.mode === "live" ? "Real" : "Paper"}</span></div>
          <div className="s-help">{cryptoOn ? "Trading new pump.fun coins." : "Off: no new crypto trades. Open ones are still managed."}</div>
        </div>
        <div className="mkt" data-market="stocks">
          <div className="mkt-head">
            <b>Stocks</b>
            <Switch on={stocksOn} label="Stocks" onChange={(on) => send(`stocks-market:${on ? "on" : "off"}`)} />
          </div>
          <div className="mkt-money">
            Money:{" "}
            <span className="seg" role="group" aria-label="Stocks money">
              <button className="btn" aria-pressed="true">{money.paper.label}</button>
              <button className="btn ghost" disabled aria-disabled="true" title={money.real.why} onClick={() => send("stocks-money:real")}>{money.real.label}</button>
            </span>
          </div>
          <div className="s-help">{money.real.why}</div>
        </div>
      </div>
      {stocksOn && v && <StocksSummary v={v} />}
      <div className="s-help" data-testid="stocks-status">{stocksStatusLine(v)}</div>
      {msg && <div className="note" role="status">{msg}</div>}
      {step < 5 && <SetupSteps step={step} />}
    </section>
  );
}

function StocksSummary({ v }: { v: StocksView }) {
  return (
    <div className="kvrows" data-testid="stocks-summary">
      <div><span className="k">Market</span>{sessionText(v)}</div>
      <div><span className="k">Paper account</span><b>{usd(v.equity)}</b> <span className="hint">cash {usd(v.cash)}{v.unsettled > 0 ? `, ${usd(v.unsettled)} settling` : ""}</span></div>
      <div><span className="k">P/L today</span><b className={cls(v.pnlToday)}>{usd(v.pnlToday, true)}</b> <span className="hint">{v.tradesToday} trades, {v.openCount} open</span></div>
      <div><span className="k">P/L total</span><b className={cls(v.pnlTotal)}>{usd(v.pnlTotal, true)}</b> <span className="hint">{v.tradesTotal} trades</span></div>
      <div><span className="k">Watching</span>{v.symbols} of {v.cap} symbols {v.connected ? "(live)" : "(not connected)"}</div>
      <div>
        <span className="k">Review</span>{reviewProgress(v)}{" "}
        <button className="btn ghost" onClick={() => api.learning("stocks-reviewed").catch(() => {})} title="Press this after you have looked through the stock trades list">I reviewed my trades</button>
      </div>
    </div>
  );
}

export function SetupSteps({ step }: { step: number }) {
  return (
    <div className="setup" data-testid="stocks-setup">
      <h4>Set up stocks</h4>
      <ol>
        {SETUP_STEPS.map((s, i) => (
          <li key={s.title} className={i + 1 < step ? "done" : i + 1 === step ? "now" : ""}>
            <b>{s.title}</b>
            <div className="s-help">{s.body}</div>
          </li>
        ))}
      </ol>
      <div className="btns">
        <button className="btn" onClick={() => openSection("stocks")}>Open the Stocks settings</button>
        <button className="btn ghost" onClick={() => api.openLink("https://alpaca.markets")}>Open alpaca.markets</button>
      </div>
    </div>
  );
}

export function StocksPositions({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  if (!v?.enabled) return <section className="card"><h3>Stocks: positions</h3><Empty>Stocks is off. Turn it on in the Markets box.</Empty></section>;
  return (
    <section className="card">
      <h3>Stocks: positions <span className="hint">{v.positions.length} open, paper</span></h3>
      {v.positions.length === 0 ? (
        <Empty>No open stock positions. Every lane looks at the same symbols and each takes its own position.</Empty>
      ) : (
        <table className="plain">
          <thead><tr><th>Symbol</th><th>Lane</th><th className="num">Shares</th><th className="num">Entry</th><th className="num">Now</th><th className="num">Stop</th><th className="num">P/L</th></tr></thead>
          <tbody>
            {v.positions.map((p) => (
              <tr key={p.id}>
                <td><b>{p.symbol}</b>{p.swing ? " (swing)" : ""}</td>
                <td>{p.lane}</td>
                <td className="num">{p.shares}</td>
                <td className="num">{num(p.entryPx)}</td>
                <td className="num">{num(p.lastPx)}</td>
                <td className="num">{num(p.stop)}</td>
                <td className={`num ${cls(p.pnl)}`}>{usd(p.pnl, true)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {v.recent.length > 0 && (
        <>
          <div className="s-help" style={{ marginTop: 10 }}>Latest closed trades</div>
          <table className="plain">
            <tbody>
              {v.recent.slice(0, 6).map((t, i) => (
                <tr key={`${t.exitMs}-${i}`}>
                  <td><b>{t.symbol}</b></td>
                  <td>{t.lane}</td>
                  <td>{t.reason}</td>
                  <td className={`num ${cls(t.pnl)}`}>{usd(t.pnl, true)} ({retPct(t.ret)})</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}

export function StocksLanes({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  const [open, setOpen] = useState<string | null>(null);
  if (!v?.enabled) return <section className="card"><h3>Stocks: strategies</h3><Empty>Stocks is off. Turn it on in the Markets box.</Empty></section>;
  return (
    <section className="card">
      <h3>Stocks: strategies <span className="hint">same trade, compared</span></h3>
      <div className="s-help">Every lane looks at the same symbols at the same moment. When several lanes like the same stock, each takes its own paper position, so you can see which idea pays after costs.</div>
      <table className="plain">
        <thead><tr><th>Lane</th><th>On</th><th className="num">P/L</th><th className="num">Today</th></tr></thead>
        <tbody>
          {v.lanes.map((l) => (
            <Fragment key={l.id}>
              <tr>
                <td><button className="linklike" onClick={() => setOpen(open === l.id ? null : l.id)} aria-expanded={open === l.id}>{l.name}</button><div className="hint">{laneLine(l)}</div></td>
                <td><Switch on={l.enabled} label={l.name} onChange={(on) => api.learning(`stocks-lane:${l.id}:${on ? "on" : "off"}`).catch(() => {})} /></td>
                <td className={`num ${cls(l.pnl)}`}>{usd(l.pnl, true)}</td>
                <td className={`num ${cls(l.pnlToday)}`}>{usd(l.pnlToday, true)}</td>
              </tr>
              {open === l.id && (
                <tr><td colSpan={4}><div className="s-help"><b>Evidence.</b> {l.evidence}</div><div className="s-help"><b>Result so far.</b> {l.verdict}</div></td></tr>
              )}
            </Fragment>
          ))}
        </tbody>
      </table>
      {v.twins.length > 0 && (
        <>
          <div className="s-help" style={{ marginTop: 10 }}><b>Same entry, different exits.</b> Average net return per trade if the same entry had used another exit rule (advice only, nothing is changed by it).</div>
          <table className="plain">
            <tbody>
              {v.twins.slice(0, 16).map((t) => (
                <tr key={`${t.lane}-${t.exit}`}><td>{t.lane}</td><td>{t.exit}</td><td className="num">{t.trades} trades</td><td className={`num ${cls(t.avgRet)}`}>{retPct(t.avgRet)}</td></tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}

export function StocksWatch({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  if (!v?.enabled) return <section className="card"><h3>Stocks: watchlist</h3><Empty>Stocks is off. Turn it on in the Markets box.</Empty></section>;
  return (
    <section className="card">
      <h3>Stocks: watchlist <span className="hint">{v.watch.length} of {v.cap} symbols, free IEX feed</span></h3>
      {v.watch.length === 0 ? (
        <Empty>No symbols yet. The list is built each morning before the open: liquid ETFs and large companies, plus up to 10 stocks that gapped up.</Empty>
      ) : (
        <div className="tscroll">
          <table className="plain">
            <thead><tr><th>Symbol</th><th className="num">Price</th><th className="num">Spread bp</th><th className="num">Rel vol</th><th className="num">Gap</th><th className="num">VWAP</th><th className="num">From VWAP</th><th className="num">RSI(2)</th><th className="num">EMA 9 / 20</th><th className="num">Range 5m</th></tr></thead>
            <tbody>
              {v.watch.map((w) => (
                <tr key={w.symbol} className={w.stale ? "stale" : ""}>
                  <td><b>{w.symbol}</b>{w.gapper ? " gapper" : ""}{w.inPlay ? " in play" : ""}{w.stale ? " (no quote)" : ""}</td>
                  <td className="num">{num(w.price)}</td>
                  <td className="num">{num(w.spreadBps, 1)}</td>
                  <td className="num">{num(w.rvol, 1)}</td>
                  <td className="num">{pct(w.gapPct)}</td>
                  <td className="num">{num(w.vwap)}</td>
                  <td className="num">{pct(w.vwapDistPct)}</td>
                  <td className="num">{num(w.rsi2, 0)}</td>
                  <td className="num">{num(w.ema9)} / {num(w.ema20)}</td>
                  <td className="num">{w.or5High != null ? `${num(w.or5Low)} to ${num(w.or5High)}` : "n/a"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className="s-help">Volume comes from one exchange (IEX) on the free plan, so relative volume and VWAP are rough. Numbers that need more history show n/a early in the day.</div>
    </section>
  );
}

export function StocksNews({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  if (!v?.enabled) return <section className="card"><h3>Stocks: news</h3><Empty>Stocks is off. Turn it on in the Markets box.</Empty></section>;
  const now = v.ts;
  return (
    <section className="card">
      <h3>Stocks: news <span className="hint">{v.news.length} recent, scored by a fixed keyword list</span></h3>
      {v.news.length === 0 ? (
        <Empty>No headlines yet for the symbols being watched. A headline alone never starts a trade: price and volume must confirm.</Empty>
      ) : (
        <div className="newslist">
          {v.news.slice(0, 20).map((n) => (
            <div className="nrow" key={n.id}>
              <span className={`nscore ${cls(n.score)}`}>{n.score > 0 ? "+" : ""}{n.score.toFixed(1)}</span>
              <div>
                <div>{/^https?:\/\//.test(n.url) ? <a className="srclink" style={{ marginLeft: 0 }} href={n.url} rel="noreferrer" onClick={(e) => { e.preventDefault(); api.openLink(n.url); }}>{n.headline}</a> : n.headline}</div>
                <div className="hint">
                  {n.symbols.join(", ")} | {n.source} | {ageText(n.ts, now)}{n.class ? ` | ${n.class}` : ""}{n.flags.length ? ` | flag: ${n.flags.join(", ")}` : ""}
                  {n.ret5 != null ? ` | after 5 min ${pct(n.ret5)}` : ""}{n.ret15 != null ? `, 15 min ${pct(n.ret15)}` : ""}{n.ret60 != null ? `, 60 min ${pct(n.ret60)}` : ""}
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
