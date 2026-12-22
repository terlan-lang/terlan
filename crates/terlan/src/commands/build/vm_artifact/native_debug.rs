//! Compiler-owned source identities embedded in native TVM images.

use std::collections::BTreeMap;

use crate::compiler::native_ir::coverage_callable_id;
use crate::compiler::native_ir::NativeModule;
use crate::runtime::native_image::debug::{
    encode_tvm_native_debug, tvm_debug_source_sha256, TvmNativeDebugContinuationRecord,
    TvmNativeDebugRecord,
};
use crate::terlan_syntax::{SyntaxDeclarationPayload, SyntaxModuleOutput};
use crate::terlan_typeck::CoreModule;

/// Compact compiler-owned source identities for one module.
#[derive(Clone)]
pub(crate) struct NativeDebugInput {
    /// Stable source path embedded into every function record.
    source_path: String,
    /// Exact UTF-8 source used to validate declaration spans.
    source_text: String,
    module: String,
    core_schema: String,
    proof_readiness: String,
    function_spans: BTreeMap<(String, usize), (usize, usize)>,
}

impl NativeDebugInput {
    /// Captures debug metadata without retaining syntax or CoreIR ownership.
    pub(crate) fn capture(
        source_path: &str,
        source_text: &str,
        core: &CoreModule,
        syntax: &SyntaxModuleOutput,
    ) -> Self {
        Self::capture_owned(
            source_path.to_string(),
            source_text.to_string(),
            core,
            syntax,
        )
    }

    /// Captures debug metadata while taking ownership of source identity data.
    pub(crate) fn capture_owned(
        source_path: String,
        source_text: String,
        core: &CoreModule,
        syntax: &SyntaxModuleOutput,
    ) -> Self {
        let function_spans = core
            .functions
            .iter()
            .filter_map(|function| {
                let origin = function
                    .source
                    .as_ref()
                    .filter(|source| source.module == core.module);
                let (name, arity) = match origin {
                    Some(source) => (source.runtime_name(), source.arity),
                    None => (function.name.clone(), function.arity),
                };
                let span = origin
                    .and_then(|source| source.declaration_span)
                    .map(|span| (span.start, span.end))
                    .or_else(|| function_source_span(syntax, &name, arity))?;
                Some(((name, arity), span))
            })
            .collect();
        Self {
            source_path,
            source_text,
            module: core.module.clone(),
            core_schema: core.schema.clone(),
            proof_readiness: format!("{:?}", core.metadata.proof_readiness),
            function_spans,
        }
    }

    /// Replaces the embedded source path without rebuilding debug metadata.
    pub(crate) fn with_source_path(mut self, source_path: String) -> Self {
        self.source_path = source_path;
        self
    }

    /// Checked module identity before specialization.
    pub(super) fn module_name(&self) -> &str {
        &self.module
    }

    /// Original path of the source selected for this compilation.
    pub(crate) fn source_path(&self) -> &std::path::Path {
        std::path::Path::new(&self.source_path)
    }

    /// Returns the exact source bytes represented by this debug projection.
    pub(crate) fn source_text(&self) -> &str {
        &self.source_text
    }

    /// Binds reuse to every input consumed by native debug record construction.
    pub(super) fn cache_identity(&self) -> Result<String, super::super::BuildOneError> {
        // JSON object keys cannot represent (name, arity); ordered entries can.
        let spans = self.function_spans.iter().collect::<Vec<_>>();
        super::core_reuse::hash_serialized(&(
            &self.source_path,
            &self.source_text,
            &self.module,
            &self.core_schema,
            &self.proof_readiness,
            spans,
        ))
    }
}

#[cfg(test)]
#[path = "native_debug_inline_test.rs"]
mod tests;

