//! The facade's `pub use` lists are the client's whole vocabulary, so they are read here as data:
//! once for the two pairing invariants that hold today only by hand, and once as a snapshot, so
//! adding or dropping a name is a reviewed diff rather than a side effect.

use std::{
	collections::BTreeSet,
	fs,
	path::{Path, PathBuf},
};

use syn::{ImplItem, Item, Type, UseTree, Visibility};
// the compile-time half of the shim pairing: an unpaired name here is an unresolved import.
#[expect(unused_imports, reason = "naming both halves of each pair is what this asserts")]
use trading_data::{
	__td_node_Bars, __td_node_Book, __td_node_Ema, __td_node_EmaWindow, __td_node_Gains, __td_node_Losses, __td_node_Ohlcs, __td_node_Rsi, __td_node_RsiDelta, __td_node_Volumes,
	__td_node_Wilder, __td_node_WilderWindow, __td_node_Zipf, Bars, Book, Ema, EmaWindow, Gains, Losses, Ohlcs, Rsi, RsiDelta, Volumes, Wilder, WilderWindow, Zipf,
};

/// The same pairs as data, checked against the facade below — so a pair added there cannot skip the
/// import that proves it has both halves.
const PAIRED: [&str; 13] = [
	"Bars", "Book", "Ema", "EmaWindow", "Gains", "Losses", "Ohlcs", "Rsi", "RsiDelta", "Volumes", "Wilder", "WilderWindow", "Zipf",
];

fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn parse(path: &Path) -> syn::File {
	syn::parse_file(&fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every name the facade re-exports, as `(crate, name)` — a name that moved crates is a different
/// vocabulary entry even though it reads the same.
fn exports() -> BTreeSet<(String, String)> {
	fn walk(tree: &UseTree, from: &str, out: &mut BTreeSet<(String, String)>) {
		match tree {
			// the first segment is the crate the name is reached through; deeper ones are its modules.
			UseTree::Path(p) => {
				let head = p.ident.to_string();
				walk(&p.tree, if from.is_empty() { &head } else { from }, out);
			}
			UseTree::Group(g) => g.items.iter().for_each(|t| walk(t, from, out)),
			// a leaf reached with no path before it *is* the crate — `pub use trading_data_dag as __dag`.
			UseTree::Name(n) => {
				out.insert((if from.is_empty() { n.ident.to_string() } else { from.to_owned() }, n.ident.to_string()));
			}
			UseTree::Rename(r) => {
				out.insert((if from.is_empty() { r.ident.to_string() } else { from.to_owned() }, r.rename.to_string()));
			}
			UseTree::Glob(_) => panic!("a glob re-export is not a vocabulary: name what the facade exports"),
		}
	}

	let mut out = BTreeSet::new();
	for item in parse(&root().join("trading_data/src/lib.rs")).items {
		let Item::Use(u) = item else { continue };
		if matches!(u.vis, Visibility::Public(_)) {
			walk(&u.tree, "", &mut out);
		}
	}
	assert!(!out.is_empty(), "no `pub use` in the facade — this is reading the wrong file");
	out
}

/// A cell is named in `outputs`/`Deps` by its type, and `graph!` answers by invoking the shim under
/// the same path. Export one without the other and the graph fails on a macro nobody wrote.
#[test]
fn a_cell_and_its_shim_are_exported_together() {
	let names: BTreeSet<String> = exports().into_iter().map(|(_, n)| n).collect();

	let shimmed: BTreeSet<String> = names.iter().filter_map(|n| n.strip_prefix("__td_node_")).map(str::to_owned).collect();
	for cell in &shimmed {
		assert!(
			names.contains(cell),
			"`__td_node_{cell}` is exported but `{cell}` is not: a graph could not name the cell its shim answers for"
		);
	}
	assert_eq!(
		shimmed,
		PAIRED.iter().map(|s| (*s).to_owned()).collect(),
		"the facade's cell/shim pairs and the `use` above have drifted; the `use` is what checks each pair has both halves"
	);
}

/// Every type this workspace declares `pub`, wherever it is declared — the facade re-exports across
/// crates, so what counts as "one of ours" spans them.
fn declared(dirs: &[&str]) -> BTreeSet<String> {
	fn named(items: &[Item], out: &mut BTreeSet<String>) {
		for item in items {
			let (vis, name) = match item {
				Item::Struct(i) => (&i.vis, i.ident.to_string()),
				Item::Enum(i) => (&i.vis, i.ident.to_string()),
				Item::Trait(i) => (&i.vis, i.ident.to_string()),
				Item::Type(i) => (&i.vis, i.ident.to_string()),
				Item::Union(i) => (&i.vis, i.ident.to_string()),
				Item::Mod(m) => {
					if let Some((_, inner)) = &m.content {
						named(inner, out);
					}
					continue;
				}
				_ => continue,
			};
			if matches!(vis, Visibility::Public(_)) {
				out.insert(name);
			}
		}
	}

	let mut out = BTreeSet::new();
	for f in sources(dirs) {
		named(&parse(&f).items, &mut out);
	}
	out
}

fn sources(dirs: &[&str]) -> Vec<PathBuf> {
	fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
		for e in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
			let p = e.expect("a readable entry").path();
			match p.is_dir() {
				true => walk(&p, out),
				false if p.extension().is_some_and(|x| x == "rs") => out.push(p),
				false => (),
			}
		}
	}

	let mut out = Vec::new();
	for d in dirs {
		let p = root().join(d);
		match p.is_dir() {
			true => walk(&p, &mut out),
			false => out.push(p),
		}
	}
	assert!(!out.is_empty(), "no sources under {dirs:?}");
	out
}

