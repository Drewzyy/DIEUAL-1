//! Obsidian vault connector: the bot keeps a human-readable memory as plain markdown files.
//! Local files only. No Obsidian plugin, no API. Everything written here is built from rows that are really in
//! SQLite (closed trades, Scam Shield decisions, the learning journal, reviews, changes, notes). Nothing is invented.
//!
//! Layout inside `<vault>/Claude Trader/`: Trades/, Coins/, Days/, Lessons/, Situations/, Index.md.
//! Safety: files are written to a temp name and renamed, nothing is ever deleted, a note this app did not write
//! (no `generated-by: claude-trader` line) is never overwritten, and every file name is sanitised.

use crate::curve::FeeBreakdown;
use crate::db::{Db, DecisionRow};
use crate::learning::{self, EntryFeatures, JournalRow};
use crate::position::Position;
use crate::report::{self, TradeLine};
use crate::timefmt::{date_local, iso_local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "Claude Trader";
pub const MARKER: &str = "generated-by: claude-trader";
const SETTINGS_KEY: &str = "vault.settings";
const ERROR_KEY: &str = "vault.last_error";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct VaultSettings {
    /// The vault folder chosen in Settings. Empty means disconnected: nothing is written.
    pub path: String,
    pub trades: bool,
    pub coins: bool,
    pub days: bool,
    pub lessons: bool,
    pub situations: bool,
}

impl Default for VaultSettings {
    fn default() -> Self {
        VaultSettings { path: String::new(), trades: true, coins: true, days: true, lessons: true, situations: true }
    }
}

impl VaultSettings {
    pub fn load(db: &Db) -> VaultSettings {
        db.kv_get(SETTINGS_KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }
    pub fn save(&self, db: &Db) {
        db.kv_set(SETTINGS_KEY, &serde_json::to_string(self).unwrap_or_default());
    }
    pub fn connected(&self) -> bool {
        !self.path.trim().is_empty()
    }
}

/// Everything the Settings card shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub settings: VaultSettings,
    pub folder_exists: bool,
    pub looks_like_obsidian: bool,
    pub notes_folder: String,
    pub last_error: String,
}

pub fn status(db: &Db) -> VaultStatus {
    let s = VaultSettings::load(db);
    let root = PathBuf::from(&s.path);
    let ok = s.connected() && root.is_dir();
    VaultStatus {
        folder_exists: ok,
        looks_like_obsidian: ok && root.join(".obsidian").is_dir(),
        notes_folder: if s.connected() { root.join(FOLDER).to_string_lossy().to_string() } else { String::new() },
        last_error: db.kv_get(ERROR_KEY).unwrap_or_default(),
        settings: s,
    }
}

pub fn connect(db: &Db, path: &str) -> Result<VaultStatus, String> {
    let p = Path::new(path.trim());
    if !p.is_dir() {
        return Err("That folder does not exist.".into());
    }
    if p.parent().is_none() {
        return Err("Pick your vault folder, not a whole drive.".into());
    }
    let mut s = VaultSettings::load(db);
    s.path = p.to_string_lossy().to_string();
    s.save(db);
    db.kv_del(ERROR_KEY);
    // the memory lives in SQLite: (re)connecting a vault rewrites Memory.md from it
    write_memory(db, crate::rpc::now_ms());
    Ok(status(db))
}

/// Stops all writing. The notes already in the vault stay (they are yours).
pub fn disconnect(db: &Db) -> VaultStatus {
    let mut s = VaultSettings::load(db);
    s.path.clear();
    s.save(db);
    db.kv_del(ERROR_KEY);
    status(db)
}

pub fn set_toggles(db: &Db, t: &VaultSettings) -> VaultStatus {
    let mut s = VaultSettings::load(db);
    (s.trades, s.coins, s.days, s.lessons, s.situations) = (t.trades, t.coins, t.days, t.lessons, t.situations);
    s.save(db);
    status(db)
}

// ------------------------------------------------------------------ file names and atomic writes

/// A safe file or folder name: no path separators, no characters Windows or macOS refuse, no control characters,
/// no trailing dots or spaces, no Windows device names, at most 90 characters, never empty.
pub fn sanitize_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']') { '-' } else { c })
        .collect();
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = out.chars().take(90).collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    while out.starts_with('.') || out.starts_with(' ') {
        out.remove(0);
    }
    let up = out.to_ascii_uppercase();
    let stem = up.split('.').next().unwrap_or("");
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
    if out.is_empty() {
        return "untitled".into();
    }
    if reserved.contains(&stem) {
        out.insert(0, '_');
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    New,
    Updated,
    Unchanged,
    /// A file with that name exists that this app did not write. It is left alone.
    KeptYours,
}

/// Write `<vault>/Claude Trader/<rel>` where `rel` is `Folder/File.md` (each part sanitised again here).
pub fn write_note(vault: &Path, rel: &str, content: &str) -> Result<Wrote, String> {
    let mut dir = vault.join(FOLDER);
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let Some((file, folders)) = parts.split_last() else { return Err("empty note name".into()) };
    for f in folders {
        dir.push(sanitize_name(f));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let target = dir.join(sanitize_name(file));
    let existed = target.exists();
    if existed {
        let old = std::fs::read_to_string(&target).unwrap_or_default();
        if !old.contains(MARKER) {
            return Ok(Wrote::KeptYours);
        }
        if old == content {
            return Ok(Wrote::Unchanged);
        }
    }
    let tmp = dir.join(format!(".{}.ct-tmp", sanitize_name(file)));
    std::fs::write(&tmp, content).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp); // only our own temp file
        format!("Could not save {}: {e}", target.display())
    })?;
    Ok(if existed { Wrote::Updated } else { Wrote::New })
}

// ------------------------------------------------------------------ rendering helpers (pure)

fn yq(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn tag(s: &str) -> String {
    s.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '/' { c } else { '-' }).collect()
}

fn sol(x: f64) -> String {
    format!("{x:.6}")
}

fn price(x: f64) -> String {
    format!("{x:.4e}")
}

fn cell(s: &str) -> String {
    s.replace('|', "/").replace('\n', " ")
}

pub fn day_of(ms: i64) -> String {
    date_local(ms)
}

fn hms(secs: i64) -> String {
    if secs >= 3600 { format!("{}h {}m {}s", secs / 3600, secs % 3600 / 60, secs % 60) } else if secs >= 60 { format!("{}m {}s", secs / 60, secs % 60) } else { format!("{secs}s") }
}

fn solscan(mint: &str) -> String {
    crate::pump::solscan_token(mint)
}

pub fn trade_note_name(p: &Position) -> String {
    let day = day_of(p.exit_ms.unwrap_or(p.entry_ms));
    sanitize_name(&format!("{day} {} {}.md", p.symbol, p.id))
}

fn coin_link(mint: &str) -> String {
    format!("[[Coins/{}]]", sanitize_name(mint))
}

fn fee_rows(f: &FeeBreakdown) -> String {
    format!(
        "| pump.fun fee | {} |\n| creator fee | {} |\n| PumpPortal fee | {} |\n| network (base) fee | {} |\n| priority fee | {} |\n| Jito tip | {} |\n| **total** | **{}** |\n",
        sol(f.pump_fun), sol(f.creator), sol(f.pump_portal), sol(f.tx), sol(f.priority), sol(f.jito), sol(f.total())
    )
}

/// One closed trade. `features` and `journal` are None when the app has no row for them (then the section says so).
/// Funder-chain verdict, graded launch-slot values and sprint decisions of a coin, taken from its stored decision rows (nothing invented).
pub fn launch_section(decisions: &[DecisionRow]) -> String {
    let rows: Vec<&DecisionRow> = decisions.iter().filter(|d| matches!(d.stage.as_str(), "funder" | "launch-grade" | "sprint")).collect();
    if rows.is_empty() {
        return String::new();
    }
    let mut s = String::from("\n## Launch group, funder and sprint checks\n\n| Time | Check | Outcome | Reason | Numbers |\n|---|---|---|---|---|\n");
    for d in rows {
        let name = match d.stage.as_str() {
            "funder" => "Creator funder chain",
            "launch-grade" => "Graded launch-slot check",
            _ => "Deep sprint lane",
        };
        s.push_str(&format!("| {} | {} | {} | {} | {} |\n", iso_local(d.ts), name, cell(&d.outcome), cell(&d.reason), cell(&d.detail)));
    }
    s
}

