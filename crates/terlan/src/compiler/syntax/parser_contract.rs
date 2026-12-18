use std::collections::HashSet;
use terlan_grammar::OwnedRule;

#[cfg(test)]
use crate::terlan_syntax::{
    ebnf::EbnfCompileError,
    parser::{parse_interface_module, parse_module},
};
use crate::terlan_syntax::{
    ebnf::{
        EbnfCompileResult, EbnfGrammarContract, EbnfGrammarExpr, EbnfGrammarExprKind,
        EbnfGrammarRule,
    },
    parse_tree::{Decl, Module},
    span::Span,
};

#[cfg(test)]
/// Parser contract mode used by contract projection tests.
///
/// Inputs:
/// - Test choice between source-module and interface-module parsing.
///
/// Output:
/// - Mode value passed to shared parser contract helpers.
///
/// Transformation:
/// - Keeps source and interface parser paths under the same contract
///   projection tests without duplicating helper logic.
#[derive(Debug, Clone, Copy)]
enum ContractMode {
    /// Parse and contract-check canonical `.terl` source modules.
    Module,
    /// Parse and contract-check `.terli` interface summaries.
    Interface,
}

/// Convert parser output into a first-pass compiler contract tree.
///
/// Inputs:
/// - `input`: canonical `.terl` source text.
///
/// Output:
/// - `EbnfGrammarContract` when the source parses as a normal module.
/// - `EbnfCompileError::Parse` when source-only grammar is malformed or removed.
///
/// Transformation:
/// - Parses through the normal source parser, then projects declaration classes
///   into the lossy EBNF grammar contract shape for parser migration workstreams.
#[cfg(test)]
fn parse_module_as_contract(input: &str) -> EbnfCompileResult<EbnfGrammarContract> {
    parse_module_as_contract_mode(input, ContractMode::Module)
}

/// Parse interface modules into the shared contract tree.
///
/// Inputs:
/// - `input`: `.terli` interface text.
///
/// Output:
/// - `EbnfGrammarContract` when the interface parses.
/// - `EbnfCompileError::Parse` when interface syntax is malformed.
///
/// Transformation:
/// - Parses through the interface parser, preserving interface-only summaries
///   such as `ExportDecl`, then projects declarations into the shared contract
///   shape used by formal parser migration checks.
#[cfg(test)]
fn parse_interface_module_as_contract(input: &str) -> EbnfCompileResult<EbnfGrammarContract> {
    parse_module_as_contract_mode(input, ContractMode::Interface)
}

/// Parses a module-like source according to the selected contract mode.
///
/// Inputs:
/// - `input`: raw source text.
/// - `mode`: whether to parse as canonical `.terl` source or `.terli` interface text.
///
/// Output:
/// - Contract tree on success, or parse/serialization error on failure.
///
/// Transformation:
/// - Selects the appropriate parser entrypoint, maps parser diagnostics into
///   EBNF compile diagnostics, and delegates parse-tree-to-contract projection.
#[cfg(test)]
fn parse_module_as_contract_mode(
    input: &str,
    mode: ContractMode,
) -> EbnfCompileResult<EbnfGrammarContract> {
    let module = match mode {
        ContractMode::Module => {
            parse_module(input).map_err(|err| EbnfCompileError::Parse(err.message, err.span))?
        }
        ContractMode::Interface => parse_interface_module(input)
            .map_err(|err| EbnfCompileError::Parse(err.message, err.span))?,
    };

    module_as_contract(&module)
}

/// Converts a parsed module parse tree into a lossy EBNF grammar contract.
///
/// Inputs:
/// - `module`: parsed module or interface parse tree.
///
/// Output:
/// - `EbnfGrammarContract` containing module metadata and declaration classes.
///
/// Transformation:
/// - Emits one terminal rule per observed declaration class and a `Program`
///   sequence that references the module header, module name, and declarations.
pub(crate) fn module_as_contract(module: &Module) -> EbnfCompileResult<EbnfGrammarContract> {
    let mut rules = Vec::new();
    let mut seen: HashSet<OwnedRule> = HashSet::new();
    let mut program_items = Vec::new();

    push_terminal_rule(
        &OwnedRule::ModuleDecl,
        OwnedRule::ModuleDecl.as_str(),
        module.span,
        &mut rules,
        &mut seen,
    );
    program_items.push(nonterminal_expr(0, OwnedRule::ModuleDecl, module.span));
    program_items.push(nonterminal_expr(1, OwnedRule::ModuleName, module.span));
    push_terminal_rule(
        &OwnedRule::ModuleName,
        module.name.clone(),
        module.span,
        &mut rules,
        &mut seen,
    );

    for (index, declaration) in module.declarations.iter().enumerate() {
        let class = contract_decl_class(declaration);
        let span = decl_span(declaration);
        program_items.push(nonterminal_expr(index + 2, class.clone(), span));
        push_terminal_rule(&class, class.as_str(), span, &mut rules, &mut seen);
    }

    rules.push(EbnfGrammarRule {
        id: "rule:Program".to_string(),
        name: OwnedRule::Program,
        span: module.span.into(),
        name_span: module.span.into(),
        expr: EbnfGrammarExpr {
            id: "rule:Program/expr".to_string(),
            span: module.span.into(),
            kind: EbnfGrammarExprKind::Sequence {
                items: program_items,
            },
        },
    });

    Ok(EbnfGrammarContract {
        format_version: 1,
        entry_rule: Some(OwnedRule::Program),
        rules,
    })
}

