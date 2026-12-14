# Exit and sizing research, round 2

Scope: ideas for managing exits and position size on pump.fun style coins when fees are high. Paper only. This round used web search snippets only: the session could not open the pages themselves (arxiv.org, madeonsol.com and dev.to did not resolve from here), so every number below is as quoted by a search result, not read from the source. No third party code was cloned or run.

## Honest summary

There is no independent, peer reviewed study that compares exit rules for pump.fun coins. What exists is vendor and blog material (bot sellers, trading platforms, guides). Treat all of it as ideas to test, not as evidence that they work. The same applies to every exit set added in this round: they are measured by our own replays and nothing else.

## Findings

1. Stale position cut (sell if held N minutes and still under X percent gain).
   Source: MoonPay support article "Automating the pump.fun hunt" lists "held 5 min with under 10% gain: sell"; GMGN style guides describe "no take profit in X minutes and volume dies: exit". Evidence: ANECDOTAL, no data behind the numbers.
   Built as: opt-in `exits.staleExit` (default off). Replay set "25% trail, sell if under +10% after 5 min (test)".

2. Volume dry-up exit (buying fades against the buying at entry).
   Source: the same GMGN guide wording ("volume dies, auto exit"). Our existing momentum-death rule counts buys per minute; this one compares SOL of buying in the last window with the window just before entry. Evidence: ANECDOTAL.
   Built as: opt-in `exits.volumeDry` (default off). Replay set "25% trail, sell when buying dries up (test)".

3. Trailing stop that tightens with time.
   Source: no direct study found. Related evidence on plain trailing stops is mixed: Lei and Li (2008, summarized by CXO Advisory) found stop losses do not raise returns on stocks but certain trailing stops lower risk; a vendor test of 56,724 gold trades found a trailing stop raised the win rate (35.7% to 47.9%) but lowered the average result (about -0.039R per trade). So a trail can trade return for fewer losses, which is a reason to test it, not to trust it. Evidence: WEAK and indirect.
   Built as: opt-in `exits.decayTrail` (default off). Replay set "Trail tightening 35% to 15% over 5 min (test)".

4. Partial take profit ladders ("initials out").
   Source: practitioner guides (for example 30% at 2x, 30% at 5x, rest on a trailing stop; dextools and madeonsol style articles). One dev.to bot post reports +40.2 SOL over 1,034 trades in one hour at +30% take profit, -30% stop, 120 s hold, with win rates near 52 to 54 percent, which suggests a thin edge after fees; single hour, author sells the bot, so ANECDOTAL.
   Already built: the Lab compare already replays "50% at 2x then trail" and "25% each at 2x, 3x, 5x, 10x". Nothing new added.

5. Position sizing under high fees.
   Searches for fractional Kelly with fixed per-trade fees found nothing usable. The app already lifts any size to the fee gate minimum (fixed fees under 1 percent of the size). Not implemented: no evidence to base a rule on, and sizing changes affect every lane.

## Caveat that applies to all of it

The existing sweep notes (arrowalgo write-up, 416 exit and filter variants, none significant after correcting for the number tried) are the best warning we have: with many variants, some look good by luck. The three new sets are only extra rows in the Lab comparison, next to the existing "No partials, 25% trail" row they are built on. Do not promote anything from a single replay.

## How to use

Settings, Learning, "Extra exit tests in the Lab" (`learning.labExtraExitSets`), default off. With it on, a Lab exit comparison shows six rows instead of three. No lane's exits change either way.

## Sources (as returned by search, not opened)

- MoonPay support: Automating the pump.fun hunt, a guide to the AI memecoin sniper (support.moonpay.com/en/articles/629129)
- MadeOnSol: Solana memecoin exit strategy guide and auto sell strategies (madeonsol.com/blog), vendor
- dev.to: "My pump.fun bot makes 4000 a day, here are the 4 numbers", bot author
- CXO Advisory summaries of Lei and Li (2008) and Dai et al. (2019) on trailing stops
- mql5.com blog: trailing stop on 56,724 gold trades, vendor
- CoinGecko research and CryptoNews survival studies (68.67 percent of tokens last trade on launch day; 4.55 percent last past 90 days), context for why stale and fade exits are plausible
