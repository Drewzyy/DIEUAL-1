import { memo, useEffect, useState } from "react";
import { useVisible } from "../useVisible";
import Logo from "../Logo";
import type { Page } from "../App";
import type { ExtensionStatus, KillState, StatsState, StocksView } from "../types";
import { usd as usdS } from "../stocksText";
import { extChip } from "../extStatus";
import { balance as combine } from "../balanceText";
import { openSection } from "../nav";
import { UpdateButton } from "./UpdateUi";
import { useUpdater } from "../updater";

const usd = (n: number) => n.toLocaleString("en-US", { style: "currency", currency: "USD" });
const sol = (n: number, sign = false) => `${sign && n > 0 ? "+" : ""}${Math.abs(n) < 1 && n !== 0 ? n.toFixed(4) : n.toFixed(2)} SOL`;

/** The seconds clock re-renders only itself, and stops ticking while the window is hidden. */
const Clock = memo(function Clock() {
  const visible = useVisible();
  const [now, setNow] = useState(new Date());
  useEffect(() => {
    if (!visible) return;
    setNow(new Date());
    const t = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(t);
  }, [visible]);
  return <span className="v">{now.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</span>;
});

export default function TopBar({ page, go, mode, bankroll, stats, stocks, kill, extension, askKill, askResume }: { page: Page; go: (p: Page) => void; mode: string; bankroll: number; stats: StatsState | null; stocks: StocksView | null; kill: KillState | null; extension: ExtensionStatus | null; askKill: () => void; askResume: () => void }) {
  const upd = useUpdater();
  const chip = extChip(extension);
  const main = stats?.lanes[0];
  // every paper lane added up (the shadow test lane is left out by the engine); an older engine only sends the first lane
  const buys = stats?.buysTodayAll ?? main?.buysToday ?? 0;
  const sells = stats?.sellsTodayAll ?? main?.sellsToday ?? 0;
  const pnlToday = stats?.totalPnlTodaySol ?? main?.pnlToday ?? 0;
  const pnlTotal = stats?.totalPnlSol ?? main?.totalPnlSol ?? 0;
  const tradesToday = stats?.tradesTodayAll ?? main?.tradesToday ?? 0;
  const perLane = (stats?.lanes ?? []).filter((l) => l.lane !== "shadow" && l.lane !== "explorer" && (l.trades > 0 || l.open > 0 || l.tradesToday > 0));
  const balance = stats?.balanceSol ?? bankroll;
  const solKnown = (stats?.solUsd ?? 0) > 0;
  const solUsd = solKnown ? (stats!.solUsd) : 0;
  const stocksOn = stocks?.enabled === true;
  const bal = combine({ balanceSol: balance, solUsd: stats?.solUsd, stocksEquity: stocksOn ? stocks!.equity : null });
  const cls = (n: number) => (n < 0 ? "neg" : "pos");

  return (
    <header className="topbar">
      <div className="brand">
        <span className="logo">
          <Logo size={30} />
        </span>
        Claude Trader
      </div>
      <div className="stat clock">
        <span className="k">Time</span>
        <Clock />
      </div>
      <div className="stat hover" tabIndex={0}>
        <span className="k">Trades today</span>
        <span className="v">{tradesToday}</span>
        <span className="tip" role="tooltip">
          <span className="b">Buys {buys}</span>
          <span className="s">Sells {sells}</span>
        </span>
      </div>
      <div className="stat hover" tabIndex={0} data-testid="balance-stat">
        <span className="k">{bal.mode === "combined" ? "Total balance" : "Balance"}</span>
        {bal.mode === "combined" ? (
          <span className="v" data-testid="balance-total">{usd(bal.totalUsd as number)}<small>crypto + stocks</small></span>
        ) : (
          <span className="v">{sol(balance)}{bal.cryptoUsd !== null && <small>{usd(bal.cryptoUsd)}</small>}</span>
        )}
        <span className="tip" role="tooltip" data-testid="balance-tip">
          {stats?.replay ? "REPLAYED market, pretend money. " : "Pretend money. "}
          {bal.mode === "combined" && <span className="b">Crypto {sol(balance)} (about {usd(bal.cryptoUsd as number)}, at {usd(solUsd)} per SOL)</span>}
          {bal.mode === "combined" && <span className="b">Stocks {usdS(stocks!.equity)} (paper account)</span>}
          {bal.mode === "separate" && <span className="b">Crypto {sol(balance)}</span>}
          {bal.mode === "separate" && <span className="b">Stocks {usdS(stocks!.equity)}</span>}
          {bal.mode === "separate" && <span className="s">The SOL price is not known yet, so there is no combined total. Each market is shown on its own.</span>}
          {bal.mode === "crypto" && <>All paper lanes together.{bal.cryptoUsd !== null && <> USD uses {usd(solUsd)} per SOL.</>}</>}
          {perLane.map((l) => (
            <span className="b" key={l.lane}>{l.lane}: {sol(l.totalPnlSol, true)}{l.open > 0 ? `, ${l.open} open` : ""}</span>
          ))}
          {(stats?.unrealizedSol ?? 0) !== 0 && <span className="s">Open crypto positions now: {sol(stats?.unrealizedSol ?? 0, true)}</span>}
          {bal.mode !== "crypto" && <span className="s">Each market keeps its own profit and loss. Learning and test lanes are not counted.</span>}
        </span>
      </div>
      <div className="stat">
        <span className="k">{stocksOn ? "Crypto P/L today" : "P/L today"}</span>
        <span className={`v ${cls(pnlToday)}`}>{sol(pnlToday, true)}{solKnown && <small>{usd(pnlToday * solUsd)}</small>}</span>
      </div>
      <div className="stat">
        <span className="k">{stocksOn ? "Crypto P/L total" : "P/L total"}</span>
        <span className={`v ${cls(pnlTotal)}`}>{sol(pnlTotal, true)}{solKnown && <small>{usd(pnlTotal * solUsd)}</small>}</span>
      </div>
      {stocks?.enabled && (
        <div className="stat hover" tabIndex={0} data-testid="stocks-topbar">
          <span className="k">Stocks (paper)</span>
          <span className="v">{usdS(stocks.equity)}<small className={stocks.pnlToday < 0 ? "neg" : "pos"}>{usdS(stocks.pnlToday, true)} today</small></span>
          <span className="tip" role="tooltip">
            <span className="b">Pretend money. Separate from crypto.</span>
            <span className="s">{stocks.tradesToday} trades today, {stocks.openCount} open</span>
            <span className="s">Total {usdS(stocks.pnlTotal, true)} since the start</span>
          </span>
        </div>
      )}
      <div className="spacer" />
      {chip && (
        <button className={`ext-chip ${chip.tone}`} onClick={() => openSection("startup")} title={chip.hint} aria-label={`${chip.text}. ${chip.hint}`} data-testid="ext-chip">
          <span className="ed" aria-hidden="true" />
          {chip.text}
          {chip.attention && <b className="bang" aria-hidden="true">!</b>}
        </button>
      )}
      <nav className="nav">
        <button className={page === "dashboard" ? "active" : ""} onClick={() => go("dashboard")}>Dashboard</button>
        <button className={page === "settings" ? "active" : ""} onClick={() => go("settings")}>Settings{upd.state.phase === "ready" && <span className="set-badge" data-testid="update-badge">Update ready</span>}</button>
      </nav>
      <UpdateButton />
      {kill?.killed ? (
        <button className="kill-btn resume" onClick={askResume} title="Kill switch is on. Click to allow trading again.">Resume trading</button>
      ) : (
        <button className="kill-btn" onClick={askKill} title="Stop all trading and sell every open position now (Ctrl+Shift+K)">Kill switch</button>
      )}
      <span className={`badge ${mode === "live" ? "live" : ""}`}>{mode === "live" ? "LIVE" : "PAPER"}</span>
    </header>
  );
}