pub fn render_trade(p: &Position, features: Option<&EntryFeatures>, journal: Option<&JournalRow>, decisions: &[DecisionRow]) -> String {
    let exit_ms = p.exit_ms.unwrap_or(p.entry_ms);
    let day = day_of(exit_ms);
    let win = p.pnl_sol > 0.0;
    let result = if win { "win" } else { "loss" };
    let hold = ((exit_ms - p.entry_ms) as f64 / 1000.0).round() as i64;
    let line = TradeLine::from_position(p);
    let tags = [result.to_string(), format!("exit/{}", tag(&p.exit_reason)), format!("lane/{}", tag(&p.lane)), "trade".into()];
    let mut s = String::new();
    s.push_str("---\n");
    s.push_str(&format!("{MARKER}\ntype: trade\nid: {}\nsymbol: {}\nmint: {}\nlane: {}\nentry: {}\nexit: {}\nsize_sol: {}\npnl_sol: {}\npnl_pct: {}\nhold_seconds: {hold}\nexit_reason: {}\nresult: {result}\nmode: paper\n", p.id, yq(&p.symbol), yq(&p.mint), yq(&p.lane), yq(&iso_local(p.entry_ms)), yq(&iso_local(exit_ms)), sol(p.size_sol), sol(p.pnl_sol), line.pnl_pct, yq(&p.exit_reason)));
    s.push_str(&format!("tags: [{}]\n---\n\n", tags.join(", ")));
    s.push_str(&format!("# {} trade {} ({})\n\n", p.symbol, p.id, p.lane));
    s.push_str(&format!("{} {}  \nCoin: {} | Day: [[Days/{day}]]\n\n", tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "), "#paper", coin_link(&p.mint)));
    s.push_str("## Result\n\n| | |\n|---|---|\n");
    s.push_str(&format!("| Net P&L | {} SOL ({:+.2}%) |\n| Held | {} |\n| Exit reason | {} |\n| Opened | {} |\n| Closed | {} |\n", sol(p.pnl_sol), line.pnl_pct, hms(hold), cell(&p.exit_reason), iso_local(p.entry_ms), iso_local(exit_ms)));
    s.push_str(&format!("| Size | {} SOL |\n| Entry price | {} SOL per token |\n| Average exit price | {} SOL per token |\n| Highest price seen | {} SOL per token |\n| Entry market cap | ${} |\n| Buy slippage | {:.2}% |\n\n", sol(p.size_sol), price(p.entry_price), price(p.avg_exit_price()), price(p.peak_price), p.entry_mcap_usd.round(), p.slippage_pct));
    s.push_str("## Fees (SOL)\n\n| Line | SOL |\n|---|---|\n");
    s.push_str(&fee_rows(&p.fees));
    if p.failed_sol > 0.0 {
        s.push_str(&format!("\nFees of attempts that were paid but did not trade: {} SOL.\n", sol(p.failed_sol)));
    }
    s.push_str(&format!("\nGross sold: {} SOL. Net received after fees: {} SOL.\n\n", sol(p.gross_exit_sol), sol(p.realized_sol)));
    if !p.stages.is_empty() {
        s.push_str("## Sells\n\n| Time | Why | Tokens | Price | Gross SOL | Net SOL | Fees SOL |\n|---|---|---|---|---|---|---|\n");
        for st in &p.stages {
            s.push_str(&format!("| {} | {} | {:.2} | {} | {} | {} | {} |\n", iso_local(st.ts), cell(&st.reason), st.tokens, price(st.price), sol(st.gross_sol), sol(st.net_sol), sol(st.fees_sol)));
        }
        s.push('\n');
    }
    s.push_str("## Why it was bought\n\n");
    match features {
        Some(f) => {
            s.push_str(&format!("Picker score {:.1}. {} buyers, {} buys and {} sells in the watch window (buy/sell ratio {:.2}). Curve held {:.2} SOL. Coin age {:.0} s. Market cap {:.1} SOL.\n", f.score, f.buyers, f.buys, f.sells, f.ratio, f.curve_sol, f.age_seconds, f.mcap_sol));
            if f.source_url.starts_with("http") {
                s.push_str(&format!("\nSource: <{}>\n", f.source_url));
            }
            if let Some(x) = &f.x_community {
                s.push_str("\n## X community\n\n");
                s.push_str(&format!("{}\n\n", x.summary()));
                let c = &x.components;
                s.push_str("| Part | Points |\n|---|---|\n");
                for (n, v) in [("Smart (KOL) followers", c.kol), ("Engagement quality", c.engagement), ("Reply authenticity", c.replies), ("Follower growth", c.growth), ("Account and handle integrity", c.integrity), ("X Community presence", c.community), ("Narrative strength", c.narrative)] {
                    s.push_str(&format!("| {n} | {v} |\n"));
                }
                s.push_str(&format!("| Score (0-100) | {:.1} |\n| Points added to the token score | {} |\n| Status | {} |\n", x.score, x.points, cell(&x.status)));
                for fl in &x.flags {
                    s.push_str(&format!("\n- Flag: {}", cell(fl)));
                }
                for b in &x.blocks {
                    s.push_str(&format!("\n- Block: {}", cell(b)));
                }
                if x.url.starts_with("https://x.com/") {
                    s.push_str(&format!("\n\nSource: <{}>", x.url));
                }
                s.push('\n');
            }
        }
        None => s.push_str("The app did not save the entry numbers for this trade.\n"),
    }
    s.push_str("\n## Scam Shield\n\n");
    if decisions.is_empty() {
        s.push_str("No Scam Shield rows are stored for this coin.\n");
    } else {
        s.push_str("| Time | Stage | Outcome | Reason | Detail | Verdict |\n|---|---|---|---|---|---|\n");
        for d in decisions.iter().filter(|d| d.ts <= exit_ms) {
            s.push_str(&format!("| {} | {} | {} | {} | {} | {} |\n", iso_local(d.ts), cell(&d.stage), cell(&d.outcome), cell(&d.reason), cell(&d.detail), cell(&d.verdict)));
        }
    }
    s.push_str(&launch_section(&decisions.iter().filter(|d| d.ts <= exit_ms).cloned().collect::<Vec<_>>()));
    if p.lane == "deep-sprint" {
        s.push_str("\nThis trade came from the deep-curve sprint lane (paper only). Its entry rules and exit stops are unverified research numbers, so this lane exists to measure them.\n");
    }
    s.push_str(&format!("\nEvidence: [Token on Solscan]({})\n\n", solscan(&p.mint)));
    s.push_str("## What the learning journal noted\n\n");
    match journal {
        Some(j) => {
            s.push_str(&format!("{}\n\n", j.headline));
            for o in &j.observations {
                s.push_str(&format!("- {o}\n"));
            }
        }
        None => s.push_str("No journal entry for this trade (the shadow test lane is not journaled).\n"),
    }
    s.push_str(&format!("\n---\nLinks: {} | [[Days/{day}]] | [[Index]]\n", coin_link(&p.mint)));
    s
}

/// A coin the bot traded or noted. History is the real decision rows plus the trades.
pub fn render_coin(mint: &str, symbol: &str, name: &str, creator: &str, seen_ms: i64, decisions: &[DecisionRow], trades: &[Position], notes: &[(i64, String, String, String, String)]) -> String {
    let mut s = String::new();
    s.push_str(&format!("---\n{MARKER}\ntype: coin\nmint: {}\nsymbol: {}\n", yq(mint), yq(symbol)));
    if !name.is_empty() {
        s.push_str(&format!("name: {}\n", yq(name)));
    }
    if !creator.is_empty() {
        s.push_str(&format!("creator: {}\n", yq(creator)));
    }
    s.push_str("tags: [coin]\n---\n\n");
    s.push_str(&format!("# {} ({})\n\n", if symbol.is_empty() { mint } else { symbol }, mint));
    if seen_ms > 0 {
        s.push_str(&format!("First seen by the bot: {}\n\n", iso_local(seen_ms)));
    }
    s.push_str(&format!("[Token on Solscan]({})\n\n", solscan(mint)));
    s.push_str("## Verdicts history (Scam Shield)\n\n");
    if decisions.is_empty() {
        s.push_str("No Scam Shield rows are stored for this coin.\n\n");
    } else {
        s.push_str("| Time | Stage | Outcome | Reason | Detail | Verdict |\n|---|---|---|---|---|---|\n");
        for d in decisions {
            s.push_str(&format!("| {} | {} | {} | {} | {} | {} |\n", iso_local(d.ts), cell(&d.stage), cell(&d.outcome), cell(&d.reason), cell(&d.detail), cell(&d.verdict)));
        }
        s.push('\n');
    }
    s.push_str(&launch_section(decisions));
    s.push_str("\n## Trades\n\n");
    if trades.is_empty() {
        s.push_str("The bot did not trade this coin.\n\n");
    }
    for p in trades {
        s.push_str(&format!("- [[Trades/{}]]: {} SOL ({}), {}\n", sanitize_name(&trade_note_name(p)).trim_end_matches(".md"), sol(p.pnl_sol), cell(&p.exit_reason), iso_local(p.exit_ms.unwrap_or(p.entry_ms))));
    }
    if !notes.is_empty() {
        s.push_str("\n## Learning notes\n\n");
        for (ts, kind, text, src, _) in notes {
            s.push_str(&format!("- {} ({}): {}{}\n", iso_local(*ts), kind, text, if src.starts_with("http") { format!(" <{src}>") } else { String::new() }));
        }
    }
    s.push_str("\n[[Index]]\n");
    s
}

pub struct DayData {
    pub date: String,
    /// The market mode changes of the day and what each trade of the day did per mode (SPEC 6e).
    pub modes: Vec<crate::market_mode::ModeLogRow>,
    pub lane_modes: Vec<crate::market_mode::LaneMode>,
    pub trades: Vec<Position>,
    pub seen: u32,
    pub blocked: u32,
    pub scored: u32,
    pub picked: u32,
    pub bought: u32,
    /// Coins skipped because they are mayhem-mode or paired with a token other than SOL (our curve math does not hold).
    pub mayhem: u32,
    pub non_sol: u32,
}

pub fn render_day(d: &DayData) -> String {
    let lines: Vec<TradeLine> = d.trades.iter().map(TradeLine::from_position).collect();
    let sm = report::summarize(&d.date, &lines, 1.0);
    let mut s = String::new();
    s.push_str(&format!("---\n{MARKER}\ntype: day\ndate: {}\ntrades: {}\nwins: {}\nlosses: {}\npnl_sol: {}\ntags: [day]\n---\n\n", d.date, sm.trades, sm.wins, sm.losses, sol(sm.total_pnl_sol)));
    s.push_str(&format!("# {}\n\n", d.date));
    s.push_str("## Summary\n\n| | |\n|---|---|\n");
    s.push_str(&format!("| Trades | {} ({} wins, {} losses, win rate {:.0}%) |\n| Net P&L | {} SOL |\n| Fees | {} SOL |\n| Best / worst trade | {} / {} SOL |\n| Max drawdown | {} SOL |\n", sm.trades, sm.wins, sm.losses, sm.win_rate_pct, sol(sm.total_pnl_sol), sol(sm.fees_sol), sol(sm.best_sol), sol(sm.worst_sol), sol(sm.max_drawdown_sol)));
    if let Some(pf) = sm.profit_factor {
        s.push_str(&format!("| Profit factor | {pf:.2} |\n"));
    }
    s.push_str("\n## Funnel (counts from the database)\n\n| Step | Coins |\n|---|---|\n");
    s.push_str(&format!("| Seen | {} |\n| Blocked by Scam Shield | {} |\n| Scored after the 60 s watch | {} |\n| Picked | {} |\n| Bought | {} |\n| Skipped: mayhem-mode coins (MAYHEM_MODE) | {} |\n| Skipped: paired with a token other than SOL (NON_SOL_QUOTE) | {} |\n\n", d.seen, d.blocked, d.scored, d.picked, d.bought, d.mayhem, d.non_sol));
    s.push_str("## Market mode\n\n");
    if d.modes.is_empty() {
        s.push_str("No market mode change was logged this day.\n\n");
    }
    for m in &d.modes {
        s.push_str(&format!("- {}: {} ({:+.0} points). {}\n", iso_local(m.ts), m.mode.name(), m.points, if m.reasons.is_empty() { "No factor moved it.".to_string() } else { cell(&m.reasons) }));
    }
    if !d.lane_modes.is_empty() {
        s.push_str("\nLanes per market mode (trades closed this day):\n\n| Lane | Mode | Trades | Wins | Net P&L (SOL) |\n|---|---|---|---|---|\n");
        for l in &d.lane_modes {
            s.push_str(&format!("| {} | {} | {} | {} | {} |\n", cell(&l.lane), l.mode, l.trades, l.wins, sol(l.pnl_sol)));
        }
    }
    s.push_str("\n## Trades\n\n");
    if d.trades.is_empty() {
        s.push_str("No trades closed this day.\n");
    }
    for p in &d.trades {
        s.push_str(&format!("- [[Trades/{}]]: {} {} SOL ({})\n", trade_note_name(p).trim_end_matches(".md"), p.symbol, sol(p.pnl_sol), cell(&p.exit_reason)));
    }
    s.push_str("\n[[Index]]\n");
    s
}

pub fn render_review(id: i64, ts: i64, trades: u32, r: &learning::ReviewResult) -> String {
    render_review_linked(id, ts, trades, r, &[])
}

/// The file name of a review note (momentum keeps the old name).
pub fn review_note_name(id: i64, ts: i64, n: u32, lane: &str) -> String {
    if lane.is_empty() || lane == learning::MAIN_LANE {
        format!("Lessons/{} review {id} ({n} trades).md", day_of(ts))
    } else {
        format!("Lessons/{} review {id} {lane} ({n} trades).md", day_of(ts))
    }
}

pub fn change_note_name(c: &learning::ChangeRow) -> String {
    format!("Lessons/{} change {} {}.md", day_of(c.ts), c.id, c.key)
}

/// A wiki link to a note path like `Lessons/x.md` (each part sanitised the same way the writer does).
pub fn link_to(rel: &str) -> String {
    let parts: Vec<String> = rel.trim_end_matches(".md").split('/').map(sanitize_name).collect();
    format!("[[{}]]", parts.join("/").trim_end_matches(".md"))
}

/// A review note whose findings link to the trade notes behind them. `trade_notes` maps position id to its trade note name.
pub fn render_review_linked(id: i64, ts: i64, trades: u32, r: &learning::ReviewResult, trade_notes: &[(i64, String)]) -> String {
    let lane = if r.lane.is_empty() { learning::MAIN_LANE } else { r.lane.as_str() };
    let mut s = format!("---\n{MARKER}\ntype: review\nid: {id}\nlane: {}\nts: {}\ntrades_reviewed: {trades}\ntags: [lesson, review, {}]\n---\n\n# Learning review {id}, {lane} ({trades} trades)\n\n", yq(lane), yq(&iso_local(ts)), tag(lane));
    s.push_str("## Findings\n\n");
    if r.findings.is_empty() {
        s.push_str("No pattern was strong enough to report.\n");
    }
    for f in &r.findings {
        s.push_str(&format!("- **{} / {} ({})**: {}\n  - Evidence: {} trades here, win rate {:.0}%, average {} SOL. The rest: {} trades, win rate {:.0}%, average {} SOL.\n", cell(&f.feature), cell(&f.bucket), f.direction, f.text, f.n, f.win_rate_pct, sol(f.avg_pnl_sol), f.rest_n, f.rest_win_rate_pct, sol(f.rest_avg_pnl_sol)));
        let links: Vec<String> = f.trades.iter().filter_map(|id| trade_notes.iter().find(|(i, _)| i == id)).map(|(_, n)| format!("[[Trades/{}]]", n.trim_end_matches(".md"))).collect();
        if !links.is_empty() {
            let more = f.trades.len().saturating_sub(links.len().min(20));
            s.push_str(&format!("  - Trades behind it: {}{}\n", links.iter().take(20).cloned().collect::<Vec<_>>().join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }));
        }
    }
    if !r.exit_lines.is_empty() {
        s.push_str("\n## Exits\n\n");
        for l in &r.exit_lines {
            s.push_str(&format!("- {l}\n"));
        }
    }
    s.push_str("\n## Proposal\n\n");
    match &r.proposal {
        Some(p) => {
            s.push_str(&format!("{} ({}): {} to {}. {}\n", p.label, p.key, learning::trim(p.before), learning::trim(p.after), p.why));
            for e in &p.evidence {
                s.push_str(&format!("- {e}\n"));
            }
        }
        None => s.push_str("No change was proposed.\n"),
    }
    if !r.notes.is_empty() {
        s.push_str("\n## Notes\n\n");
        for n in &r.notes {
            s.push_str(&format!("- {n}\n"));
        }
    }
    s.push_str("\n[[Index]]\n");
    s
}

pub fn render_change(c: &learning::ChangeRow) -> String {
    let mut s = format!("---\n{MARKER}\ntype: change\nid: {}\nkey: {}\nstatus: {}\nbefore: {}\nafter: {}\ntags: [lesson, change, {}]\n---\n\n", c.id, yq(&c.key), yq(&c.status), learning::trim(c.before), learning::trim(c.after), tag(&c.status));
    s.push_str(&format!("# {} ({})\n\n#{}\n\n", c.label, c.status, tag(&c.status)));
    s.push_str(&format!("Proposed {}: {} to {}.\n\nWhy: {}\n\n", iso_local(c.ts), learning::trim(c.before), learning::trim(c.after), c.why));
    if !c.evidence.is_empty() {
        s.push_str("Evidence:\n\n");
        for e in &c.evidence {
            s.push_str(&format!("- {e}\n"));
        }
    }
    if !c.result.is_empty() {
        s.push_str(&format!("\nResult of the test: {}\n", c.result));
    }
    s.push_str("\n[[Index]]\n");
    s
}

/// A backtest result as a Lessons note, with the numbers and the holdout verdict (bootstrap range).
pub fn render_backtest(ts: i64, r: &crate::backtest::BtReport) -> String {
    let mut s = format!("---\n{MARKER}\ntype: backtest\nlane: {}\ntrades: {}\nholdout_trades: {}\nholdout_pass: {}\ntags: [lesson, backtest, lane/{}]\n---\n\n# Backtest, lane {}\n\n#lesson #backtest\n\n", yq(&r.lane), r.all.trades, r.holdout.trades, r.holdout_ok, tag(&r.lane), r.lane);
    s.push_str(&format!("Run {} on {} ({} launches, entry delay {} ms, size {} SOL). Skipped {} coins that overlap a feed gap and {} the lane cannot judge.\n\n", iso_local(ts), r.range, r.coins, r.delay_ms, sol(r.size_sol), r.skipped_gap, r.skipped_other));
    s.push_str("| Part | Trades | Win rate | Mean per trade | 95% range | Total SOL |\n|---|---|---|---|---|---|\n");
    for (n, x) in [("All", &r.all), ("Train", &r.train), ("Holdout", &r.holdout)] {
        let ci = match (x.ci_low_pct, x.ci_high_pct) {
            (Some(a), Some(b)) => format!("{a:+.2}% to {b:+.2}%"),
            _ => "n/a".into(),
        };
        s.push_str(&format!("| {n} | {} | {:.1}% | {:+.2}% | {ci} | {} |\n", x.trades, x.win_rate_pct, x.mean_ret_pct, sol(x.total_pnl_sol)));
    }
    s.push_str(&format!("\nHoldout verdict: {} {}\n\nLimits: checks that need the network (RugCheck, holders, funder, metadata, X) are not replayed, so the live bot would take fewer of these trades.\n\n[[Index]]\n", if r.holdout_ok { "passes." } else { "does not pass." }, r.holdout_note));
    s
}

pub fn render_efficiency(notes: &[(i64, String, String, String, String)]) -> String {
    let mut s = format!("---\n{MARKER}\ntype: efficiency\ntags: [lesson, efficiency]\n---\n\n# Efficiency notes\n\n");
    if notes.is_empty() {
        s.push_str("No notes recorded yet.\n");
    }
    for (ts, kind, text, src, mint) in notes.iter().rev() {
        s.push_str(&format!("- {} ({}): {}{}{}\n", iso_local(*ts), kind, text, if mint.is_empty() { String::new() } else { format!(" {}", coin_link(mint)) }, if src.starts_with("http") { format!(" <{src}>") } else { String::new() }));
    }
    s.push_str("\n[[Index]]\n");
    s
}

pub fn render_situation(ts: i64, kind: &str, title: &str, text: &str, mint: &str) -> String {
    let mut s = format!("---\n{MARKER}\ntype: situation\nkind: {}\nts: {}\ntags: [situation, {}]\n---\n\n# {}\n\n#situation #{}\n\n{}\n\nWhen: {}\n", yq(kind), yq(&iso_local(ts)), tag(kind), title, tag(kind), text, iso_local(ts));
    if !mint.is_empty() {
        s.push_str(&format!("\nCoin: {}\n", coin_link(mint)));
    }
    s.push_str(&format!("Day: [[Days/{}]] | [[Index]]\n", day_of(ts)));
    s
}

fn list_names(dir: &Path, newest: usize) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|it| it.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".md") && !n.starts_with('.')).collect())
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v.truncate(newest);
    v.into_iter().map(|n| n.trim_end_matches(".md").to_string()).collect()
}

