//! Deribit through `Live` and back out of `Replay`: the BTC perpetual's trades and the nearest
//! expiry's near-the-money option chain, recorded into a fresh catalog for `--secs`, then replayed
//! from it through the same graph. What it checks is the storage claim and only that: every event the
//! live session wove comes back out of the catalog.

// the graph resolves its node set by trampolining between `#[node]` shims and the driver.
#![recursion_limit = "512"]

use std::{path::PathBuf, sync::Arc, time::Duration};

use clap::Parser;
use exchange_interactions::{
	ExchangeStream,
	adapters::generics::ws::WsError,
	deribit::{self, Contract, Listing, Note},
};
use trading_data::{
	Asset, Catalog, Cell, DepReads, Env, Exact, ExchangeName, Feed, Instrument, Lanes, LatencyConfig, Live, LiveClock, OptionTicker, OptionTickers, Pair, ReadClock, Replay, Scans, Sink, Slots,
	Stamped, Symbol, TradeCols, Trades, Ts, Vars, Witness, constant, node, required_lanes, slice_nudge,
};
use v_utils::TF_1MIN;

#[derive(Parser)]
#[command(about = "Record Deribit BTC through Live, then replay the recording")]
struct Cli {
	/// How long to record.
	#[arg(long)]
	secs: u64,
	/// Which strikes of the nearest expiry are streamed: those with |ln(strike / index)| at most this.
	#[arg(long)]
	moneyness: f64,
}

/// A contract's mid in the quote currency: an inverse option is quoted in the base, so its premium
/// is scaled by the venue's forward.
#[derive(Clone, Default)]
pub struct MidUsd;
impl Cell for MidUsd {
	type Out<'t> = &'t [f64];
}

#[node]
impl Scans for MidUsd {
	type Deps = (OptionTickers,);

	fn read<W: Witness>((tickers,): DepReads<'_, Self>, i: usize, env: &mut Env<'_, W>) -> Option<i64> {
		let t = tickers.at(i)?;
		// a one-sided quote has no mid: declined before the put, so no absent side reaches the body
		t.bid.zip(t.ask)?;
		env.put(t);
		Some(t.ts_ns())
	}

	fn body(&self, v: Vars) -> impl Slots {
		let (bid, ask, underlying) = (v.get::<0>(), v.get::<1>(), v.get::<2>());
		(bid + ask) * underlying * constant(0.5)
	}
}
slice_nudge!(MidUsd, f64);

trading_data::graph! {
	pub struct Graph;
	batches Batches;
	roots { trades: Trades[TradeCols], option_tickers: OptionTickers[OptionTicker] };
	out TickOut;
	outputs { bar: trading_data::Bars<{ TF_1MIN }>, mid: MidUsd }
}

impl<'t> From<Lanes<'t>> for Batches<'t> {
	fn from(l: Lanes<'t>) -> Self {
		Self {
			trades: l.trades,
			option_tickers: l.option_tickers,
		}
	}
}

#[derive(Debug, Default)]
struct Counts {
	trades: usize,
	tickers: usize,
	mids: usize,
}

fn run(feed: &mut impl Feed) -> Counts {
	let mut graph = Graph::default();
	let mut c = Counts::default();
	while let Some(l) = feed.next() {
		c.trades += l.trades.len();
		c.tickers += l.option_tickers.len();
		c.mids += graph.tick(l.ts_venue.as_nanos(), l.into()).mid.len();
	}
	c
}

async fn pump(mut stream: Box<dyn ExchangeStream<Item = Note>>, sink: Sink) -> WsError {
	loop {
		match stream.next().await {
			Ok(notes) =>
				for n in notes {
					match n {
						Note::Trades(b) => sink.trades(b),
						Note::Ticker(t) => sink.option_ticker(t),
					}
				},
			Err(e) => return e,
		}
	}
}

fn main() {
	rustls::crypto::ring::default_provider().install_default().expect("nothing installed one before main");
	let cli = Cli::parse();
	let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a current-thread runtime builds");

	let btc = Asset::new("BTC");
	let (listings, index) = rt.block_on(async { tokio::try_join!(deribit::instruments(btc), deribit::index_price(btc)) }).expect("Deribit reference data");
	let perp = listings.iter().find(|l| l.contract == Contract::Perpetual).expect("Deribit lists a BTC perpetual");
	let expiry = listings
		.iter()
		.filter_map(|l| match l.contract {
			Contract::Option(c) => Some(c.expiry),
			_ => None,
		})
		.min()
		.expect("Deribit lists BTC options");
	let chain: Vec<Listing> = listings
		.iter()
		.filter(|l| matches!(l.contract, Contract::Option(c) if c.expiry == expiry && (f64::from(c.strike) / index).ln().abs() <= cli.moneyness))
		.cloned()
		.collect();
	assert!(!chain.is_empty(), "no {expiry:?} strike within {} of the {index} index", cli.moneyness);
	println!("recording {} trades and {} options of {expiry:?} for {}s", perp.name, chain.len(), cli.secs);

	let symbol = Symbol::new(Pair::new("BTC", "USD"), Instrument::PerpInverse);
	// a catalog per run, so the replay below reads exactly this session back
	let catalog = Catalog::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tmp/deribit_cache")).join(std::process::id().to_string()));
	let mut live = Live::new(catalog.clone(), ExchangeName::Deribit, symbol, perp.prec, true, Arc::new(LiveClock));
	let sink = live.sink();
	let stream = deribit::stream(perp, &chain).expect("open the Deribit stream");
	let recorded = std::thread::scope(|s| {
		let consumer = s.spawn(|| run(&mut live));
		rt.block_on(async {
			tokio::select! {
				e = pump(stream, sink) => panic!("the Deribit stream ended: {e}"),
				() = tokio::time::sleep(Duration::from_secs(cli.secs)) => {}
			}
		});
		// the pump, and its sink, are gone: the feed drains what it holds and ends
		consumer.join().expect("the graph thread panicked")
	});

	let latency = LatencyConfig {
		p68: Duration::from_millis(10),
		p95: Duration::from_millis(30),
		p997: Duration::from_millis(90),
		seed: 1,
	};
	let read = ReadClock::from(Exact::from_nanos(100_000_000));
	let replayed = run(&mut Replay::new(&catalog, ExchangeName::Deribit, symbol, Ts::MIN, Ts::MAX, &required_lanes::<Graph>(), latency, read));
	println!("live   {recorded:?}
replay {replayed:?}
catalog {}", catalog.root().display());
	assert_eq!((recorded.trades, recorded.tickers), (replayed.trades, replayed.tickers), "the catalog lost or invented events");
}
