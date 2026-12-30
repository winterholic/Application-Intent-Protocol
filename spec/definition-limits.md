# Product definition compiler hard limits

> Generated from `engine/aip-definition/src/limits.rs`. Regenerate from the repository root with `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`. The existing diagnostic suite also checks this file.

These are current enforced definition-compiler limits; they do not add configurable budgets or change runtime operation budgets. All five authoring forms use the same compiler contract.

| Budget | Hard ceiling | Boundary |
| --- | ---: | --- |
| Source | 1048576 bytes | Applies before parsing/extraction, including all host forms |
| Tokens | 65536 significant tokens | The A lexer also appends an EOF sentinel; reject before adding the first significant token over the limit |
| Expression parser nesting | 64 active frames | Initial expression frame counts; the next frame is refused |
| Expression AST nodes | 4096 per root expression | Count each expression node before constructing the next one |
| Recursive AST depth | 64 container nodes | Measured before semantic analysis |
| Executable policy path | 64 field steps | Applies to executable policy paths, not standalone expression parsing |
| Expanded policy depth | 64 weighted container/call levels | Includes named predicate body expansion |
| Expanded policy nodes | 16384 total units | Includes expression nodes and field steps across named predicates and policy roots |
| Host data literal nesting | 64 active literal values | Outer H object is the root |

See [definition diagnostics](definition-diagnostics.md) for error codes and repair suggestions, and [the definition syntax card](definition-syntax.md) for accepted examples.