/// Derives and canonically encodes native source records for compiled modules.
pub(super) fn encode_native_debug(
    inputs: &[NativeDebugInput],
    natives: &[NativeModule],
    sites: Option<&super::native_image::OperationSites>,
) -> Result<Vec<u8>, String> {
    let mut records = Vec::new();
    for native in natives {
        for function in &native.functions {
            let input = inputs
                .iter()
                .find(|input| input.module == function.source_module)
                .ok_or_else(|| {
                    format!(
                        "error[tvm.debug.module]: missing source for `{}` (native `{}`)",
                        function.source_module, native.name
                    )
                })?;
            let (mut span_start, span_end) = input
                .function_spans
                .get(&(function.source_function.clone(), function.source_arity))
                .copied()
                .ok_or_else(|| {
                        format!(
                            "error[tvm.debug.function]: `{}` has no declaration for `{}/{}` (native `{}.{}/{}`)",
                            function.source_module,
                            function.source_function,
                            function.source_arity,
                            native.name,
                            function.name,
                            function.arity
                        )
                    })?;
            if span_start >= span_end
                || span_end > input.source_text.len()
                || !input.source_text.is_char_boundary(span_start)
                || !input.source_text.is_char_boundary(span_end)
            {
                return Err(format!(
                    "error[tvm.debug.span]: `{}.{}/{}` has invalid source span {span_start}..{span_end}",
                    native.name, function.name, function.arity
                ));
            }
            let declaration = &input.source_text[span_start..span_end];
            span_start += declaration.len() - declaration.trim_start().len();
            let declaration_text = input.source_text[span_start..span_end].trim();
            let source_origin = if function.name != function.source_function
                || function.arity != function.source_arity
            {
                format!(
                    "generated:{}.{}/{}",
                    function.source_module, function.source_function, function.source_arity
                )
            } else if declaration_text.contains("@template") {
                "template".to_string()
            } else {
                "source".to_string()
            };
            let continuation_spans = native
                .continuations
                .iter()
                .filter(|continuation| {
                    continuation.source_module == function.source_module
                        && continuation.source_function == function.source_function
                        && continuation.source_arity == function.source_arity
                })
                .filter_map(|continuation| {
                    continuation
                        .source_span
                        .map(|span| {
                            (
                                continuation.id,
                                span,
                                continuation.capture_names.clone(),
                            )
                        })
                })
                .map(|(id, span, local_names)| {
                    if span.start >= span.end
                        || span.end > input.source_text.len()
                        || !input.source_text.is_char_boundary(span.start)
                        || !input.source_text.is_char_boundary(span.end)
                    {
                        return Err(format!(
                            "error[tvm.debug.continuation_span]: continuation {id} has invalid source span {}..{}",
                            span.start, span.end
                        ));
                    }
                    Ok(TvmNativeDebugContinuationRecord {
                        id,
                        span_start: span.start,
                        span_end: span.end,
                        local_names,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            records.push(TvmNativeDebugRecord {
                callable_id: coverage_callable_id(
                    &function.source_module,
                    &function.source_function,
                    function.source_arity,
                ),
                source_file: input.source_path.clone(),
                module: native.name.clone(),
                function: function.name.clone(),
                arity: function.arity,
                span_start,
                span_end,
                source_sha256: tvm_debug_source_sha256(input.source_text.as_bytes()),
                source_origin,
                continuation_ids: native
                    .continuations
                    .iter()
                    .filter(|continuation| {
                        continuation.source_module == function.source_module
                            && continuation.source_function == function.source_function
                            && continuation.source_arity == function.source_arity
                    })
                    .map(|continuation| continuation.id)
                    .collect(),
                continuation_spans,
                core_schema: input.core_schema.clone(),
                proof_readiness: input.proof_readiness.clone(),
            });
        }
    }
    records.sort_by(|left, right| {
        left.module
            .cmp(&right.module)
            .then_with(|| left.function.cmp(&right.function))
            .then_with(|| left.arity.cmp(&right.arity))
    });
    let records = encode_tvm_native_debug(&records).map_err(String::from)?;
    let Some(sites) = sites.filter(|sites| !sites.diagnostics.is_empty()) else {
        return Ok(records);
    };
    let mut locations = BTreeMap::new();
    for input in inputs {
        let Some(entries) = sites.diagnostics.get(&input.module) else {
            continue;
        };
        let mut lines = vec![0];
        lines.extend(
            input
                .source_text
                .match_indices('\n')
                .map(|(offset, _)| offset + 1),
        );
        for (key, span) in entries {
            if input.source_text.get(span.start..span.end).is_none() {
                return Err(format!(
                    "error[tvm.debug.operation_span]: invalid operation span in {}",
                    input.module
                ));
            }
            let line = lines.partition_point(|&offset| offset <= span.start);
            let column = input.source_text[lines[line - 1]..span.start]
                .chars()
                .count()
                + 1;
            locations.insert(
                (key.start as u64, key.end as u64),
                format!("{}:{line}:{column}", input.module),
            );
        }
    }
    crate::runtime::native_image::debug::with_operation_locations(records, locations)
        .map_err(String::from)
}

/// Recover an ordinary declaration when Core has no parser-owned span.
fn function_source_span(
    syntax: &SyntaxModuleOutput,
    function_name: &str,
    arity: usize,
) -> Option<(usize, usize)> {
    syntax
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Function { name, params, .. }
                if name == function_name && params.len() == arity =>
            {
                Some((declaration.span.start, declaration.span.end))
            }
            SyntaxDeclarationPayload::Method { name, params, .. }
                if name == function_name && params.len() + 1 == arity =>
            {
                Some((declaration.span.start, declaration.span.end))
            }
            SyntaxDeclarationPayload::Constructor { name, clauses, .. }
                if name == function_name =>
            {
                clauses
                    .iter()
                    .filter(|clause| clause.params.len() == arity)
                    .map(|clause| (clause.span.start, clause.span.end))
                    .reduce(|left, right| (left.0.min(right.0), left.1.max(right.1)))
            }
            _ => None,
        })
        .reduce(|left, right| (left.0.min(right.0), left.1.max(right.1)))
}
