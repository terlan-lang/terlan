use crate::{OwnedRule, Rule};
use std::{collections::BTreeSet, sync::OnceLock};

use crate::{
    ebnf::{
        compile_ebnf, EbnfCompileError, EbnfCompileResult, EbnfGrammarContract, EbnfGrammarExpr,
        EbnfGrammarExprKind,
    },
    span::Span,
};

pub const SYNTAX_CONTRACT_ARTIFACT_SCHEMA: &str = "terlan-syntax-contract-v1";
pub const SYNTAX_CONTRACT_FINGERPRINT_ALGORITHM: &str = "fnv1a64";
pub const CANONICAL_TERLAN_EBNF: &str =
    include_str!("../../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf");

/// Compiles the embedded canonical Terlan EBNF.
///
/// Inputs: none; the source is `CANONICAL_TERLAN_EBNF`. Output: grammar
/// contract or EBNF compile error. Transformation: delegates directly to the
/// EBNF compiler with the embedded syntax specification.
pub fn canonical_terlan_syntax_contract() -> EbnfCompileResult<EbnfGrammarContract> {
    compile_ebnf(CANONICAL_TERLAN_EBNF)
}

/// Compiles and validates the embedded canonical Terlan EBNF.
///
/// Inputs: none. Output: checked grammar contract or syntax contract error.
/// Transformation: compiles the embedded EBNF and applies required-rule
/// validation before returning the contract.
pub fn validated_canonical_terlan_syntax_contract(
) -> Result<EbnfGrammarContract, SyntaxContractError> {
    let contract = canonical_terlan_syntax_contract().map_err(SyntaxContractError::Compile)?;
    let diagnostics = validate_syntax_contract(&contract);
    if diagnostics.is_empty() {
        Ok(contract)
    } else {
        Err(SyntaxContractError::Validation(diagnostics))
    }
}

/// Returns the cached validated canonical syntax contract.
///
/// Inputs: none. Output: static contract reference or cached error.
/// Transformation: initializes a `OnceLock` with the validated canonical
/// contract so repeated callers do not recompile EBNF.
pub fn cached_canonical_terlan_syntax_contract(
) -> Result<&'static EbnfGrammarContract, SyntaxContractError> {
    static RESULT: OnceLock<Result<EbnfGrammarContract, SyntaxContractError>> = OnceLock::new();

    match RESULT.get_or_init(validated_canonical_terlan_syntax_contract) {
        Ok(contract) => Ok(contract),
        Err(error) => Err(error.clone()),
    }
}

/// Ensures the canonical syntax contract compiles and validates.
///
/// Inputs: none. Output: `Ok(())` when valid. Transformation: forces cached
/// contract initialization and discards the contract payload.
pub fn ensure_canonical_syntax_contract_valid() -> Result<(), SyntaxContractError> {
    cached_canonical_terlan_syntax_contract().map(|_| ())
}

/// Builds the cached canonical syntax contract identity.
///
/// Inputs: none. Output: syntax contract identity or error. Transformation:
/// fingerprints the cached contract and wraps it in artifact identity metadata.
pub fn cached_canonical_terlan_syntax_contract_identity(
) -> Result<SyntaxContractIdentity, SyntaxContractError> {
    static RESULT: OnceLock<Result<SyntaxContractIdentity, SyntaxContractError>> = OnceLock::new();

    match RESULT.get_or_init(|| {
        let contract = cached_canonical_terlan_syntax_contract()?;
        syntax_contract_identity(contract)
    }) {
        Ok(identity) => Ok(identity.clone()),
        Err(error) => Err(error.clone()),
    }
}

/// Computes a stable fingerprint for a syntax contract.
///
/// Inputs: grammar contract. Output: algorithm-prefixed fingerprint.
/// Transformation: serializes the contract to JSON and hashes the bytes with
/// FNV-1a 64-bit hex.
pub fn syntax_contract_fingerprint(
    contract: &EbnfGrammarContract,
) -> Result<String, SyntaxContractError> {
    let json = serde_json::to_string(contract).map_err(|error| {
        SyntaxContractError::Compile(EbnfCompileError::Serialize(error.to_string()))
    })?;
    Ok(format!(
        "{}:{}",
        SYNTAX_CONTRACT_FINGERPRINT_ALGORITHM,
        fnv1a64_hex(json.as_bytes())
    ))
}

/// Builds an identity object for a syntax contract.
///
/// Inputs: grammar contract. Output: syntax contract identity or error.
/// Transformation: computes the contract fingerprint and wraps it with schema
/// and algorithm metadata.
fn syntax_contract_identity(
    contract: &EbnfGrammarContract,
) -> Result<SyntaxContractIdentity, SyntaxContractError> {
    Ok(syntax_contract_identity_from_fingerprint(
        syntax_contract_fingerprint(contract)?,
    ))
}

