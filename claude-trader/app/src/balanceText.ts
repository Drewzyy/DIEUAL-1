// The top bar Balance: crypto (SOL, converted at the engine's SOL price) plus the stock paper account, in US dollars.
// Pure, so it can be tested. When the SOL price is not known there is no honest total, so the two are shown separately.

export interface BalanceIn { balanceSol: number; solUsd: number | null | undefined; stocksEquity: number | null }
export interface BalanceOut {
  /** "combined": one total in dollars. "separate": no SOL price, so no total. "crypto": stocks is off, crypto only. */
  mode: "combined" | "separate" | "crypto";
  priceKnown: boolean;
  cryptoUsd: number | null;
  totalUsd: number | null;
}

export function balance(i: BalanceIn): BalanceOut {
  const priceKnown = typeof i.solUsd === "number" && Number.isFinite(i.solUsd) && i.solUsd > 0;
  const cryptoUsd = priceKnown ? i.balanceSol * (i.solUsd as number) : null;
  if (i.stocksEquity === null) return { mode: "crypto", priceKnown, cryptoUsd, totalUsd: cryptoUsd };
  if (!priceKnown) return { mode: "separate", priceKnown, cryptoUsd: null, totalUsd: null };
  return { mode: "combined", priceKnown, cryptoUsd, totalUsd: (cryptoUsd as number) + i.stocksEquity };
}
