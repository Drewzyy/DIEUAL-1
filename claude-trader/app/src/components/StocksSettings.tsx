import { MemorySettings } from "./MemorySettings";
import { ExtendedHoursSettings } from "./ExtendedHoursSettings";
import { useEffect, useState } from "react";
import { api } from "../source";
import type { StockKeys } from "../types";
import type { EngineState } from "../useEngine";
import { SEC_NOTE, SETUP_STEPS, nextStep } from "../stocksText";
import { SetupSteps } from "./Stocks";
import { setTakeover, useTakeover } from "../uiPrefs";

const none: StockKeys = { alpacaSaved: false, alpacaHint: "No keys saved", finnhubSaved: false, finnhubHint: "No key saved", secEmail: "" };
const err = (e: unknown) => String(e instanceof Error ? e.message : e);

type Result = { ok: boolean; text: string } | null;

function ResultLine({ r }: { r: Result }) {
  return r ? <div className={`result ${r.ok ? "ok" : "bad"}`} role="status">{r.text}</div> : null;
}

/** Settings, Connections, Stocks: Alpaca paper keys, the optional Finnhub key and the SEC contact email. Keys never come back to the page. */
export function StocksConnections({ engine }: { engine: EngineState }) {
  const [keys, setKeys] = useState<StockKeys>(none);
  const [keyId, setKeyId] = useState("");
  const [secret, setSecret] = useState("");
  const [fin, setFin] = useState("");
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState("");
  const [res, setRes] = useState<{ alpaca: Result; finnhub: Result; email: Result }>({ alpaca: null, finnhub: null, email: null });
  const set = (k: "alpaca" | "finnhub" | "email", r: Result) => setRes((x) => ({ ...x, [k]: r }));

  useEffect(() => {
    api.stocksKeys().then((k) => { setKeys(k); setEmail(k.secEmail); }).catch(() => {});
  }, []);

  const run = async (name: string, k: "alpaca" | "finnhub" | "email", f: () => Promise<string | void>) => {
    setBusy(name);
    set(k, null);
    try {
      const t = await f();
      if (t) set(k, { ok: true, text: t });
    } catch (e) {
      set(k, { ok: false, text: err(e) });
    }
    setBusy("");
  };

  return (
    <div className="acc-pad" data-testid="stocks-connections">
      <p className="acc-blurb">Stocks uses Alpaca for prices and news. This version trades with pretend money only: it never sends an order to any broker. Real money for stocks stays locked.</p>

      <div className="field" data-anchor="alpaca">
        <div className="lblrow"><b>Alpaca paper keys</b></div>
        <label htmlFor="alpaca-id">Key ID</label>
        <input id="alpaca-id" type="password" autoComplete="off" spellCheck={false} placeholder={keys.alpacaSaved ? "Paste a new Key ID to replace the saved one" : "Paste the Key ID (starts with PK)"} value={keyId} onChange={(e) => setKeyId(e.target.value)} />
        <label htmlFor="alpaca-secret">Secret</label>
        <input id="alpaca-secret" type="password" autoComplete="off" spellCheck={false} placeholder={keys.alpacaSaved ? "Paste a new Secret to replace the saved one" : "Paste the Secret"} value={secret} onChange={(e) => setSecret(e.target.value)} />
        <div className="note">Use the keys from the Paper account at alpaca.markets (API Keys, Generate). The Secret is shown only once there.</div>
      </div>
      <div className="btns">
        <button className="btn" disabled={busy !== "" || !keyId.trim() || !secret.trim()} onClick={() => run("save", "alpaca", async () => {
          setKeys(await api.stocksSaveAlpaca(keyId, secret));
          setKeyId("");
          setSecret(""); // never kept in the page after saving
          return "Saved. Press Test connection.";
        })}>Save</button>
        <button className="btn ghost" disabled={busy !== "" || !keys.alpacaSaved} onClick={() => run("test", "alpaca", async () => {
          const r = await api.stocksTestAlpaca();
          if (!r.ok) throw new Error(r.message);
          return r.message;
        })}>Test connection</button>
        <button className="btn danger" disabled={busy !== "" || !keys.alpacaSaved} onClick={() => run("remove", "alpaca", async () => {
          setKeys(await api.stocksRemoveAlpaca());
          return "Keys removed.";
        })}>Remove keys</button>
      </div>
      <div className="kvrows" data-testid="alpaca-status"><div><span className="k">Alpaca paper keys</span><b>{keys.alpacaHint}</b></div></div>
      <ResultLine r={res.alpaca} />

      <div className="field" data-anchor="finnhub" style={{ marginTop: 14 }}>
        <div className="lblrow"><label htmlFor="finnhub-key"><b>Finnhub key</b> <span className="hint">optional, a second source of company news</span></label></div>
        <input id="finnhub-key" type="password" autoComplete="off" spellCheck={false} placeholder={keys.finnhubSaved ? "Paste a new key to replace the saved one" : "Paste your key"} value={fin} onChange={(e) => setFin(e.target.value)} />
        <div className="note">Get a free key at finnhub.io (Dashboard, API key). Alpaca's own news works without it.</div>
      </div>
      <div className="btns">
        <button className="btn" disabled={busy !== "" || !fin.trim()} onClick={() => run("fsave", "finnhub", async () => {
          setKeys(await api.stocksSaveFinnhub(fin));
          setFin("");
          return "Saved.";
        })}>Save</button>
        <button className="btn ghost" disabled={busy !== "" || !keys.finnhubSaved} onClick={() => run("ftest", "finnhub", () => api.stocksTestFinnhub())}>Test</button>
        <button className="btn danger" disabled={busy !== "" || !keys.finnhubSaved} onClick={() => run("fremove", "finnhub", async () => {
          setKeys(await api.stocksRemoveFinnhub());
          return "Key removed.";
        })}>Remove key</button>
      </div>
      <div className="kvrows"><div><span className="k">Finnhub key</span><b>{keys.finnhubHint}</b></div></div>
      <ResultLine r={res.finnhub} />

      <div className="field" data-anchor="secemail" style={{ marginTop: 14 }}>
        <div className="lblrow"><label htmlFor="sec-email"><b>SEC contact email</b> <span className="hint">optional, turns on company filings (8-K)</span></label></div>
        <input id="sec-email" type="email" autoComplete="off" spellCheck={false} placeholder="name@example.com" value={email} onChange={(e) => setEmail(e.target.value)} />
        <div className="note">{SEC_NOTE}</div>
      </div>
      <div className="btns">
        <button className="btn" disabled={busy !== "" || !email.trim()} onClick={() => run("email", "email", async () => {
          setKeys(await api.stocksSaveEmail(email));
          return "Saved.";
        })}>Save</button>
      </div>
      <ResultLine r={res.email} />

      <StocksOptions engine={engine} />
      <ExtendedHoursSettings />
      <MemorySettings />
      {nextStep(engine.stocks) < 5 && <SetupSteps step={nextStep(engine.stocks)} />}
      <div className="s-help">The steps: {SETUP_STEPS.map((s, i) => `${i + 1}. ${s.title}`).join("  ")}</div>
    </div>
  );
}

