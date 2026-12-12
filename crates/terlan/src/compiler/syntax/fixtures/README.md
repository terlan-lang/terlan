# Parser regression fixtures

`parser_regressions.json` freezes outputs from the retired handwritten parser
at the EBNF migration boundary. Each captured AST, lowering error, header, and
lexical output was compared with the EBNF implementation before removal. The
fixtures include contextual-name acceptance/rejection, source/interface modes,
script assertions, UTF-8 spans, generic types, structured patterns and list lambdas.

Tests now evaluate only the production EBNF path against these fixed expectations.
There is no alternate parser or automatic fixture regeneration. Intentional
language changes require reviewing the source and expected output together.
Full standard-library and repository-script AST parity was also verified before
the oracle was removed; those mutable corpora are not duplicated in this file.
