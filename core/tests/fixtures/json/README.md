# JSON vertical-slice fixtures

These files exercise the complete JSON text-to-semantic-value vertical slice.

`json.pyglot` describes the complete JSON *syntactic* grammar after tokenization:
the target lexer is responsible for JSON whitespace plus the lexical definitions
of `STRING` and `NUMBER`.

`valid/` contains JSON that must be accepted.

`invalid-lexical/` contains inputs whose target lexer must reject before they can
be mistaken for EOF or ordinary parser syntax errors.

`invalid-syntax/` contains inputs made from ordinary JSON token forms but whose
token sequence is not valid JSON syntax.

The implemented syntax profile is RFC 8259 together with ECMA-404, 2nd edition.
Input is Rust UTF-8 text. Numbers retain exact lexemes; strings retain exact
lexemes and decoded UTF-16 code units; objects retain order and duplicate names.
Escaped lone surrogates are accepted as syntax, while a leading BOM is rejected.