/// Every type named anywhere inside `ty`, head and arguments alike.
fn mentions(ty: &Type, out: &mut Vec<String>) {
	struct V<'a>(&'a mut Vec<String>);
	impl syn::visit::Visit<'_> for V<'_> {
		fn visit_path(&mut self, p: &syn::Path) {
			self.0.extend(p.segments.iter().map(|s| s.ident.to_string()));
			syn::visit::visit_path(self, p);
		}
	}
	syn::visit::Visit::visit_type(&mut V(out), ty);
}

/// What a client has to *spell* to call an exported item: an argument it constructs and a field it
/// fills. `private_interfaces` says this within a crate; across the facade's re-export boundary
/// nothing does, which is what holds `BatchTrades` in without an example naming it.
///
/// Returns are deliberately out of scope — an algebra combinator returns `Ex<Abs<_>>` and the body
/// that called it returns `impl Slots`, so the concrete type is threaded and never written.
#[test]
fn a_type_a_client_must_spell_is_exported() {
	// `trading_data/src/lib.rs`, not the crate: `bench` is reached by module path rather than through
	// the flat vocabulary, so its own types are nameable without being re-exported.
	const CRATES: [&str; 6] = [
		"trading_data/src/lib.rs",
		"trading_data_core/src",
		"trading_data_dag/src",
		"trading_data_derivatives/src",
		"trading_data_expr/src",
		"trading_data_persistence/src",
	];
	let exported: BTreeSet<String> = exports().into_iter().map(|(_, n)| n).collect();
	let ours = declared(&CRATES);

	let mut reached: Vec<(String, String)> = Vec::new();
	let note = |owner: &str, ty: &Type, reached: &mut Vec<(String, String)>| {
		let mut names = Vec::new();
		mentions(ty, &mut names);
		reached.extend(names.into_iter().map(|n| (owner.to_owned(), n)));
	};
	for f in sources(&CRATES) {
		for item in parse(&f).items {
			match item {
				Item::Impl(i) if i.trait_.is_none() => {
					let mut head = Vec::new();
					mentions(&i.self_ty, &mut head);
					let Some(owner) = head.first().filter(|h| exported.contains(*h)).cloned() else { continue };
					for m in &i.items {
						let ImplItem::Fn(m) = m else { continue };
						if matches!(m.vis, Visibility::Public(_)) {
							m.sig.inputs.iter().for_each(|a| {
								if let syn::FnArg::Typed(t) = a {
									note(&owner, &t.ty, &mut reached)
								}
							});
						}
					}
				}
				Item::Struct(s) if matches!(s.vis, Visibility::Public(_)) && exported.contains(&s.ident.to_string()) => {
					let owner = s.ident.to_string();
					for fl in &s.fields {
						if matches!(fl.vis, Visibility::Public(_)) {
							note(&owner, &fl.ty, &mut reached);
						}
					}
				}
				Item::Fn(fun) if matches!(fun.vis, Visibility::Public(_)) && exported.contains(&fun.sig.ident.to_string()) => {
					let owner = fun.sig.ident.to_string();
					fun.sig.inputs.iter().for_each(|a| {
						if let syn::FnArg::Typed(a) = a {
							note(&owner, &a.ty, &mut reached)
						}
					});
				}
				_ => (),
			}
		}
	}

	let missing: BTreeSet<(String, String)> = reached.into_iter().filter(|(_, n)| ours.contains(n) && !exported.contains(n)).collect();
	assert!(
		missing.is_empty(),
		"a client reaching only through the facade cannot name these, yet must to call what does:\n{}",
		missing.iter().map(|(o, n)| format!("  {o} names {n}")).collect::<Vec<_>>().join("\n")
	);
}