function StocksOptions({ engine }: { engine: EngineState }) {
  const v = engine.stocks;
  const [msg, setMsg] = useState("");
  const [cash, setCash] = useState("10000");
  const [ask, setAsk] = useState(false);
  const takeOver = useTakeover();
  const send = async (cmd: string) => {
    try {
      setMsg(await api.learning(cmd));
    } catch (e) {
      setMsg(err(e));
    }
  };
  return (
    <div className="field" data-anchor="stocksoptions" style={{ marginTop: 14 }}>
      <div className="lblrow"><b>Stock paper account</b></div>
      <div className="s-item">
        <div className="s-head">
          <span className="s-label">Take every trade</span>
          <span className="s-ctl">
            <label className="switch"><input type="checkbox" role="switch" aria-label="Take every stock trade" checked={v?.paperUnlimited ?? true} onChange={(e) => send(`stocks-config:${JSON.stringify({ paperUnlimited: e.target.checked })}`)} /><span className="track" aria-hidden="true" /></label>
          </span>
        </div>
        <div className="s-help">On: no daily loss stop for the pretend stock account, so it collects as many trades as it can to learn from. Off: new trades stop for the day after a loss of 3 percent of the account.</div>
      </div>
      <div className="s-item" data-anchor="cryptotakeover">
        <div className="s-head">
          <span className="s-label">Crypto takes over when stocks are closed</span>
          <span className="s-ctl">
            <label className="switch"><input type="checkbox" role="switch" aria-label="Crypto takes over when stocks are closed" checked={takeOver} onChange={(e) => setTakeover(e.target.checked)} /><span className="track" aria-hidden="true" /></label>
          </span>
        </div>
        <div className="s-help">On: while the US stock market is closed, the stock widgets dim and move below the crypto widgets, and your saved order comes back when the market opens. Off: stock widgets only dim. This changes how the dashboard is drawn, never your saved layout. It is kept on this computer.</div>
      </div>
      <div className="s-item">
        <div className="s-head">
          <span className="s-label">Account type</span>
          <span className="s-ctl">
            <select aria-label="Stock account type" value={v?.account ?? "margin"} onChange={(e) => send(`stocks-account:${e.target.value}`)}>
              <option value="margin">Margin, no leverage</option>
              <option value="cash">Cash, sales settle next day</option>
            </select>
          </span>
        </div>
        <div className="s-help">Cash makes the pretend account wait one trading day before it can spend the money from a sale, as a real cash account must.</div>
      </div>
      <div className="btns">
        {!ask ? (
          <button className="btn ghost" onClick={() => setAsk(true)}>Reset the stock paper account</button>
        ) : (
          <>
            <input aria-label="Starting money" style={{ width: 120 }} value={cash} onChange={(e) => setCash(e.target.value)} />
            <button className="btn danger" onClick={() => { send(`stocks-reset:${cash.trim()}`); setAsk(false); }}>Delete all stock trades and start again</button>
            <button className="btn ghost" onClick={() => setAsk(false)}>Cancel</button>
          </>
        )}
      </div>
      {msg && <div className="note" role="status">{msg}</div>}
    </div>
  );
}
