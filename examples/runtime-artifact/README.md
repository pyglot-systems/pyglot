# Runtime artifact consumer — development slice

This standalone manifest depends only on `pyglot-runtime`; it deliberately does
not depend on the `pyglot` generator package. It encodes a minimal nullable plan,
loads it through the versioned runtime codec, and executes the decoded plan over
empty pretokenized input, exercising acceptance and reduction events without a
tree. The fixture is authored directly as a runtime plan, not generated from a
Pyglot grammar; the generated-byte consumer workflow and differential corpus are
covered by core tests. Both built parser facades and decoded plans share the same
runtime-owned executor. The legacy core driver remains a live production path for
source-aware JSON folding: `SemanticFold<ParseEvent>` needs exact grammar `ItemKey`
identity, which the current runtime's component-name/arity events do not carry;
it also remains a differential and benchmark oracle.

To exercise a plan emitted by Pyglot, from the repository root generate the
fixture in the focused core test, then pass it to this isolated consumer:

```sh
PYGLOT_RUNTIME_ARTIFACT_OUT="$(pwd)/examples/runtime-artifact/generated.plan" \
  cargo test --locked -p pyglot --lib runtime_artifact_contains_compiled_plan_without_changing_canonical_interchange
cargo tree --manifest-path examples/runtime-artifact/Cargo.toml
cargo run --manifest-path examples/runtime-artifact/Cargo.toml -- examples/runtime-artifact/generated.plan A A
```

The fixture is a backend-versioned runtime artifact, not a native memory dump;
the consumer reads and validates its bytes without linking or invoking the
producer. The default no-argument run also exercises the codec using a small
hand-authored nullable plan.