pub fn render_index(vault: &Path, trade_count: usize, now_ms: i64) -> String {
    let root = vault.join(FOLDER);
    let mut s = format!("---\n{MARKER}\ntype: index\ntags: [index]\n---\n\n# Claude Trader memory\n\nWritten by the bot from its own database. Paper trading only. Updated {}.\n\n{} closed trades are in the database. What it has learned so far: [[Memory]].\n\n", iso_local(now_ms), trade_count);
    for (title, folder, n) in [("Recent trades", "Trades", 15), ("Days", "Days", 14), ("Lessons", "Lessons", 15), ("Situations", "Situations", 15), ("Followed X accounts", "Accounts", 30)] {
        s.push_str(&format!("## {title}\n\n"));
        let names = list_names(&root.join(folder), n);
        if names.is_empty() {
            s.push_str("Nothing yet.\n");
        }
        for nm in names {
            s.push_str(&format!("- [[{folder}/{nm}]]\n"));
        }
        s.push('\n');
    }
    s
}

// ------------------------------------------------------------------ writing from the database

fn root_if_on(db: &Db) -> Option<(PathBuf, VaultSettings)> {
    let s = VaultSettings::load(db);
    if !s.connected() {
        return None;
    }
    let root = PathBuf::from(&s.path);
    if !root.is_dir() {
        db.kv_set(ERROR_KEY, "The vault folder is not there any more. Choose it again in Settings > Connectors.");
        return None;
    }
    Some((root, s))
}

fn put(db: &Db, root: &Path, rel: &str, content: &str) -> Option<Wrote> {
    match write_note(root, rel, content) {
        Ok(w) => Some(w),
        Err(e) => {
            db.kv_set(ERROR_KEY, &e);
            None
        }
    }
}