/// Builds syntax contract identity metadata from a fingerprint.
///
/// Inputs: fingerprint string. Output: identity object. Transformation: adds
/// current artifact schema and fingerprint algorithm metadata.
pub fn syntax_contract_identity_from_fingerprint(
    fingerprint: impl Into<String>,
) -> SyntaxContractIdentity {
    SyntaxContractIdentity {
        schema: SYNTAX_CONTRACT_ARTIFACT_SCHEMA.to_string(),
        fingerprint_algorithm: SYNTAX_CONTRACT_FINGERPRINT_ALGORITHM.to_string(),
        fingerprint: fingerprint.into(),
    }
}

/// Checks whether an identity matches the current canonical contract.
///
/// Inputs: identity to check. Output: match flag or error. Transformation:
/// compares the supplied identity with the cached current identity.
pub fn syntax_contract_identity_matches_current(
    identity: &SyntaxContractIdentity,
) -> Result<bool, SyntaxContractError> {
    Ok(identity == &cached_canonical_terlan_syntax_contract_identity()?)
}

/// Hashes bytes with FNV-1a 64-bit and returns hex text.
///
/// Inputs: byte slice. Output: 16-character lowercase hex hash. Transformation:
/// applies FNV-1a wrapping multiplication over the bytes.
fn fnv1a64_hex(bytes: &[u8]) -> String {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;

    let mut hash = OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }

    format!("{hash:016x}")
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Stable identity for a syntax contract artifact.
///
/// Inputs: contract fingerprint. Output: schema, algorithm, and fingerprint.
/// Transformation: records enough metadata to compare artifacts without
/// embedding the full grammar contract.
pub struct SyntaxContractIdentity {
    pub schema: String,
    pub fingerprint_algorithm: String,
    pub fingerprint: String,
}

#[derive(Clone, PartialEq, Eq)]
/// Error returned by syntax contract compilation or validation.
///
/// Inputs: EBNF compile error or validation diagnostics. Output: typed error.
/// Transformation: keeps compile and validation failures distinct for callers.
pub enum SyntaxContractError {
    Compile(EbnfCompileError),
    Validation(Vec<SyntaxContractDiagnostic>),
}

impl std::fmt::Display for SyntaxContractError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Compile(error) => std::fmt::Display::fmt(error, formatter),
            Self::Validation(diagnostics) => {
                for (index, diagnostic) in diagnostics.iter().enumerate() {
                    if index > 0 {
                        formatter.write_str("; ")?;
                    }
                    formatter.write_str(&diagnostic.message)?;
                }
                Ok(())
            }
        }
    }
}

impl std::fmt::Debug for SyntaxContractError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, formatter)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Syntax contract validation diagnostic.
///
/// Inputs: invalid contract condition. Output: source span and message.
/// Transformation: maps grammar contract validation failures to parser spans.
pub struct SyntaxContractDiagnostic {
    pub span: Span,
    pub message: String,
}

/// Validates the required shape of the Terlan syntax contract.
///
/// Inputs: compiled grammar contract. Output: validation diagnostics.
/// Transformation: checks entry rule, required rules, and required rule
/// references that the formal compiler path depends on.
pub fn validate_syntax_contract(contract: &EbnfGrammarContract) -> Vec<SyntaxContractDiagnostic> {
    let mut diagnostics = Vec::new();

    if contract.entry_rule.as_ref().map(OwnedRule::as_rule) != Some(Rule::SyntaxSpec) {
        diagnostics.push(SyntaxContractDiagnostic {
            span: Span::new(0, 0),
            message: "syntax contract entry rule must be SyntaxSpec".to_string(),
        });
    }

    require_all_rules_reachable(contract, &mut diagnostics);

    for &rule in REQUIRED_SYNTAX_RULES {
        if contract.rule(rule).is_none() {
            diagnostics.push(SyntaxContractDiagnostic {
                span: Span::new(0, 0),
                message: format!("syntax contract is missing required rule {rule}"),
            });
        }
    }

    for &(source, target) in REQUIRED_REFERENCES {
        require_rule_reference(contract, source, target, &mut diagnostics);
    }
    diagnostics
}

