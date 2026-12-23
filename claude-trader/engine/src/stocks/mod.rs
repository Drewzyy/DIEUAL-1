//! US stock day trading, PAPER ONLY in this stage. A parallel stack next to the crypto one: nothing here submits an order anywhere.
//! The stock market data comes from the broker's free data feed; every fill is simulated locally by `ledger`.

pub mod calendar;
pub mod control;
pub mod extended;
pub mod indicators;
pub mod ledger;
pub mod lanes;
pub mod news;
pub mod scanner;
pub mod score;
pub mod alpaca;
pub mod edgar;
pub mod finnhub;
pub mod http;
pub mod secrets;

/// Where the SEC contact email is kept (a setting, not a secret).
pub const EMAIL_KEY: &str = "stocks.sec_email";
pub mod core;
pub mod settings;
pub mod view;
pub mod runtime;
pub mod econ;
pub mod features;
pub mod store;
pub mod matcher;
pub mod validate;
pub mod replay;
#[cfg(test)]
pub mod db_free;
pub mod history;
pub mod memory;