fn write_trade(db: &Db, root: &Path, st: &VaultSettings, p: &Position) {
    if p.kind != "trade" || p.state != crate::position::PosState::Closed {
        return;
    }
    let decisions = db.decisions_for_mint(&p.mint);
    if st.trades {
        let feats = learning::features_for(db, p.id);
        let j = learning::journal_row_for(db, p.id);
        put(db, root, &format!("Trades/{}", trade_note_name(p)), &render_trade(p, feats.as_ref(), j.as_ref(), &decisions));
    }
    if st.coins {
        write_coin(db, root, &p.mint, &p.symbol, &decisions);
    }
    if st.days {
        let at = p.exit_ms.unwrap_or(p.entry_ms);
        write_day(db, root, &day_of(at), at);
    }
}

fn write_coin(db: &Db, root: &Path, mint: &str, symbol: &str, decisions: &[DecisionRow]) {
    let trades: Vec<Position> = db.closed_trades_of_mint(mint);
    let notes: Vec<_> = learning::notes_all(db).into_iter().filter(|n| n.4 == mint).collect();
    let (name, sym2, creator, seen) = db.token_name(mint).unwrap_or_default();
    let sym = if symbol.is_empty() { sym2 } else { symbol.to_string() };
    put(db, root, &format!("Coins/{}.md", sanitize_name(mint)), &render_coin(mint, &sym, &name, &creator, seen, decisions, &trades, &notes));
}

fn day_window(date: &str, any_ms_in_day: i64) -> (i64, i64) {
    let _ = date;
    let start = crate::timefmt::local_day_start(any_ms_in_day);
    // 36 h after the start is always inside the next local day (23 to 25 h days around a clock change)
    (start, crate::timefmt::local_day_start(start + 36 * 3_600_000))
}

/// The Days note of `date` (a moment inside it is `any_ms`). Real lanes only: the shadow tests and the learning lane are left out of
/// the totals, like the top bar. Nothing is written when the day had no real trade.
fn write_day(db: &Db, root: &Path, date: &str, any_ms: i64) {
    let (from, to) = day_window(date, any_ms);
    let trades = db.closed_trades_real_between(from, to);
    let Some(first) = trades.first() else { return };
    let at = first.exit_ms.unwrap_or(first.entry_ms);
    write_day_at(db, root, date, trades, at);
}

/// The Days note of `date` (a moment inside it is `any_ms`), with or without trades.
fn write_day_at(db: &Db, root: &Path, date: &str, trades: Vec<Position>, any_ms: i64) {
    let (from, to) = day_window(date, any_ms);
    let modes = crate::market_mode::mode_log_between(db, from, to);
    let ids: std::collections::HashMap<i64, String> = crate::market_mode::trade_modes(db);
    let lane_modes = crate::market_mode::by_mode(&trades.iter().filter(|p| !p.lane.starts_with("shadow")).map(|p| (p.lane.clone(), ids.get(&p.id).cloned().unwrap_or_default(), p.pnl_sol)).collect::<Vec<_>>());
    let (seen, blocked, scored, picked, bought) = db.day_counts(from, to);
    let mayhem = db.reason_count(from, to, "MAYHEM_MODE");
    let non_sol = db.reason_count(from, to, "NON_SOL_QUOTE");
    put(db, root, &format!("Days/{date}.md"), &render_day(&DayData { date: date.into(), modes, lane_modes, trades, seen, blocked, scored, picked, bought, mayhem, non_sol }));
}

/// Called when the market mode changes: today's Days note gets the new line (with or without trades). Does nothing when disconnected.
pub fn on_market_mode(db: &Db, now_ms: i64) {
    let Some((root, st)) = root_if_on(db) else { return };
    let _ = st;
    let date = day_of(now_ms);
    let (from, to) = day_window(&date, now_ms);
    write_day_at(db, &root, &date, db.closed_trades_real_between(from, to), now_ms);
}

/// What the Lessons folder looked like the last time it was written in this run, per vault folder.
#[derive(Clone, Copy, Default, PartialEq)]
struct LessonMark {
    /// Highest review id written (reviews are never edited, only added).
    review_max: i64,
    /// (rows, highest id, total text length) of the changes table and of the learning notes.
    changes: (i64, i64, i64),
    notes: (i64, i64, i64),
}

static LESSON_MARKS: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, LessonMark>>> = std::sync::Mutex::new(None);

fn lesson_mark_now(db: &Db) -> LessonMark {
    let q = |sql: &str| db.with_conn(|c| c.query_row(sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).unwrap_or((0, 0, 0)));
    LessonMark {
        review_max: db.with_conn(|c| c.query_row("SELECT COALESCE(MAX(id),0) FROM reviews", [], |r| r.get::<_, i64>(0)).unwrap_or(0)),
        changes: q("SELECT COUNT(*), COALESCE(MAX(id),0), COALESCE(SUM(LENGTH(json)),0) FROM changes"),
        notes: q("SELECT COUNT(*), COALESCE(MAX(id),0), COALESCE(SUM(LENGTH(text)),0) FROM learning_notes"),
    }
}

fn write_review(db: &Db, root: &Path, id: i64, ts: i64, n: u32, r: &learning::ReviewResult) {
    let mut names: Vec<(i64, String)> = vec![];
    for pid in r.findings.iter().flat_map(|f| f.trades.iter()) {
        if !names.iter().any(|(i, _)| i == pid) {
            if let Some(p) = db.position_by_id(*pid) {
                names.push((*pid, trade_note_name(&p)));
            }
        }
    }
    put(db, root, &review_note_name(id, ts, n, &r.lane), &render_review_linked(id, ts, n, r, &names));
}

/// Every lesson note, rewritten from the database (the full sync).
fn write_lessons(db: &Db, root: &Path) {
    for (id, ts, n, r) in learning::reviews_all(db) {
        write_review(db, root, id, ts, n, &r);
    }
    for c in learning::changes_all(db) {
        put(db, root, &change_note_name(&c), &render_change(&c));
    }
    put(db, root, "Lessons/Efficiency notes.md", &render_efficiency(&learning::notes_all(db)));
    LESSON_MARKS.lock().unwrap().get_or_insert_with(Default::default).insert(root.to_path_buf(), lesson_mark_now(db));
}

/// What a closed trade needs from the Lessons folder: only the notes that are new or changed since the last write. The first call in a
/// run does the full sync; after that a close that brought no new review, change or note costs a few counts and no file reads.
fn write_lessons_for_close(db: &Db, root: &Path) {
    let before = LESSON_MARKS.lock().unwrap().as_ref().and_then(|m| m.get(root).copied());
    let Some(before) = before else { return write_lessons(db, root) };
    let now = lesson_mark_now(db);
    if now == before {
        return;
    }
    if now.review_max > before.review_max {
        for (id, ts, n, r) in learning::reviews_all(db).into_iter().filter(|(id, ..)| *id > before.review_max) {
            write_review(db, root, id, ts, n, &r);
        }
    }
    if now.changes != before.changes {
        for c in learning::changes_all(db) {
            put(db, root, &change_note_name(&c), &render_change(&c));
        }
    }
    if now.notes != before.notes {
        put(db, root, "Lessons/Efficiency notes.md", &render_efficiency(&learning::notes_all(db)));
    }
    LESSON_MARKS.lock().unwrap().get_or_insert_with(Default::default).insert(root.to_path_buf(), now);
}

fn write_index(db: &Db, root: &Path, now_ms: i64) {
    put(db, root, "Index.md", &render_index(root, db.closed_trades_count(), now_ms));
}

/// Called when a trade closes (after the learning journal row was written). Does nothing when disconnected.
pub fn on_trade_closed(db: &Db, p: &Position) {
    let Some((root, st)) = root_if_on(db) else { return };
    write_trade(db, &root, &st, p);
    if st.lessons {
        write_lessons_for_close(db, &root);
    }
    write_index(db, &root, p.exit_ms.unwrap_or(p.entry_ms));
}

// ------------------------------------------------------------------ Memory.md and Rules.md

pub const MY_NOTES_START: &str = "<!-- my-notes:start. Write anything between this line and the end line. The bot keeps it as it is and never reads it. -->";
pub const MY_NOTES_END: &str = "<!-- my-notes:end -->";

/// The user's own text between the two My notes marker lines of an existing Memory.md (empty when there is none).
pub fn my_notes_of(existing: &str) -> String {
    let Some(a) = existing.find(MY_NOTES_START) else { return String::new() };
    let rest = &existing[a + MY_NOTES_START.len()..];
    let Some(b) = rest.find(MY_NOTES_END) else { return String::new() };
    rest[..b].trim_matches('\n').to_string()
}

fn fmt_val(x: f64) -> String {
    learning::trim(x)
}