const REQUIRED_REFERENCES: &[(Rule<'static>, Rule<'static>)] = &[
    (Rule::SyntaxSpec, Rule::SourceSequence),
    (Rule::SourceSequence, Rule::Declaration),
    (Rule::SourceSequence, Rule::ScriptBody),
    (Rule::Declaration, Rule::Annotation),
    (Rule::Declaration, Rule::DeclarationCore),
    (Rule::DeclarationCore, Rule::AnnotationSchemaDecl),
    (Rule::AnnotationBlock, Rule::AnnotationItem),
    (Rule::AnnotationItem, Rule::AnnotationEntry),
    (Rule::AnnotationItem, Rule::AnnotationValue),
    (Rule::AnnotationEntry, Rule::AnnotationValue),
    (Rule::AnnotationValue, Rule::AnnotationQualifiedName),
    (Rule::AnnotationValue, Rule::AnnotationList),
    (Rule::AnnotationValue, Rule::AnnotationObject),
    (Rule::AnnotationSchemaDecl, Rule::AnnotationSchemaEntry),
    (Rule::AnnotationSchemaEntry, Rule::AnnotationKeySchema),
    (Rule::AnnotationKeySchema, Rule::AnnotationValueType),
    (Rule::AnnotationKeySchema, Rule::AnnotationKeyOptions),
    (Rule::AnnotationValueType, Rule::AnnotationValue),
    (Rule::DeclarationCore, Rule::ConfigDecl),
    (Rule::DeclarationCore, Rule::TraitImplDecl),
    (Rule::ConfigDecl, Rule::ConfigRawBlock),
    (Rule::SyntaxSpec, Rule::MetadataBlock),
    (Rule::Expr, Rule::AssignmentExpr),
    (Rule::AssignmentExpr, Rule::LetExpr),
    (Rule::AssignmentExpr, Rule::RefutableExpr),
    (Rule::AssignmentExpr, Rule::AssignExpr),
    (Rule::AssignExpr, Rule::IndexAssignExpr),
    (Rule::AssignExpr, Rule::ConstructorChainExpr),
    (Rule::IndexAssignExpr, Rule::PrimaryExpr),
    (Rule::IndexAssignExpr, Rule::IndexAssignmentTail),
    (Rule::IndexAssignmentTail, Rule::IndexSuffix),
    (Rule::IndexAssignmentTail, Rule::AssignmentExpr),
    (Rule::LetExpr, Rule::AssignmentExpr),
    (Rule::RefutableExpr, Rule::RefutableBinding),
    (Rule::RefutableExpr, Rule::AssignmentExpr),
    (Rule::RefutableBinding, Rule::RefutablePrefix),
    (Rule::RefutableBinding, Rule::AssignmentExpr),
    (Rule::OrExpr, Rule::AndExpr),
    (Rule::OrExpr, Rule::OrOp),
    (Rule::AndExpr, Rule::CmpExpr),
    (Rule::AndExpr, Rule::AndOp),
    (Rule::CmpExpr, Rule::BitOrExpr),
    (Rule::BitOrExpr, Rule::BitXorExpr),
    (Rule::BitXorExpr, Rule::BitAndExpr),
    (Rule::BitAndExpr, Rule::ShiftExpr),
    (Rule::ShiftExpr, Rule::AddExpr),
    (Rule::AddExpr, Rule::MulExpr),
    (Rule::MulExpr, Rule::CastExpr),
    (Rule::CastExpr, Rule::UnaryExpr),
    (Rule::CastExpr, Rule::CastTypePrimary),
    (Rule::UnaryExpr, Rule::PostfixExpr),
    (Rule::PostfixExpr, Rule::PrimaryExpr),
    (Rule::PrimaryExpr, Rule::CaseExpr),
    (Rule::AssignmentExpr, Rule::LambdaExpr),
    (Rule::PrimaryExpr, Rule::IfExpr),
    (Rule::PostfixSuffix, Rule::FunCallSuffix),
    (Rule::TypeRef, Rule::QualifiedTypeTail),
    (Rule::TypeRef, Rule::TypeName),
    (Rule::Pattern, Rule::PrimaryPattern),
    (Rule::ListPattern, Rule::Pattern),
    (Rule::ListExpr, Rule::ListElementExpr),
    (Rule::ConsListExpr, Rule::ListElementExpr),
    (Rule::ListGeneratorExpr, Rule::ListElementExpr),
];

const REQUIRED_SYNTAX_RULES: &[Rule<'static>] = &[
    Rule::SyntaxSpec,
    Rule::SourceSequence,
    Rule::Declaration,
    Rule::DeclarationCore,
    Rule::Annotation,
    Rule::AnnotationBlock,
    Rule::AnnotationItem,
    Rule::AnnotationEntry,
    Rule::AnnotationValue,
    Rule::AnnotationQualifiedName,
    Rule::AnnotationList,
    Rule::AnnotationObject,
    Rule::AnnotationSchemaDecl,
    Rule::AnnotationKeySchema,
    Rule::AnnotationKeyOptions,
    Rule::AnnotationValueType,
    Rule::ModuleDecl,
    Rule::ImportDecl,
    Rule::TypeDecl,
    Rule::OpaqueTypeDecl,
    Rule::StructDecl,
    Rule::ConstructorDecl,
    Rule::TraitDecl,
    Rule::TraitImplDecl,
    Rule::FunctionDecl,
    Rule::ConfigDecl,
    Rule::MetadataBlock,
    Rule::TypeExpr,
    Rule::Expr,
    Rule::LetExpr,
    Rule::RefutableExpr,
    Rule::RefutableBinding,
    Rule::OrExpr,
    Rule::OrOp,
    Rule::AndExpr,
    Rule::AndOp,
    Rule::BitOrExpr,
    Rule::BitXorExpr,
    Rule::BitAndExpr,
    Rule::ShiftExpr,
    Rule::ShiftOp,
    Rule::ListElementExpr,
    Rule::ListElementBitwiseExpr,
    Rule::ListElementBitwiseOp,
    Rule::CastExpr,
    Rule::PrimaryExpr,
    Rule::Pattern,
    Rule::FunCallSuffix,
];

