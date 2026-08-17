# JSON preparatory fixtures

These files are preparatory data for a future complete-JSON Pyglot vertical slice.

`json.pyglot` describes the complete JSON *syntactic* grammar after tokenization:
the target lexer is responsible for JSON whitespace plus the lexical definitions
of `STRING` and `NUMBER`.

`valid/` contains JSON that must be accepted.

`invalid-lexical/` contains inputs whose target lexer must reject before they can
be mistaken for EOF or ordinary parser syntax errors.

`invalid-syntax/` contains inputs made from ordinary JSON token forms but whose
token sequence is not valid JSON syntax.

The presence of these fixtures does not claim that Pyglot already parses JSON.