/// Memory.md: what each lane has learned, the tuned values against the shipped ones with the reason and evidence, rejected ideas,
/// open questions, the best and worst setups, and the user's own notes (kept as they are). Built only from `MemoryData`.
pub fn render_memory(m: &learning::MemoryData, my_notes: &str) -> String {
    let mut s = format!("---\n{MARKER}\ntype: memory\nupdated: {}\ntags: [memory]\n---\n\n# Claude Trader memory\n\n", yq(&iso_local(m.ts)));
    s.push_str("What the bot has learned so far, from its own database (the database is the source of truth; this note is a readable copy). Paper trading only. Rewritten after every closed trade and review, except My notes.\n\n");
    s.push_str("## My notes\n\n");
    s.push_str(MY_NOTES_START);
    s.push('\n');
    if my_notes.trim().is_empty() {
        s.push_str("\n");
    } else {
        s.push_str(my_notes);
        s.push('\n');
    }
    s.push_str(MY_NOTES_END);
    s.push_str("\n\nRules the bot can follow go in a separate note, Rules.md, in this folder. See the Rules.md help in the app (Settings). It only reads lane on/off and a few never-trade filters, and asks you before using them.\n\n");
    s.push_str("## What each lane has learned\n\n");
    if m.lanes.is_empty() {
        s.push_str("Nothing yet.\n\n");
    }
    for l in &m.lanes {
        s.push_str(&format!("### {}\n\n", l.lane));
        let wr = if l.closed > 0 { format!(", {:.0}% won", l.wins as f64 / l.closed as f64 * 100.0) } else { String::new() };
        s.push_str(&format!("- {} closed trade(s){wr}, net {} SOL. {} review(s) so far; the next one after {} more trade(s) (every {}).\n", l.closed, sol(l.net_sol), l.reviews, l.next_review_in, l.review_every));
        match &l.last_review {
            Some(r) => {
                if r.result.findings.is_empty() {
                    s.push_str(&format!("- Last review ({} trades): {}\n", r.trades_reviewed, r.result.notes.first().cloned().unwrap_or_else(|| "no pattern".into())));
                } else {
                    s.push_str(&format!("- Last review ({} trades) found:\n", r.trades_reviewed));
                    for f in r.result.findings.iter().take(4) {
                        s.push_str(&format!("  - {}\n", f.text));
                    }
                }
            }
            None => s.push_str("- No review yet.\n"),
        }
        if let (Some(t), Some(p)) = (&l.test, &l.test_progress) {
            s.push_str(&format!("- Testing now: {} {} to {} ({} of {} test trades). Test lane net {} SOL, lane net {} SOL over the same time.\n", t.label, fmt_val(t.before), fmt_val(t.after), p.main_done, p.target, sol(p.shadow.net_sol), sol(p.main.net_sol)));
        }
        let changed: Vec<&learning::TunedValue> = l.tuned.iter().filter(|t| (t.value - t.default).abs() > 1e-9).collect();
        if changed.is_empty() {
            s.push_str("- Runs on the shipped values.\n");
        } else {
            for t in changed {
                s.push_str(&format!("- Tuned: {} is {} (shipped {}).\n", t.label, fmt_val(t.value), fmt_val(t.default)));
            }
        }
        let gates: Vec<&learning::GateStat> = l.gates.iter().filter(|g| g.n > 0).collect();
        if !gates.is_empty() {
            s.push_str("\n| Gate | Coins followed | Missed winners | Dodged losers | No data | Average simulated |\n|---|---|---|---|---|---|\n");
            for g in gates {
                s.push_str(&format!("| {} | {} | {} | {} | {} | {:+.1}% |\n", cell(&g.label), g.n, g.missed_winners, g.dodged_losers, g.unknown, g.mean_sim_pct));
            }
        }
        s.push('\n');
    }
    s.push_str("## Tuned values against the shipped values\n\n");
    let mut any = false;
    for l in &m.lanes {
        for t in l.tuned.iter().filter(|t| (t.value - t.default).abs() > 1e-9) {
            any = true;
            s.push_str(&format!("- **{}, {}**: {} now, shipped {} (allowed {} to {}).", l.lane, t.label, fmt_val(t.value), fmt_val(t.default), fmt_val(t.lo), fmt_val(t.hi)));
            if !t.reason.is_empty() {
                s.push_str(&format!(" Why: {}", t.reason));
            }
            s.push('\n');
            for e in &t.evidence {
                s.push_str(&format!("  - Evidence: {e}\n"));
            }
        }
    }
    if !any {
        s.push_str("Every lane runs on its shipped values. A value changes only after a review finds a pattern AND a separate test lane shows a real average profit (the low end of the 95% range above zero).\n");
    }
    s.push_str("\n## Rejected ideas and why\n\n");
    if m.rejected.is_empty() {
        s.push_str("None yet.\n");
    }
    for c in m.rejected.iter().rev().take(15) {
        s.push_str(&format!("- {}, {} {} to {} ({}): {} {}\n", c.lane, c.label, fmt_val(c.before), fmt_val(c.after), c.status, if c.result.is_empty() { "No result recorded." } else { c.result.as_str() }, link_to(&change_note_name(c))));
    }
    for (title, list, none) in [
        ("Open questions", &m.open_questions, "None right now."),
        ("Best setups so far", &m.best, "Not enough trades yet (a setup needs at least 5 trades)."),
        ("Worst setups so far", &m.worst, "Not enough trades yet (a setup needs at least 5 trades)."),
        ("Seen in every lane", &m.cross_lane, "Nothing holds in every lane yet."),
    ] {
        s.push_str(&format!("\n## {title}\n\n"));
        if list.is_empty() {
            s.push_str(none);
            s.push('\n');
        }
        for x in list.iter().take(20) {
            s.push_str(&format!("- {x}\n"));
        }
    }
    s.push_str("\n## Strategy allocator\n\n");
    if m.allocator.is_empty() {
        s.push_str("Nothing decided yet.\n");
    }
    for x in m.allocator.iter().take(30) {
        s.push_str(&format!("- {x}\n"));
    }
    s.push_str("\n## Learning mode\n\n");
    if m.learning_mode.is_empty() {
        s.push_str("Off, or nothing learned yet.\n");
    }
    for x in m.learning_mode.iter().take(20) {
        s.push_str(&format!("- {x}\n"));
    }
    s.push_str("\n## Your rules in use\n\n");
    match &m.rules {
        Some(r) if !r.directives.is_empty() => {
            for d in &r.directives {
                s.push_str(&format!("- {}\n", d.text()));
            }
        }
        _ => s.push_str("None. Rules from Rules.md are used only after you confirm them in the app.\n"),
    }
    s.push_str("\n[[Index]]\n");
    s
}

/// Rewrite Memory.md from the saved memory (does nothing when no vault is connected). My notes is kept.
pub fn write_memory(db: &Db, now_ms: i64) {
    let Some((root, _)) = root_if_on(db) else { return };
    let mut m = learning::memory_saved(db).unwrap_or_default();
    if m.ts == 0 {
        m.ts = now_ms;
    }
    m.allocator = db.kv_get("alloc.memory_lines").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    m.learning_mode = db.kv_get("lm.memory_lines").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    let existing = std::fs::read_to_string(root.join(FOLDER).join("Memory.md")).unwrap_or_default();
    put(db, &root, "Memory.md", &render_memory(&m, &my_notes_of(&existing)));
}

/// The weekly "Strategy league" note: standings and weight changes of the Strategy allocator (does nothing when no vault is connected).
/// One followed X account as a note (SPEC 4e-2): its record, and every signal it made with the link to the post.
pub fn render_account(a: &crate::xmon::follow::AccountView, signals: &[crate::xmon::follow::Signal], now_ms: i64) -> String {
    let h = &a.account.handle;
    let mut s = format!("---\n{MARKER}\ntype: followed-account\naccount: {}\ntags: [x-account, thesis-source, paper-only]\n---\n\n# @{h}\n\n#x-account\n\nFollowed since {}. Source: {}. {}.\n\n", yq(h), iso_local(a.account.added_ms), if a.account.source == "auto" { "accepted from Auto-discover" } else { "added by you" }, if a.account.muted { if a.account.muted_auto { "MUTED automatically" } else { "Muted by you" } } else { "Active" });
    s.push_str(&format!("{}\n\n", a.verdict));
    if a.account.muted && !a.account.mute_note.is_empty() {
        s.push_str(&format!("Mute note: {}\n\n", a.account.mute_note));
    }
    s.push_str(&format!("| Signals | Judged | Went up 50% | Went down 50% | Flat | Hit rate | Average after 30 min | Boost now |\n|---|---|---|---|---|---|---|---|\n| {} | {} | {} | {} | {} | {:.0}% | {:+.0}% | {:.1} points |\n\n", a.stats.signals, a.stats.judged, a.stats.hits, a.stats.misses, a.stats.flats, a.stats.hit_rate_pct, a.stats.avg_end_pct, a.points));
    s.push_str("## Signals\n\n");
    if signals.is_empty() {
        s.push_str("None yet.\n");
    }
    for g in signals {
        let what = if g.kind == "theme" { format!("theme \"{}\"", g.theme) } else { format!("{} ({})", if g.symbol.is_empty() { "unknown coin".to_string() } else { g.symbol.clone() }, g.kind) };
        let result = if g.state == "judged" { format!("{} (peak {:+.0}%, low {:+.0}%, end {:+.0}%)", g.outcome, g.peak_pct, g.low_pct, g.end_pct) } else { g.state.clone() };
        let skip = if g.skip_reason.is_empty() { String::new() } else { format!(" Skipped: {}.", g.skip_reason) };
        let coin = if g.mint.is_empty() { String::new() } else { format!(" {}", coin_link(&g.mint)) };
        s.push_str(&format!("- {}: {} {}, {}.{} [the post]({}){}\n", iso_local(g.ts), a.account.handle, what, result, skip, g.post_url, coin));
    }
    s.push_str(&format!("\nUpdated {}. [[Index]]\n", iso_local(now_ms)));
    s
}

pub fn on_follow_account(db: &Db, a: &crate::xmon::follow::AccountView, signals: &[crate::xmon::follow::Signal], now_ms: i64) {
    let Some((root, _)) = root_if_on(db) else { return };
    put(db, &root, &format!("Accounts/@{}.md", a.account.handle), &render_account(a, signals, now_ms));
}

pub fn on_strategy_league(db: &Db, now_ms: i64, text: &str) {
    let Some((root, st)) = root_if_on(db) else { return };
    if !st.lessons {
        return;
    }
    let body = format!("---\n{MARKER}\ntype: strategy-league\ntags: [lesson, strategy-league, paper-only]\n---\n\n# Strategy league\n\n#lesson #strategy-league\n\nWeek ending {}.\n\n{text}\n[[Index]]\n", iso_local(now_ms));
    put(db, &root, &format!("Lessons/{} Strategy league.md", day_of(now_ms)), &body);
    write_index(db, &root, now_ms);
}

/// Learning mode moved or refit: a Lessons note for the day with what it learned and every change (does nothing when no vault is connected),
/// and Memory.md is rewritten.
pub fn on_learning_mode(db: &Db, now_ms: i64, lines: &[String]) {
    let Some((root, st)) = root_if_on(db) else { return };
    if st.lessons && !lines.is_empty() {
        let mut body = format!("---\n{MARKER}\ntype: learning-mode\ntags: [lesson, learning-mode, paper-only]\n---\n\n# Learning mode\n\n#lesson #learning-mode\n\nUpdated {}.\n\n", iso_local(now_ms));
        for x in lines {
            body.push_str(&format!("- {x}\n"));
        }
        body.push_str("\n[[Index]]\n");
        put(db, &root, &format!("Lessons/{} Learning mode.md", day_of(now_ms)), &body);
        write_index(db, &root, now_ms);
    }
    write_memory(db, now_ms);
}

/// obsidian:// link that opens Memory.md (empty when no vault is connected).
pub fn memory_url(db: &Db) -> String {
    let s = VaultSettings::load(db);
    if !s.connected() {
        return String::new();
    }
    let path = Path::new(&s.path).join(FOLDER).join("Memory.md");
    let raw = path.to_string_lossy();
    let mut enc = String::new();
    for b in raw.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => enc.push(*b as char),
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    format!("obsidian://open?path={enc}")
}

/// The user's `Claude Trader/Rules.md`, as untrusted text (it is only parsed by the fixed grammar in `learning::rules`).
/// Err when no vault is connected, Ok(None) when the note is not there.
pub fn read_rules(db: &Db) -> Result<Option<String>, String> {
    let Some((root, _)) = root_if_on(db) else { return Err("No vault is connected, so there is no Rules.md to read.".into()) };
    let p = root.join(FOLDER).join("Rules.md");
    let Ok(meta) = std::fs::symlink_metadata(&p) else { return Ok(None) };
    if !meta.is_file() {
        return Err("Rules.md is not a plain file, so it was not read.".into());
    }
    if meta.len() > 1024 * 1024 {
        return Err("Rules.md is larger than 1 MB, so it was not read.".into());
    }
    let bytes = std::fs::read(&p).map_err(|e| format!("Could not read Rules.md: {e}"))?;
    Ok(Some(String::from_utf8_lossy(&bytes).to_string()))
}