/// Builds a nonterminal expression for one generated contract rule reference.
///
/// Inputs:
/// - `index`: sequence index for stable generated IDs.
/// - `name`: referenced nonterminal name.
/// - `span`: source span attached to the generated expression.
///
/// Output:
/// - `EbnfGrammarExpr` referencing `name`.
///
/// Transformation:
/// - Encodes contract structure metadata without inspecting source text.
fn nonterminal_expr(index: usize, name: OwnedRule, span: Span) -> EbnfGrammarExpr {
    EbnfGrammarExpr {
        id: format!("rule:Program/expr/seq:{index}"),
        span: span.into(),
        kind: EbnfGrammarExprKind::Nonterminal { name },
    }
}

/// Adds a terminal rule if that declaration class has not already been emitted.
///
/// Inputs:
/// - `name`: generated rule name.
/// - `value`: terminal text to store in the rule expression.
/// - `span`: source span attached to the rule.
/// - `rules`: output rule collection.
/// - `seen`: set of rule names already emitted.
///
/// Output:
/// - No return value.
///
/// Transformation:
/// - De-duplicates declaration-class rules while preserving first-observed span
///   information for the contract output.
fn push_terminal_rule(
    name: &OwnedRule,
    value: impl Into<String>,
    span: Span,
    rules: &mut Vec<EbnfGrammarRule>,
    seen: &mut HashSet<OwnedRule>,
) {
    if seen.insert(name.clone()) {
        rules.push(EbnfGrammarRule {
            id: format!("rule:{name}"),
            name: name.clone(),
            span: span.into(),
            name_span: span.into(),
            expr: EbnfGrammarExpr {
                id: format!("rule:{name}/expr"),
                span: span.into(),
                kind: EbnfGrammarExprKind::Terminal {
                    value: value.into(),
                },
            },
        });
    }
}

/// Returns the source span for a parsed declaration.
///
/// Inputs:
/// - `declaration`: parse tree declaration from a parsed module or interface.
///
/// Output:
/// - The declaration's source span.
///
/// Transformation:
/// - Dispatches across declaration variants without changing the parse tree.
pub(crate) fn decl_span(declaration: &Decl) -> Span {
    match declaration {
        Decl::Import(decl) => decl.span,
        Decl::Export(decl) => decl.span,
        Decl::Constant(decl) => decl.span,
        Decl::ConstFunction(decl) => decl.span,
        Decl::Type(decl) => decl.span,
        Decl::Struct(decl) => decl.span,
        Decl::Constructor(decl) => decl.span,
        Decl::Function(decl) => decl.span,
        Decl::Method(decl) => decl.span,
        Decl::Trait(decl) => decl.span,
        Decl::TraitImpl(decl) => decl.span,
        Decl::AnnotationSchema(decl) => decl.span,
        Decl::Template(decl) => decl.span,
        Decl::Shape(decl) => decl.span,
        Decl::Raw(decl) => decl.span,
    }
}

/// Maps a parsed declaration into the formal contract declaration class name.
///
/// Inputs:
/// - `declaration`: parse tree declaration from a parsed module or interface.
///
/// Output:
/// - Stable EBNF declaration class name.
///
/// Transformation:
/// - Collapses parser-specific variants into contract-facing rule names. Export
///   declarations are interface summaries only in current canonical Terlan; the
///   normal source parser rejects them before this mapping is reached.
pub(crate) fn contract_decl_class(declaration: &Decl) -> OwnedRule {
    match declaration {
        Decl::Import(_) => OwnedRule::ImportDecl,
        Decl::Export(_) => OwnedRule::ExportDecl,
        Decl::Constant(_) => OwnedRule::ConstantDecl,
        Decl::ConstFunction(_) => OwnedRule::ConstFunctionDecl,
        Decl::Type(ty) if ty.is_opaque => OwnedRule::OpaqueTypeDecl,
        Decl::Type(_) => OwnedRule::TypeDecl,
        Decl::Struct(_) => OwnedRule::StructDecl,
        Decl::Constructor(_) => OwnedRule::ConstructorDecl,
        Decl::Function(_) => OwnedRule::FunctionDecl,
        Decl::Method(_) => OwnedRule::MethodDecl,
        Decl::Trait(_) => OwnedRule::TraitDecl,
        Decl::TraitImpl(_) => OwnedRule::TraitImplDecl,
        Decl::AnnotationSchema(_) => OwnedRule::AnnotationSchemaDecl,
        Decl::Template(_) => OwnedRule::TemplateDecl,
        Decl::Shape(_) => OwnedRule::ShapeDecl,
        Decl::Raw(raw) if is_config_decl_kind(&raw.kind) => OwnedRule::ConfigDecl,
        Decl::Raw(_) => OwnedRule::RawDecl,
    }
}

/// Returns whether a raw placeholder kind is a formal config declaration.
///
/// Inputs:
/// - `kind`: raw declaration kind preserved by generated-parser lowering.
///
/// Output:
/// - `true` for the source-level config declaration heads.
///
/// Transformation:
/// - Classifies transitional raw placeholders without changing the main parse tree,
///   allowing parser-contract output to follow the canonical `ConfigDecl` rule.
fn is_config_decl_kind(kind: &str) -> bool {
    matches!(kind, "target" | "machine" | "static")
}

#[cfg(test)]
#[path = "parser_contract_test.rs"]
mod tests;
