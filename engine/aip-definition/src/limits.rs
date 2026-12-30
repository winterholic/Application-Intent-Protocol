use crate::diag::{Diag, Span};

pub(crate) const MAX_SOURCE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_TOKENS: usize = 65_536;
pub(crate) const MAX_EXPRESSION_DEPTH: usize = 64;
pub(crate) const MAX_AST_DEPTH: usize = 64;
pub(crate) const MAX_EXPR_NODES: usize = 4_096;
pub(crate) const MAX_LITERAL_DEPTH: usize = 64;
pub(crate) const MAX_POLICY_EXPANDED_DEPTH: usize = 64;
pub(crate) const MAX_POLICY_EXPANDED_NODES: usize = 16_384;
pub(crate) const MAX_POLICY_PATH_SEGMENTS: usize = 64;

/// The current product definition compiler's actual hard ceilings, generated for authors.
pub fn render_markdown() -> String {
    format!(
        "# Product definition compiler hard limits\n\n\
         > Generated from `engine/aip-definition/src/limits.rs`. Regenerate from the repository root with `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`. The existing diagnostic suite also checks this file.\n\n\
         These are current enforced definition-compiler limits; they do not add configurable budgets or change runtime operation budgets. All five authoring forms use the same compiler contract.\n\n\
         | Budget | Hard ceiling | Boundary |\n\
         | --- | ---: | --- |\n\
         | Source | {MAX_SOURCE_BYTES} bytes | Applies before parsing/extraction, including all host forms |\n\
         | Tokens | {MAX_TOKENS} significant tokens | The A lexer also appends an EOF sentinel; reject before adding the first significant token over the limit |\n\
         | Expression parser nesting | {MAX_EXPRESSION_DEPTH} active frames | Initial expression frame counts; the next frame is refused |\n\
         | Expression AST nodes | {MAX_EXPR_NODES} per root expression | Count each expression node before constructing the next one |\n\
         | Recursive AST depth | {MAX_AST_DEPTH} container nodes | Measured before semantic analysis |\n\
         | Executable policy path | {MAX_POLICY_PATH_SEGMENTS} field steps | Applies to executable policy paths, not standalone expression parsing |\n\
         | Expanded policy depth | {MAX_POLICY_EXPANDED_DEPTH} weighted container/call levels | Includes named predicate body expansion |\n\
         | Expanded policy nodes | {MAX_POLICY_EXPANDED_NODES} total units | Includes expression nodes and field steps across named predicates and policy roots |\n\
         | Host data literal nesting | {MAX_LITERAL_DEPTH} active literal values | Outer H object is the root |\n\
         \n\
         See [definition diagnostics](definition-diagnostics.md) for error codes and repair suggestions, and [the definition syntax card](definition-syntax.md) for accepted examples.\n"
    )
}

pub(crate) fn check_source(src: &str) -> Result<(), Diag> {
    if src.len() > MAX_SOURCE_BYTES {
        // The first character that does not fit under the ceiling: the place where the definition has to be cut.
        let at = src.char_indices().find(|(i, c)| i + c.len_utf8() > MAX_SOURCE_BYTES).map_or(MAX_SOURCE_BYTES, |(i, _)| i);
        Err(Diag::new("DEF.SOURCE_TOO_LARGE", format!("정의가 {} byte hard ceiling을 넘음", MAX_SOURCE_BYTES), crate::host::span_at(src, at)))
    } else {
        Ok(())
    }
}

pub(crate) fn token_limit(span: Span) -> Diag {
    Diag::new("DEF.TOKEN_LIMIT", format!("정의가 {} token hard ceiling을 넘음", MAX_TOKENS), span)
}
