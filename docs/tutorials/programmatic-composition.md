# Programmatic composition: build the graph in code, not in text

Objective: use pyglot as infrastructure a *program* drives — construct a
grammar graph with public constructors, reach the reusable plan directly,
export and re-execute its artifact — and see exactly which guarantees hold on
this route and which authored features are *absent by nature*, never
fabricated. The single authority for the full listing is the committed
example:

```sh
cargo run -p pyglot --example programmatic_graph_parser
```

([`core/examples/programmatic_graph_parser.rs`](../../core/examples/programmatic_graph_parser.rs))

This tutorial embeds its core lines; outputs below are recorded from that
example at this revision.

## The graph is the input, not a serialization of something else

A `BasicGrammar` is a resolved topology: components (rules) of nodes with
labeled edges. The worked graph accepts exactly one `NUMBER` token —
component `S`, nodes `S0 --NUMBER--> S1`, with `S1` marked reducible:

```rust
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey, NodeId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::ParserPlan;

let axiom = SimpleSymbol::non_terminal("S");
let mut grammar = BasicGrammar::new();
let rule = grammar.add_rule(BasicGrammarRule::new(
	axiom.clone(),
	BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
).expect("entry node id is in range")).expect("S registers");
grammar.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true)))
	.expect("S1 registers");
grammar.add_edge(
	GrammarNodeKey::new(rule, NodeId(0)),
	SimpleSymbol::terminal("NUMBER"),
	GrammarNodeKey::new(rule, NodeId(1)),
).expect("edge endpoints exist");
grammar.set_axiom(&axiom).expect("S is registered");
```

Two construction facts the API enforces rather than suggests:
`BasicGrammarRule::new` is fallible because the entry node id must lie in the
`u32` payload domain, and **rule registration never selects the axiom** —
`set_axiom` is a separate explicit step, so a graph with no start component is
a typed refusal later, never a guess (see *Refusals* below); and a node keeps
its outgoing edges in canonical `(symbol, target)` order at the single site
that mutates them, so the order in which a caller added edges is unobservable
in every byte — canonical encoding, content fingerprint, and deployed artifact
alike.

## Direct entry to the one canonical authority

```rust
let parser = ParserPlan::from_grammar(grammar).expect("validated ELR(1) graph builds a plan");
```

`from_grammar` is the graph-shaped entry to the same ELR(1) authority the
authored route reaches through lowering; there is no second builder and no
byte round trip around the owner's own operation — the line that existed
before it was the workaround
`from_canonical_grammar_bytes(&grammar.to_bytes())`, serializing a graph only
to reconstruct it. The name states the *input*, not a guarantee:
`BasicGrammar` attests to storage, not validity. Full canonical validation —
explicit axiom, normalized deterministic component net, ELR(1) determinism —
runs here and is never skipped, so this route accepts the *same language
class* as the authored route (ELR(1)-deterministic nets), not arbitrary CFGs.
The plan is byte-identical to the one its own canonical bytes decode to — one
construction, verified by property test.

Tokens on this route come from any `pyglot::pilot::types::TokenSource`; the
example hand-supplies pretokenized terminal names, so no scanner is involved:

```rust
impl TokenSource for Names<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.names.get(self.position).map(|name| TerminalSymbol::terminal(*name))
	}
	fn bump(&mut self) { self.position += 1; }
}
```

Recognized and rejected shapes (recorded output):

```text
graph route   ["NUMBER"] -> accepted
graph route   ["OTHER"] -> rejected UnexpectedToken
graph route   [] -> rejected EarlyEof
graph route   ["NUMBER", "NUMBER"] -> rejected UnexpectedToken
```

The refusals distinguish a present wrong terminal from genuine end-of-input —
`[]` is `EarlyEof` (actual exhaustion), while a terminal *spelled* `EOF` would
be ordinary `UnexpectedToken` input, the same never-shared representation the
runtime boundary documents.

## Deployment half: export, then execute without the generator

```rust
let bytes = parser.runtime_artifact_bytes().expect("plan exports a runtime artifact");
let loaded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");
// re-run every case through the generator-free execution entry:
parse_runtime_plan(&loaded, &mut RuntimeNames { names, position: 0 }, None);
```

```text
runtime route re-executed 270 artifact bytes through ValidatedPlan with identical recognition
```

The byte count is what the example printed on the recording run, not an asserted
constant: `core/tests/parser_from_grammar.rs` pins the routes' byte *agreement* and
their recognition answers, never an absolute artifact size, so a payload-layout
revision moves this number — the version-2 payload that dropped the never-read
terminal goto column took this graph from the 282 recorded before it to the 270
recorded here — and the line re-records with the format, not the other way round.

The graph route's plan deploys through the same artifact format as the
authored route — see [artifact deployment](artifact-deployment.md) for the
two-process and build-script witnesses.

## What is *not* fabricated on this route

A raw graph carries no authored text, so it has no authored occurrence roles
and no source spans — and the plan reports that as absence, which is the
guarantee the API maintains rather than approximates:

```rust
assert!(parser.authored_roles().is_none(), "a programmatic graph has no authored roles");
assert!(parser.diagnostic_entries().is_empty(), "a programmatic graph has no authored diagnostic evidence");
```

Authored roles and the diagnostic projection exist only for plans compiled
from authored source with the corresponding `BuildOptions` set — one-call
`ParserPlan::build_with(source, options)` for standalone grammar source,
`TextLanguage::build_with` / `compile_with` for a combined source (the README's
[authored roles](../../README.md#authored-roles) route). Missing authored
evidence stays missing.

## Refusals are typed, at the owner

The same topology built without `set_axiom` refuses with the canonical
validation error rather than an opaque internal failure:

```text
graph route   no-axiom graph -> refused: GraphValidation(MissingAxiom)
```

`ParserBuildError::GraphValidation` carries the shared
`Elr1ValidationError` (missing axiom, unresolved call, non-normalized
topology, each naming its failing coordinate) — reachable only through
graph-shaped input; a valid-but-non-ELR(1) graph still gets the ordinary
`Conflict` diagnostics. The example asserts this exact equality, so the typed
contract cannot silently degrade to `Internal`.

## Where the executable evidence lives

`ParserPlan::from_grammar` is pinned end-to-end by
[`core/tests/parser_from_grammar.rs`](../../core/tests/parser_from_grammar.rs):
`direct_route_and_byte_route_agree_on_bytes_and_recognition` asserts the
byte identity across the two entry routes (for one graph through both routes —
byte equality is *not* implied across construction orders), the
`GraphValidation` refusals (missing axiom, unresolved call, conflicts) carry
their typed errors, and the example above asserts the absence of authored
roles and diagnostic evidence on this route. The example itself compiles with
the workspace (`cargo test --workspace --all-targets`) and runs with
`cargo run -p pyglot --example programmatic_graph_parser`. The distinction
between *implemented*, *verified* and *planned* for graph input is inventoried
in [FEATURES.md](../../FEATURES.md).
