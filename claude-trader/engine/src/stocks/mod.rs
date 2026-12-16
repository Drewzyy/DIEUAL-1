//! US stock day trading, PAPER ONLY in this stage. A parallel stack next to the crypto one: nothing here submits an order anywhere.
//! The stock market data comes from the broker's free data feed; every fill is simulated locally by `ledger`.

pub mod calendar;
pub mod indicators;
pub mod ledger;
pub mod lanes;
pub mod news;
pub mod scanner;