/// Requires one grammar rule to reference another rule.
///
/// Inputs: contract, rule name, referenced rule, and diagnostic sink. Output:
/// diagnostics may be appended. Transformation: finds the rule and recursively
/// checks its expression tree for the referenced nonterminal.
fn require_rule_reference(
    contract: &EbnfGrammarContract,
    rule_name: Rule<'_>,
    referenced_rule: Rule<'_>,
    diagnostics: &mut Vec<SyntaxContractDiagnostic>,
) {
    let Some(rule) = contract.rule(rule_name) else {
        return;
    };

    if !expr_references_rule(&rule.expr, referenced_rule) {
        diagnostics.push(SyntaxContractDiagnostic {
            span: rule.name_span.into(),
            message: format!("syntax rule {rule_name} must reference {referenced_rule}"),
        });
    }
}

/// Requires every production to be reachable from a public source entry.
fn require_all_rules_reachable(
    contract: &EbnfGrammarContract,
    diagnostics: &mut Vec<SyntaxContractDiagnostic>,
) {
    let Some(entry_rule) = contract.entry_rule.as_ref() else {
        return;
    };
    let mut reachable = BTreeSet::new();
    let mut pending = vec![entry_rule.clone()];
    while let Some(name) = pending.pop() {
        if !reachable.insert(name.clone()) {
            continue;
        }
        let Some(rule) = contract.rule(name.as_rule()) else {
            continue;
        };
        collect_rule_references(&rule.expr, &mut pending);
    }
    for rule in &contract.rules {
        if !reachable.contains(&rule.name) {
            diagnostics.push(SyntaxContractDiagnostic {
                span: rule.name_span.into(),
                message: format!("syntax rule {} is unreachable from {entry_rule}", rule.name),
            });
        }
    }
}

/// Collects direct nonterminal references from one EBNF expression tree.
fn collect_rule_references(expr: &EbnfGrammarExpr, references: &mut Vec<OwnedRule>) {
    match &expr.kind {
        EbnfGrammarExprKind::Nonterminal { name } => references.push(name.clone()),
        EbnfGrammarExprKind::Sequence { items } | EbnfGrammarExprKind::Alternation { items } => {
            for item in items {
                collect_rule_references(item, references);
            }
        }
        EbnfGrammarExprKind::Optional { expr }
        | EbnfGrammarExprKind::Repetition { expr }
        | EbnfGrammarExprKind::Group { expr }
        | EbnfGrammarExprKind::OneOrMore { expr } => collect_rule_references(expr, references),
        EbnfGrammarExprKind::Terminal { .. }
        | EbnfGrammarExprKind::CharacterClass { .. }
        | EbnfGrammarExprKind::Special { .. } => {}
    }
}

/// Returns whether an EBNF expression references a rule.
///
/// Inputs: grammar expression and rule name. Output: reference flag.
/// Transformation: recursively scans nested expression forms for a matching
/// nonterminal.
fn expr_references_rule(expr: &EbnfGrammarExpr, rule_name: Rule<'_>) -> bool {
    match &expr.kind {
        EbnfGrammarExprKind::Nonterminal { name } => name.as_rule() == rule_name,
        EbnfGrammarExprKind::Sequence { items } | EbnfGrammarExprKind::Alternation { items } => {
            items
                .iter()
                .any(|item| expr_references_rule(item, rule_name))
        }
        EbnfGrammarExprKind::Optional { expr }
        | EbnfGrammarExprKind::Repetition { expr }
        | EbnfGrammarExprKind::Group { expr }
        | EbnfGrammarExprKind::OneOrMore { expr } => expr_references_rule(expr, rule_name),
        EbnfGrammarExprKind::Terminal { .. }
        | EbnfGrammarExprKind::CharacterClass { .. }
        | EbnfGrammarExprKind::Special { .. } => false,
    }
}

#[cfg(test)]
#[path = "syntax_contract_test.rs"]
#[cfg(test)]
mod syntax_contract_test;