/// A backtest was run with a database given: write one Lessons note per lane (does nothing when the vault is not connected).
pub fn on_backtest(db: &Db, now_ms: i64, reports: &[crate::backtest::BtReport]) {
    let Some((root, st)) = root_if_on(db) else { return };
    if !st.lessons {
        return;
    }
    for r in reports {
        put(db, &root, &format!("Lessons/{} backtest {}.md", day_of(now_ms), r.lane), &render_backtest(now_ms, r));
    }
    write_index(db, &root, now_ms);
}

/// A finished Strategy Lab run: one Lessons note with the leaderboard (does nothing when the vault is not connected).
pub fn on_lab(db: &Db, now_ms: i64, view: &crate::lab::LabView) {
    let Some((root, st)) = root_if_on(db) else { return };
    if !st.lessons {
        return;
    }
    put(db, &root, &format!("Lessons/{} strategy lab.md", day_of(now_ms)), &render_lab(now_ms, view));
    write_index(db, &root, now_ms);
}

pub fn render_lab(ts: i64, v: &crate::lab::LabView) -> String {
    let mut s = format!("---\n{MARKER}\ntype: strategy-lab\nlanes: {}\ntags: [lesson, strategy-lab, paper-only]\n---\n\n# Strategy Lab\n\n#lesson #strategy-lab\n\nRun {}. ", v.lanes.len(), iso_local(ts));
    s.push_str(&crate::lab::lessons_text(v));
    s.push_str("\n[[Index]]\n");
    s
}

/// After a learning change was approved or undone.
pub fn on_lessons_changed(db: &Db, now_ms: i64) {
    let Some((root, st)) = root_if_on(db) else { return };
    if st.lessons {
        write_lessons(db, &root);
        write_index(db, &root, now_ms);
    }
}

