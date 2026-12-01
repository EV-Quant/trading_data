//! An option chain's top of book, one contract at a time.

use trading_data_dag::{Bump, Flat, Glance, Stamped};

use crate::{Local, PrecisionPriceQty, Ts, Venue};

/// What an option is, rather than what a venue calls it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OptionContract {
	pub expiry: Ts<Venue>,
	/// Whole units of the underlying's quote currency.
	pub strike: u32,
	pub kind: OptionKind,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, strum::Display)]
pub enum OptionKind {
	Call,
	Put,
}

/// One contract's best bid and ask. Carries its own precision for the reason [`BookDelta`](crate::BookDelta)
/// does: a chain's lane hands its rows out one at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionTicker {
	pub prec: PrecisionPriceQty,
	pub ts_venue_exec: Ts<Venue>,
	pub ts_local_recv: Ts<Local>,
	pub contract: OptionContract,
	/// Raw `(price, qty)`; `None` is an empty side.
	pub bid: Option<(i32, u32)>,
	pub ask: Option<(i32, u32)>,
	/// The venue's forward for this contract's expiry, in the underlying's quote currency. Not on any
	/// tick grid, so not raw.
	pub underlying: f64,
}

impl Stamped for OptionTicker {
	fn ts_ns(&self) -> i64 {
		self.ts_venue_exec.as_nanos()
	}
}

impl Bump for OptionTicker {
	fn bump(self, _slot: usize, _h: f64) -> (Self, f64) {
		(self, 0.0) // structural: a quote off the venue's tick is not a nearby quote
	}
}

impl Flat for OptionTicker {
	const ABSENTABLE: bool = true;
	const DIMS: &'static [usize] = &[3];

	fn flat(&self, out: &mut [f64]) -> bool {
		let price = |side: Option<(i32, u32)>| side.map_or(f64::NAN, |(p, _)| p as f64 / self.prec.price.scale());
		out.copy_from_slice(&[price(self.bid), price(self.ask), self.underlying]);
		true
	}
}

impl Glance for OptionTicker {
	fn glance(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		let price = |side: Option<(i32, u32)>| side.map_or("-".to_owned(), |(p, _)| (p as f64 / self.prec.price.scale()).to_string());
		write!(f, "{} {} {}/{}", self.contract.strike, self.contract.kind, price(self.bid), price(self.ask))
	}
}