/// The vocabulary itself. A name is added or dropped by review, not by a `pub use` that happened to
/// compile — which is the whole point of having pinned it.
#[test]
fn the_facade_exports_exactly_this() {
	insta::assert_snapshot!(exports().iter().map(|(c, n)| format!("{c}::{n}")).collect::<Vec<_>>().join("\n"), @"
	trading_data_core::Asset
	trading_data_core::ExchangeName
	trading_data_core::Instrument
	trading_data_core::Pair
	trading_data_core::RelayCols
	trading_data_core::Symbol
	trading_data_dag::Armed
	trading_data_dag::Awake
	trading_data_dag::Batch
	trading_data_dag::Blind
	trading_data_dag::Buffering
	trading_data_dag::Bump
	trading_data_dag::Carried
	trading_data_dag::Cell
	trading_data_dag::Close
	trading_data_dag::Closes
	trading_data_dag::Decides
	trading_data_dag::Dep
	trading_data_dag::DepOuts
	trading_data_dag::DepReads
	trading_data_dag::Elems
	trading_data_dag::Env
	trading_data_dag::Episode
	trading_data_dag::Episodic
	trading_data_dag::Fidelity
	trading_data_dag::Field
	trading_data_dag::Fire
	trading_data_dag::Flat
	trading_data_dag::Fold
	trading_data_dag::Folding
	trading_data_dag::Folds
	trading_data_dag::Gate
	trading_data_dag::Gating
	trading_data_dag::Glance
	trading_data_dag::Guide
	trading_data_dag::Hist
	trading_data_dag::Horizon
	trading_data_dag::Ink
	trading_data_dag::Item
	trading_data_dag::Kernel
	trading_data_dag::Lagged
	trading_data_dag::Latch
	trading_data_dag::Moved
	trading_data_dag::Nudge
	trading_data_dag::Observer
	trading_data_dag::Over
	trading_data_dag::Part
	trading_data_dag::Pending
	trading_data_dag::Pick
	trading_data_dag::Plot
	trading_data_dag::Predicate
	trading_data_dag::Present
	trading_data_dag::ProbabilisticDistribution
	trading_data_dag::Put
	trading_data_dag::Reach
	trading_data_dag::Reading
	trading_data_dag::Rewound
	trading_data_dag::Roots
	trading_data_dag::Rows
	trading_data_dag::Runs
	trading_data_dag::Sampling
	trading_data_dag::Scan
	trading_data_dag::Scans
	trading_data_dag::Series
	trading_data_dag::Stamped
	trading_data_dag::Symbolic
	trading_data_dag::Tag
	trading_data_dag::Tail
	trading_data_dag::TriggerOut
	trading_data_dag::Unbounded
	trading_data_dag::Unflat
	trading_data_dag::Want
	trading_data_dag::Win
	trading_data_dag::Wired
	trading_data_dag::Witness
	trading_data_dag::__dag
	trading_data_dag::always_present
	trading_data_dag::graph
	trading_data_dag::node
	trading_data_dag::node_alias
	trading_data_dag::slice_nudge
	trading_data_dag::value_nudge
	trading_data_derivatives::Bar
	trading_data_derivatives::Bars
	trading_data_derivatives::Ema
	trading_data_derivatives::EmaWindow
	trading_data_derivatives::Gains
	trading_data_derivatives::Length
	trading_data_derivatives::Losses
	trading_data_derivatives::Ohlc
	trading_data_derivatives::Ohlcs
	trading_data_derivatives::Rsi
	trading_data_derivatives::RsiDelta
	trading_data_derivatives::Volume
	trading_data_derivatives::Volumes
	trading_data_derivatives::Wilder
	trading_data_derivatives::WilderWindow
	trading_data_derivatives::Zipf
	trading_data_derivatives::ZipfSpec
	trading_data_derivatives::__td_node_Bars
	trading_data_derivatives::__td_node_Ema
	trading_data_derivatives::__td_node_EmaWindow
	trading_data_derivatives::__td_node_Gains
	trading_data_derivatives::__td_node_Losses
	trading_data_derivatives::__td_node_Ohlcs
	trading_data_derivatives::__td_node_Rsi
	trading_data_derivatives::__td_node_RsiDelta
	trading_data_derivatives::__td_node_Volumes
	trading_data_derivatives::__td_node_Wilder
	trading_data_derivatives::__td_node_WilderWindow
	trading_data_derivatives::__td_node_Zipf
	trading_data_derivatives::closed_by
	trading_data_expr::Ex
	trading_data_expr::Expr
	trading_data_expr::Slots
	trading_data_expr::Vars
	trading_data_expr::abs
	trading_data_expr::absent
	trading_data_expr::constant
	trading_data_expr::exp
	trading_data_expr::gt
	trading_data_expr::lt
	trading_data_expr::max
	trading_data_expr::min
	trading_data_expr::or
	trading_data_expr::powi_of
	trading_data_expr::present
	trading_data_expr::select
	trading_data_expr::sqrt
	trading_data_expr::square
	trading_data_expr::sum
	trading_data_persistence::Aggregate
	trading_data_persistence::Arrival
	trading_data_persistence::BatchTrades
	trading_data_persistence::Book
	trading_data_persistence::BookAnchors
	trading_data_persistence::BookChunk
	trading_data_persistence::BookDelta
	trading_data_persistence::BookDeltas
	trading_data_persistence::BookShape
	trading_data_persistence::BookUpdate
	trading_data_persistence::Catalog
	trading_data_persistence::CatalogError
	trading_data_persistence::Clock
	trading_data_persistence::Direction
	trading_data_persistence::Exact
	trading_data_persistence::Feather
	trading_data_persistence::Feed
	trading_data_persistence::FrameKind
	trading_data_persistence::InnerTrade
	trading_data_persistence::LaneKind
	trading_data_persistence::LaneReader
	trading_data_persistence::Lanes
	trading_data_persistence::LatencyConfig
	trading_data_persistence::Live
	trading_data_persistence::LiveClock
	trading_data_persistence::Local
	trading_data_persistence::Mc
	trading_data_persistence::McRoot
	trading_data_persistence::Oi
	trading_data_persistence::OiRoot
	trading_data_persistence::OptionContract
	trading_data_persistence::OptionKind
	trading_data_persistence::OptionTicker
	trading_data_persistence::OptionTickers
	trading_data_persistence::Past
	trading_data_persistence::Precision
	trading_data_persistence::PrecisionPriceQty
	trading_data_persistence::ReadClock
	trading_data_persistence::Replay
	trading_data_persistence::RotationPolicy
	trading_data_persistence::Row
	trading_data_persistence::ShadowBook
	trading_data_persistence::Side
	trading_data_persistence::Sink
	trading_data_persistence::Span
	trading_data_persistence::Step
	trading_data_persistence::Trade
	trading_data_persistence::TradeBuf
	trading_data_persistence::TradeCols
	trading_data_persistence::Trades
	trading_data_persistence::Ts
	trading_data_persistence::UnixNanos
	trading_data_persistence::Usd
	trading_data_persistence::Venue
	trading_data_persistence::__td_node_Book
	trading_data_persistence::read_mc
	trading_data_persistence::read_oi
	trading_data_persistence::read_trades
	v_utils::Timeframe
	v_utils::TimeframeDesignator
	");
}