/// A notable event: kill switch, loss limit, feed warning, RugCheck outage, a missed coin. `key` makes the file name.
pub fn situation(db: &Db, ts: i64, kind: &str, title: &str, text: &str, mint: &str) {
    let Some((root, st)) = root_if_on(db) else { return };
    if !st.situations {
        return;
    }
    let stamp = iso_local(ts).replace('T', " ").chars().take(16).collect::<String>().replace(':', "-");
    let rel = format!("Situations/{stamp} {}.md", kind);
    put(db, &root, &rel, &render_situation(ts, kind, title, text, mint));
    if let Some(m) = Some(mint).filter(|m| !m.is_empty() && st.coins) {
        write_coin(db, &root, m, "", &db.decisions_for_mint(m));
    }
    write_index(db, &root, ts);
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BackfillResult {
    pub trades: u32,
    pub days: u32,
    pub coins: u32,
    pub lessons: u32,
    pub situations: u32,
    pub kept_yours: u32,
}

/// Write notes for every past closed trade, day, coin, review, change and missed-coin note from SQLite.
pub fn backfill(db: &Db) -> Result<BackfillResult, String> {
    let (root, st) = root_if_on(db).ok_or("Choose your vault folder first.")?;
    let mut r = BackfillResult::default();
    let trades = db.closed_trades_all();
    let mut days: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let mut coins = std::collections::BTreeSet::new();
    let count = |w: Option<Wrote>, kept: &mut u32| -> bool {
        if w == Some(Wrote::KeptYours) {
            *kept += 1;
        }
        matches!(w, Some(Wrote::New) | Some(Wrote::Updated) | Some(Wrote::Unchanged))
    };
    for p in &trades {
        let decisions = db.decisions_for_mint(&p.mint);
        if st.trades {
            let w = put(db, &root, &format!("Trades/{}", trade_note_name(p)), &render_trade(p, learning::features_for(db, p.id).as_ref(), learning::journal_row_for(db, p.id).as_ref(), &decisions));
            if count(w, &mut r.kept_yours) {
                r.trades += 1;
            }
        }
        let at = p.exit_ms.unwrap_or(p.entry_ms);
        days.insert(day_of(at), at);
        coins.insert((p.mint.clone(), p.symbol.clone()));
    }
    for (mint, _) in learning::notes_all(db).into_iter().filter(|n| !n.4.is_empty()).map(|n| (n.4, ())) {
        coins.insert((mint, String::new()));
    }
    if st.days {
        for (d, at) in &days {
            write_day(db, &root, d, *at);
            r.days += 1;
        }
    }
    if st.coins {
        let mut seen = std::collections::BTreeSet::new();
        for (m, s) in &coins {
            if seen.insert(m.clone()) {
                write_coin(db, &root, m, s, &db.decisions_for_mint(m));
                r.coins += 1;
            }
        }
    }
    if st.lessons {
        write_lessons(db, &root);
        r.lessons = (learning::reviews_all(db).len() + learning::changes_all(db).len() + 1) as u32;
    }
    if st.situations {
        for (ts, kind, text, _src, mint) in learning::notes_all(db) {
            if kind == "missed" {
                situation_raw(db, &root, ts, "missed-coin", "Missed coin", &text, &mint);
                r.situations += 1;
            }
        }
    }
    write_index(db, &root, trades.last().and_then(|p| p.exit_ms).unwrap_or(0));
    Ok(r)
}

fn situation_raw(db: &Db, root: &Path, ts: i64, kind: &str, title: &str, text: &str, mint: &str) {
    let stamp = iso_local(ts).replace('T', " ").chars().take(16).collect::<String>().replace(':', "-");
    let sym = text.split_whitespace().nth(1).unwrap_or("");
    put(db, root, &format!("Situations/{stamp} {kind} {sym}.md"), &render_situation(ts, kind, title, text, mint));
}

/// A missed coin that scored 80 or more, with what the price did next (the text carries the real numbers).
pub fn missed_coin(db: &Db, ts: i64, score: f64, text: &str, mint: &str) {
    if score < learning::MISSED_MIN_SCORE {
        return;
    }
    let Some((root, st)) = root_if_on(db) else { return };
    if st.situations {
        situation_raw(db, &root, ts, "missed-coin", "Missed coin", text, mint);
    }
    if st.lessons {
        put(db, &root, "Lessons/Efficiency notes.md", &render_efficiency(&learning::notes_all(db)));
    }
    write_index(db, &root, ts);
}

// ------------------------------------------------------------------ the Test button

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VaultTest {
    pub ok: bool,
    pub message: String,
}

/// Writes `Claude Trader/Test note.md`, reads it back and compares.
pub fn test(db: &Db, now_ms: i64) -> VaultTest {
    let s = VaultSettings::load(db);
    if !s.connected() {
        return VaultTest { ok: false, message: "Choose your vault folder first.".into() };
    }
    let root = PathBuf::from(&s.path);
    if !root.is_dir() {
        return VaultTest { ok: false, message: "That folder is not there any more. Choose it again.".into() };
    }
    let body = format!("---\n{MARKER}\ntype: test\n---\n\n# Test note\n\nClaude Trader wrote this at {}. You can delete this note.\n\n[[Index]]\n", iso_local(now_ms));
    match write_note(&root, "Test note.md", &body) {
        Ok(Wrote::KeptYours) => VaultTest { ok: false, message: "A note called Test note.md that Claude Trader did not write is already there. It was left alone.".into() },
        Ok(_) => {
            let back = std::fs::read_to_string(root.join(FOLDER).join("Test note.md")).unwrap_or_default();
            if back == body {
                let hint = if root.join(".obsidian").is_dir() { "Open Obsidian and look for the Claude Trader folder." } else { "This folder has no .obsidian folder yet, so open it once in Obsidian (Open folder as vault) and look for the Claude Trader folder." };
                db.kv_del(ERROR_KEY);
                VaultTest { ok: true, message: format!("OK. Wrote and read back Claude Trader/Test note.md. {hint}") }
            } else {
                VaultTest { ok: false, message: "The note was written but reading it back gave different text.".into() }
            }
        }
        Err(e) => VaultTest { ok: false, message: e },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::{PosState, StageSell};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ct-vault-{name}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const T0: i64 = 1_795_000_000_000;

    fn closed(id: i64, symbol: &str, pnl: f64, reason: &str) -> Position {
        let mut p = Position::new_buying("momentum", "MintAAA111", symbol, "Creator1", "Curve1", 0.1, T0, 150.0);
        p.id = id;
        p.state = PosState::Closed;
        p.entry_price = 2.5e-7;
        p.peak_price = 3.1e-7;
        p.tokens_initial = 400_000.0;
        p.tokens_sold = 400_000.0;
        p.gross_exit_sol = 0.12;
        p.realized_sol = 0.118;
        p.fees.pump_fun = 0.001;
        p.fees.priority = 0.0002;
        p.exit_ms = Some(T0 + 95_000);
        p.exit_reason = reason.into();
        p.pnl_sol = pnl;
        p.pnl_pct = pnl / 0.1 * 100.0;
        p.stages = vec![StageSell { ts: T0 + 95_000, reason: reason.into(), tokens: 400_000.0, price: 3.0e-7, gross_sol: 0.12, net_sol: 0.118, fees_sol: 0.0012 }];
        p
    }

    fn decision(stage: &str, outcome: &str, reason: &str) -> DecisionRow {
        DecisionRow { ts: T0 - 60_000, mint: "MintAAA111".into(), symbol: "CAT".into(), stage: stage.into(), outcome: outcome.into(), reason: reason.into(), detail: "checked".into(), verdict: "ok".into() }
    }

    #[test]
    fn trade_note_is_built_from_the_data_only() {
        let p = closed(7, "CAT", 0.018, "trailing-stop");
        let f = EntryFeatures { score: 91.5, buyers: 12, buys: 30, sells: 5, ratio: 6.0, curve_sol: 9.25, age_seconds: 41.0, mcap_sol: 33.0, picked_ms: T0 - 1000, source_url: "https://x.com/cat".into(), ..Default::default() };
        let n = render_trade(&p, Some(&f), None, &[decision("chain", "pass", "")]);
        assert!(n.starts_with("---\ngenerated-by: claude-trader\n"));
        for must in ["symbol: \"CAT\"", "lane: \"momentum\"", "result: win", "#win", "#exit/trailing-stop", "[[Coins/MintAAA111]]", "[[Days/", "pump.fun fee | 0.001000", "priority fee | 0.000200", "Picker score 91.5", "12 buyers", "https://x.com/cat", "| chain | pass |", "solscan.io/token/MintAAA111", "No journal entry"] {
            assert!(n.contains(must), "missing {must:?} in\n{n}");
        }
        let loss = render_trade(&closed(8, "DOG", -0.02, "hard-stop"), None, None, &[]);
        assert!(loss.contains("#loss") && loss.contains("result: loss") && loss.contains("The app did not save the entry numbers") && loss.contains("No Scam Shield rows"));
        assert!(!loss.contains("Picker score"), "nothing invented when there is no data");
    }

    #[test]
    fn file_names_are_sanitised() {
        assert_eq!(sanitize_name("a/b\\c:d*e?f\"g<h>i|j"), "a-b-c-d-e-f-g-h-i-j");
        let evil = sanitize_name("../../etc/passwd");
        assert!(!evil.contains('/') && !evil.contains('\\') && !evil.starts_with('.'), "{evil}");
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("nul.md"), "_nul.md");
        assert_eq!(sanitize_name("  .. "), "untitled");
        assert_eq!(sanitize_name("name. "), "name");
        assert!(sanitize_name(&"x".repeat(300)).len() <= 90);
        assert_eq!(sanitize_name("2026-11-27 $WIF 12.md"), "2026-11-27 $WIF 12.md");
        // a hostile symbol cannot escape the folder
        let p = closed(9, "../../Evil/Sym", 0.01, "max-hold");
        let name = trade_note_name(&p);
        assert!(!name.contains('/') && !name.contains('\\'), "{name}");
        let dir = tmp("names");
        write_note(&dir, &format!("Trades/{name}"), &format!("{MARKER}\n")).unwrap();
        assert!(dir.join(FOLDER).join("Trades").join(&name).is_file());
        assert!(!dir.join("Evil").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_are_atomic_and_never_touch_notes_that_are_not_ours() {
        let dir = tmp("atomic");
        assert_eq!(write_note(&dir, "Days/a.md", &format!("{MARKER}\none")).unwrap(), Wrote::New);
        assert_eq!(write_note(&dir, "Days/a.md", &format!("{MARKER}\none")).unwrap(), Wrote::Unchanged);
        assert_eq!(write_note(&dir, "Days/a.md", &format!("{MARKER}\ntwo")).unwrap(), Wrote::Updated);
        let leftovers: Vec<_> = std::fs::read_dir(dir.join(FOLDER).join("Days")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(leftovers, vec!["a.md".to_string()], "no temp file left behind");
        // a note the user wrote (no marker) is kept as it is
        let mine = dir.join(FOLDER).join("Days").join("mine.md");
        std::fs::write(&mine, "my own words").unwrap();
        assert_eq!(write_note(&dir, "Days/mine.md", &format!("{MARKER}\nbot")).unwrap(), Wrote::KeptYours);
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "my own words");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn db_with_trade(dir: &Path) -> (Db, Position) {
        let db = Db::open(":memory:").unwrap();
        learning::init(&db);
        let mut p = closed(0, "CAT", 0.018, "trailing-stop");
        p.id = db.insert_position(&p);
        db.save_position(&p);
        db.insert_decision(&decision("chain", "pass", ""));
        let _ = dir;
        (db, p)
    }

    #[test]
    fn nothing_is_written_while_disconnected() {
        let dir = tmp("off");
        let (db, p) = db_with_trade(&dir);
        assert!(!VaultSettings::load(&db).connected());
        on_trade_closed(&db, &p);
        situation(&db, T0, "kill-switch", "Kill switch", "x", "");
        missed_coin(&db, T0, 95.0, "Missed X", "m");
        on_lessons_changed(&db, T0);
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "the vault folder stays empty");
        assert!(backfill(&db).is_err());
        assert_eq!(test(&db, T0).ok, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connect_test_toggles_and_disconnect() {
        let dir = tmp("conn");
        let db = Db::open(":memory:").unwrap();
        assert!(connect(&db, dir.join("missing").to_str().unwrap()).is_err());
        let st = connect(&db, dir.to_str().unwrap()).unwrap();
        assert!(st.folder_exists && !st.looks_like_obsidian);
        std::fs::create_dir_all(dir.join(".obsidian")).unwrap();
        assert!(status(&db).looks_like_obsidian);
        let t = test(&db, T0);
        assert!(t.ok, "{}", t.message);
        assert!(std::fs::read_to_string(dir.join(FOLDER).join("Test note.md")).unwrap().contains("Claude Trader wrote this"));
        let mut s = VaultSettings::load(&db);
        s.trades = false;
        set_toggles(&db, &s);
        assert!(!VaultSettings::load(&db).trades && VaultSettings::load(&db).days);
        disconnect(&db);
        assert!(!VaultSettings::load(&db).connected());
        assert!(dir.join(FOLDER).join("Test note.md").is_file(), "disconnecting never deletes notes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_a_trade_writes_trade_coin_day_and_index_and_toggles_work() {
        let dir = tmp("close");
        let (db, p) = db_with_trade(&dir);
        connect(&db, dir.to_str().unwrap()).unwrap();
        let mut s = VaultSettings::load(&db);
        s.coins = false;
        s.save(&db);
        on_trade_closed(&db, &p);
        let root = dir.join(FOLDER);
        let trade = std::fs::read_to_string(root.join("Trades").join(trade_note_name(&p))).unwrap();
        assert!(trade.contains("| chain | pass |") && trade.contains("#win"));
        assert!(!root.join("Coins").exists(), "coins toggle off");
        let day = std::fs::read_to_string(root.join("Days").join(format!("{}.md", day_of(T0 + 95_000)))).unwrap();
        assert!(day.contains("| Trades | 1 (1 wins, 0 losses") && day.contains("[[Trades/"), "{day}");
        let idx = std::fs::read_to_string(root.join("Index.md")).unwrap();
        assert!(idx.contains("[[Trades/") && idx.contains("[[Days/"), "{idx}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_close_writes_only_the_new_lesson_notes() {
        let dir = tmp("lessons-incr");
        let (db, p) = db_with_trade(&dir);
        connect(&db, dir.to_str().unwrap()).unwrap();
        let review = |lane: &str, n: u32| learning::ReviewResult { lane: lane.into(), trades_reviewed: n, findings: vec![], exit_lines: vec![], proposal: None, notes: vec![] };
        let add = |lane: &str, n: u32| {
            let json = serde_json::to_string(&review(lane, n)).unwrap();
            db.with_conn(|c| c.execute("INSERT INTO reviews(ts,trades,json,lane) VALUES(?,?,?,?)", rusqlite::params![T0, n, json, lane]).unwrap());
        };
        add("momentum", 5);
        on_trade_closed(&db, &p); // first close in this run: full sync
        let lessons = dir.join(FOLDER).join("Lessons");
        let count = || std::fs::read_dir(&lessons).map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".md")).count()).unwrap_or(0);
        assert_eq!(count(), 2, "review plus efficiency note");
        // an old review note edited on disk is left alone by a later close that brought nothing new
        let first = std::fs::read_dir(&lessons).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().contains("review")).unwrap_or_else(|| std::fs::read_dir(&lessons).unwrap().flatten().next().unwrap().path());
        let before = std::fs::read_to_string(&first).unwrap();
        std::fs::write(&first, format!("{before}\nedited")).unwrap();
        on_trade_closed(&db, &p);
        assert!(std::fs::read_to_string(&first).unwrap().ends_with("edited"), "nothing new, nothing rewritten");
        add("momentum", 10);
        on_trade_closed(&db, &p);
        assert_eq!(count(), 3, "the new review note appeared");
        assert!(std::fs::read_to_string(&first).unwrap().ends_with("edited"), "the old review note was not rewritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_closed_trade_in_every_lane_writes_a_trade_note_tagged_with_its_lane() {
        let dir = tmp("lanes");
        let db = Db::open(":memory:").unwrap();
        learning::init(&db);
        connect(&db, dir.to_str().unwrap()).unwrap();
        for (i, lane) in ["momentum", "dip-40pct", "deep-sprint", "shadow"].iter().enumerate() {
            let mut p = closed(0, "CAT", 0.01 + i as f64 * 0.001, "trailing-stop");
            p.lane = lane.to_string();
            p.mint = format!("Mint{lane}111");
            p.id = db.insert_position(&p);
            db.save_position(&p);
            on_trade_closed(&db, &p);
            let note = std::fs::read_to_string(dir.join(FOLDER).join("Trades").join(trade_note_name(&p))).unwrap_or_else(|e| panic!("{lane}: {e}"));
            assert!(note.contains(&format!("lane: \"{lane}\"")) && note.contains(&format!("#lane/{lane}")), "{lane}\n{note}");
            assert_eq!(note.contains("deep-curve sprint lane (paper only)"), *lane == "deep-sprint", "{lane}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn funder_verdict_graded_values_sprint_rows_and_skip_counts_reach_the_coin_trade_and_day_notes() {
        let dir = tmp("signals");
        let db = Db::open(":memory:").unwrap();
        learning::init(&db);
        let mut p = closed(0, "CAT", 0.018, "reserve-stop-peak");
        p.lane = "deep-sprint".into();
        p.id = db.insert_position(&p);
        db.save_position(&p);
        let row = |stage: &str, outcome: &str, reason: &str, detail: &str| DecisionRow { ts: T0 - 30_000, mint: "MintAAA111".into(), symbol: "CAT".into(), stage: stage.into(), outcome: outcome.into(), reason: reason.into(), detail: detail.into(), verdict: String::new() };
        db.insert_decision(&row("funder", "pass", "", "Funded by FundrAAA; 0 of 3 other creator(s) it funded are serial dead launchers."));
        db.insert_decision(&row("launch-grade", "pass", "", "3 launch-slot wallet(s), 2 buy(s) in the creation slot, could pull 4.20 SOL (biggest 2.10 SOL), hold 5.3% of supply"));
        db.insert_decision(&row("sprint", "pass", "", "Sprint entry: 45.0 SOL in the curve, 80 slots old, 34 buyer wallets."));
        // two skipped coins on the same day
        for (m, r) in [("MayhemCoin1", "MAYHEM_MODE"), ("MayhemCoin2", "MAYHEM_MODE"), ("UsdcCoin1", "NON_SOL_QUOTE")] {
            db.insert_decision(&DecisionRow { ts: T0 - 20_000, mint: m.into(), symbol: "X".into(), stage: "cheap-prefilter".into(), outcome: "block".into(), reason: r.into(), detail: "skipped".into(), verdict: String::new() });
        }
        connect(&db, dir.to_str().unwrap()).unwrap();
        on_trade_closed(&db, &p);
        let root = dir.join(FOLDER);
        let trade = std::fs::read_to_string(root.join("Trades").join(trade_note_name(&p))).unwrap();
        let coin = std::fs::read_to_string(root.join("Coins").join("MintAAA111.md")).unwrap();
        for note in [&trade, &coin] {
            for must in ["Creator funder chain", "0 of 3 other creator(s)", "Graded launch-slot check", "could pull 4.20 SOL (biggest 2.10 SOL)", "hold 5.3% of supply", "Deep sprint lane", "45.0 SOL in the curve"] {
                assert!(note.contains(must), "missing {must:?} in\n{note}");
            }
        }
        let day = std::fs::read_to_string(root.join("Days").join(format!("{}.md", day_of(T0 + 95_000)))).unwrap();
        assert!(day.contains("(MAYHEM_MODE) | 2 |") && day.contains("(NON_SOL_QUOTE) | 1 |"), "{day}");
        // a serial dead-launcher funder becomes a Situation note and puts the coin note in the vault
        situation(&db, T0, "funder-serial-dead", "Serial dead-launcher funder behind RUG", "RUG The creator wallet was funded by FundrAAA, which also funded 3 other creators whose coins mostly died.", "MintAAA111");
        let sit: Vec<String> = std::fs::read_dir(root.join("Situations")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(sit.iter().any(|n| n.contains("funder-serial-dead")), "{sit:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backtest_results_and_bootstrap_promotion_decisions_become_lessons_notes_with_the_numbers() {
        let dir = tmp("lessons-bt");
        let db = Db::open(":memory:").unwrap();
        learning::init(&db);
        connect(&db, dir.to_str().unwrap()).unwrap();
        let cfg = crate::Config::from_json(include_str!("../../config.json")).unwrap();
        let rec = crate::recorder::Recording::default();
        let r = crate::backtest::run(&rec, &crate::backtest::BtOpts::new("deep-sprint", cfg));
        on_backtest(&db, T0, &[r]);
        let root = dir.join(FOLDER);
        let n = std::fs::read_to_string(root.join("Lessons").join(format!("{} backtest deep-sprint.md", day_of(T0)))).unwrap();
        for must in ["type: backtest", "lane/deep-sprint", "| Holdout |", "Holdout verdict: does not pass", "Not enough holdout trades"] {
            assert!(n.contains(must), "missing {must:?} in\n{n}");
        }
        // lessons switched off: nothing is written
        let mut s = VaultSettings::load(&db);
        s.lessons = false;
        s.save(&db);
        std::fs::remove_dir_all(root.join("Lessons")).unwrap();
        on_backtest(&db, T0, &[crate::backtest::run(&rec, &crate::backtest::BtOpts::new("momentum", crate::Config::from_json(include_str!("../../config.json")).unwrap()))]);
        assert!(!root.join("Lessons").exists());
        // a promotion decision (the learning change note) carries the bootstrap numbers
        let ch = learning::ChangeRow { id: 3, ts: T0, lane: "momentum".into(), key: "entry.curveSolMin".into(), label: "Smallest curve".into(), before: 4.0, after: 4.8, status: "applied".into(), why: "w".into(), evidence: vec![], result: crate::learning::promotion_verdict(&[-0.01; 25], &(0..30).map(|i| if i % 5 == 0 { -0.02 } else { 0.04 }).collect::<Vec<f64>>(), 20, 2000).1, start_ms: 0, main_start: 0, target: 30, done_ms: T0 };
        let note = render_change(&ch);
        assert!(note.contains("95% range") && note.contains("the lower end is above 0") && note.contains("30 trades"), "{note}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfill_writes_past_trades_days_coins_lessons_and_missed_coins() {
        let dir = tmp("back");
        let (db, p) = db_with_trade(&dir);
        let mut p2 = closed(0, "DOG", -0.02, "hard-stop");
        p2.mint = "MintBBB222".into();
        p2.id = db.insert_position(&p2);
        db.save_position(&p2);
        db.with_conn(|c| {
            c.execute("INSERT INTO reviews(ts,trades,json) VALUES(?,?,?)", rusqlite::params![T0, 20, serde_json::to_string(&learning::ReviewResult { trades_reviewed: 20, ..Default::default() }).unwrap()]).unwrap();
        });
        db.with_conn(|c| {
            c.execute("INSERT INTO learning_notes(ts,kind,text,source_url,mint) VALUES(?,?,?,?,?)", rusqlite::params![T0, "missed", "Missed RUDOLPH (score 94.5): blocked by x.", "", "MintCCC333"]).unwrap();
        });
        connect(&db, dir.to_str().unwrap()).unwrap();
        let r = backfill(&db).unwrap();
        assert_eq!((r.trades, r.days, r.coins), (2, 1, 3), "{r:?}");
        let root = dir.join(FOLDER);
        assert!(root.join("Trades").join(trade_note_name(&p)).is_file());
        assert!(root.join("Coins/MintBBB222.md").is_file() && root.join("Coins/MintCCC333.md").is_file());
        assert!(std::fs::read_dir(root.join("Lessons")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("review 1 (20 trades)")));
        assert!(std::fs::read_dir(root.join("Situations")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("missed-coin RUDOLPH")));
        let again = backfill(&db).unwrap();
        assert_eq!(again.trades, 2, "running it twice is harmless");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missed_coins_under_80_are_not_written() {
        let dir = tmp("missed");
        let db = Db::open(":memory:").unwrap();
        learning::init(&db);
        connect(&db, dir.to_str().unwrap()).unwrap();
        missed_coin(&db, T0, 79.9, "Missed LOW (score 79.9): blocked.", "m1");
        assert!(!dir.join(FOLDER).join("Situations").exists());
        missed_coin(&db, T0, 90.0, "Missed HIGH (score 90.0): blocked. Over the next 5 minutes the price ended +12%.", "m2");
        let f: Vec<_> = std::fs::read_dir(dir.join(FOLDER).join("Situations")).unwrap().flatten().collect();
        assert_eq!(f.len(), 1);
        assert!(std::fs::read_to_string(f[0].path()).unwrap().contains("ended +12%"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_md_is_written_from_the_saved_memory_and_keeps_my_notes() {
        let mut m = learning::MemoryData { ts: T0, ..Default::default() };
        m.lanes.push(learning::LaneLearning { lane: "breakout".into(), closed: 20, wins: 10, net_sol: 0.01, review_every: 20, next_review_in: 20, reviews: 1, tuned: vec![learning::TunedValue { key: "breakout.minRealSol".into(), label: "SOL in the curve needed".into(), kind: "entry".into(), default: 20.0, value: 24.0, lo: 16.0, hi: 24.0, reason: "Weak under 5 SOL".into(), evidence: vec!["curve SOL at entry, under 5 SOL: 10 trades".into()], change_id: 3 }], gates: vec![learning::GateStat { label: "SOL in the curve needed".into(), n: 17, missed_winners: 12, dodged_losers: 4, unknown: 1, mean_sim_pct: 20.0, ..Default::default() }], ..Default::default() });
        m.open_questions.push("breakout: is it better?".into());
        let s = render_memory(&m, "my own idea\nsecond line");
        for want in ["### breakout", "Tuned: SOL in the curve needed is 24 (shipped 20)", "Why: Weak under 5 SOL", "Evidence: curve SOL at entry", "| SOL in the curve needed | 17 | 12 | 4 | 1 | +20.0% |", "breakout: is it better?", "## Rejected ideas and why", "my own idea\nsecond line", MARKER] {
            assert!(s.contains(want), "{want}\n{s}");
        }
        assert_eq!(my_notes_of(&s), "my own idea\nsecond line");
        assert!(!s.contains('\u{2014}'));
        // on disk: my notes survive a rewrite; reconnecting rewrites a deleted Memory.md
        let dir = tmp("mem");
        let db = Db::open(":memory:").unwrap();
        connect(&db, dir.to_str().unwrap()).unwrap();
        let f = dir.join(FOLDER).join("Memory.md");
        let body = std::fs::read_to_string(&f).unwrap().replace(MY_NOTES_START, &format!("{MY_NOTES_START}\nkeep me"));
        std::fs::write(&f, body).unwrap();
        write_memory(&db, T0);
        assert!(std::fs::read_to_string(&f).unwrap().contains("keep me"));
        std::fs::remove_file(&f).unwrap();
        connect(&db, dir.to_str().unwrap()).unwrap();
        assert!(f.exists());
        assert!(memory_url(&db).starts_with("obsidian://open?path="));
    }

    #[test]
    fn a_followed_account_gets_a_note_with_its_record_and_a_link_to_every_post() {
        use crate::xmon::follow::{Account, AccountView, Signal, Stats};
        let a = AccountView { account: Account { handle: "kolacct".into(), added_ms: T0 - 86_400_000, source: "auto".into(), muted: true, muted_auto: true, mute_note: "Only 4 of 15 judged signals (27%) went up 50%.".into(), ..Default::default() }, stats: Stats { signals: 16, judged: 15, hits: 4, misses: 7, flats: 4, hit_rate_pct: 26.7, avg_end_pct: -12.0, ..Default::default() }, points: 0.0, verdict: "Muted automatically. Only 4 of 15.".into() };
        let sigs = vec![Signal { ts: T0, handle: "kolacct".into(), post_url: "https://x.com/kolacct/status/9".into(), kind: "ticker".into(), mint: "MintAAA111".into(), symbol: "CAT".into(), state: "judged".into(), outcome: "miss".into(), peak_pct: 5.0, low_pct: -60.0, end_pct: -55.0, ..Default::default() }, Signal { ts: T0, handle: "kolacct".into(), post_url: "https://x.com/kolacct/status/10".into(), kind: "theme".into(), theme: "cyber".into(), state: "open".into(), skip_reason: "the coin already rose 80%".into(), ..Default::default() }];
        let n = render_account(&a, &sigs, T0);
        assert!(n.starts_with("---\ngenerated-by: claude-trader\n"));
        for must in ["# @kolacct", "accepted from Auto-discover", "MUTED automatically", "Only 4 of 15 judged signals", "| 16 | 15 | 4 | 7 | 4 | 27% | -12% | 0.0 points |", "[the post](https://x.com/kolacct/status/9)", "[[Coins/MintAAA111]]", "miss (peak +5%, low -60%, end -55%)", "theme \"cyber\"", "Skipped: the coin already rose 80%", "[[Index]]"] {
            assert!(n.contains(must), "missing {must:?} in\n{n}");
        }
        let dir = std::env::temp_dir().join(format!("ct-acct-note-{}", T0));
        std::fs::create_dir_all(&dir).unwrap();
        let w = write_note(&dir, "Accounts/@kolacct.md", &n).unwrap();
        assert_eq!(w, Wrote::New);
        assert!(dir.join("Claude Trader/Accounts/@kolacct.md").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
