# Contributing

Contributions are welcome as issues, documentation, tests, and code changes.

By intentionally submitting a contribution for inclusion in Pyglot, you agree
that it is offered under the project’s dual license, **MIT OR Apache-2.0**, on
the same terms as the rest of the project. You retain copyright in your
contribution; this policy does not assign it to the project. If you cannot offer
your contribution under both license alternatives, discuss that before
submission. No separate contributor license agreement is established here.

Only submit material you have the right to contribute. Do not submit confidential
or proprietary material, credentials, or third-party material without the
necessary rights. Please identify material provenance and any additional
attribution or notice requirements.

For a local check, run:

```sh
cargo test --workspace
```

## Technical figures

Editable technical illustrations live under
[`docs/figures/`](docs/figures/README.md) as Typst sources with a shared
component toolkit, a registry (`figures.tsv`), and build/check scripts. Figure
sources are tracked; rendered assets (SVG, PNG, PDF) never are — renders go to
the ignored `target/` directory.

To verify the whole figure inventory (requires Typst 0.15.1; the first run
fetches the pinned packages):

```sh
sh docs/figures/scripts/check-typst-figures.sh
```

When adding or changing a figure, update the registry row and the per-figure
claim inventory in `docs/figures/README.md`; the ownership and provenance
rules are documented there.
