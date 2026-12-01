//! JavaScript host operations retain their pinned TypeScript names and call shape.

use std::collections::BTreeMap;
use std::fmt;

use crate::support::js_binding_registry::{is_cleanup_callback, is_unit_type, option_payload};
use crate::terlan_typeck::{visit_core_expr_mut, CoreExpr, CoreIntrinsicId, CoreModule, CoreType};

/// A checked host call has no matching binding or has an incompatible arity.
#[derive(Debug)]
pub(super) struct BindingError(String);

impl fmt::Display for BindingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "error[js.binding]: {}", self.0)
    }
}

impl std::error::Error for BindingError {}

/// Native-only providers are supplied by the selected JavaScript host.
pub(super) fn is_binding_module(module: &str) -> bool {
    crate::support::js_binding_registry::registry()
        .is_ok_and(|registry| registry.modules.contains_key(module))
}

/// Materializes foreign declarations as typed host operations before source linking.
pub(super) fn materialize(core: &mut CoreModule) {
    use crate::terlan_typeck::{
        CoreEffectSet, CoreExprSummary, CoreFunctionClause, CoreIntrinsicCall, CorePattern,
        CoreProofCoverage,
    };
    if !core.module.starts_with("std.js.") && !is_binding_module(&core.module) {
        return;
    }
    for function in &mut core.functions {
        let native = function.clauses.is_empty()
            || matches!(function.clauses.as_slice(),
            [clause] if matches!(clause.body.core_expr.as_ref(), Some(CoreExpr::Var(name) | CoreExpr::Atom(name)) if name == "native"));
        if !native {
            continue;
        }
        let Some(parameter_types) = function
            .params
            .iter()
            .map(|parameter| parameter.core_ty.clone())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let Some(return_type) = function.core_return_type.clone() else {
            continue;
        };
        let operation = format!("{}.{}", core.module, function.name);
        let names = function
            .params
            .iter()
            .map(|parameter| parameter.name.clone())
            .collect::<Vec<_>>();
        function.native_operation = Some(operation.clone());
        function.clauses = vec![CoreFunctionClause {
            patterns: names.clone(),
            core_patterns: names
                .iter()
                .map(|name| Some(CorePattern::Var(name.clone())))
                .collect(),
            pattern_proof_coverage: vec![CoreProofCoverage::LeanCovered; names.len()],
            pattern_checked_preservation_evidence: vec![None; names.len()],
            guard: None,
            body: CoreExprSummary {
                kind: "NativeOperation".into(),
                core_expr: Some(CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: CoreIntrinsicId::NativeOperation {
                        operation,
                        parameter_types,
                    },
                    args: names.into_iter().map(CoreExpr::Var).collect(),
                    return_type,
                    effects: CoreEffectSet {
                        effects: vec!["js-host".into()],
                    },
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                })),
                checked_preservation_evidence: None,
                proof_coverage: CoreProofCoverage::ProofModelRequired,
                text: None,
                remote: None,
                operator: None,
                arity: function.arity,
                children: Vec::new(),
            },
        }];
    }
}

/// Lowers checked foreign calls and emits only the host adapters they require.
pub(super) fn lower(core: &mut CoreModule) -> Result<String, BindingError> {
    crate::support::js_binding_registry::registry().map_err(BindingError)?;
    let mut imports = BTreeMap::new();
    let mut required = BTreeMap::new();
    let mut failure = None;
    for function in &mut core.functions {
        for clause in &mut function.clauses {
            for summary in clause
                .guard
                .iter_mut()
                .chain(std::iter::once(&mut clause.body))
            {
                let Some(expression) = &mut summary.core_expr else {
                    continue;
                };
                visit_core_expr_mut(expression, &mut |expression| {
                    let (operation, arity, dictionary_receiver) = match expression {
                        CoreExpr::Call { function, args, .. } if is_host_operation(function) => {
                            (function.clone(), args.len(), false)
                        }
                        CoreExpr::RemoteCall {
                            module,
                            function,
                            args,
                            ..
                        } if is_binding_module(module) => {
                            (format!("{module}.{function}"), args.len(), false)
                        }
                        CoreExpr::Intrinsic(call) => {
                            let CoreIntrinsicId::NativeOperation {
                                operation,
                                parameter_types,
                            } = &call.id
                            else {
                                return;
                            };
                            if !is_host_operation(operation) {
                                return;
                            }
                            (
                                operation.clone(),
                                call.args.len(),
                                parameter_types.first().is_some_and(has_dictionary_arm),
                            )
                        }
                        _ => return,
                    };
                    match adapter(&operation, arity, dictionary_receiver, &mut imports) {
                        Ok((source, own_index)) => {
                            let prefix = if own_index { "$jsOwnIndex$" } else { "$js$" };
                            let name = format!("{prefix}{}", operation.replace('.', "$"));
                            required.insert(name.clone(), (arity, source));
                            match expression {
                                CoreExpr::Call { function, .. } => *function = name,
                                CoreExpr::RemoteCall {
                                    args, type_args, ..
                                } => {
                                    *expression = CoreExpr::Call {
                                        function: name,
                                        args: std::mem::take(args),
                                        type_args: std::mem::take(type_args),
                                    };
                                }
                                CoreExpr::Intrinsic(call) => {
                                    *expression = CoreExpr::Call {
                                        function: name,
                                        args: std::mem::take(&mut call.args),
                                        type_args: Vec::new(),
                                    };
                                }
                                _ => unreachable!(),
                            }
                        }
                        Err(error) => failure = Some(error),
                    }
                });
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    let mut source = imports
        .into_iter()
        .map(|(specifier, alias)| {
            let specifier =
                serde_json::to_string(&specifier).expect("serializable module specifier");
            format!("import * as {alias} from {specifier};\n")
        })
        .collect::<String>();
    source.extend(required.into_iter().map(|(name, (arity, expression))| {
        let parameters = (0..arity)
            .map(|index| format!("a{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("function {name}({parameters}) {{ return {expression}; }}\n")
    }));
    Ok(source)
}

fn is_host_operation(operation: &str) -> bool {
    operation.starts_with("std.js.")
        || operation
            .rsplit_once('.')
            .is_some_and(|(module, _)| is_binding_module(module))
}

fn has_dictionary_arm(ty: &CoreType) -> bool {
    match ty {
        CoreType::Apply { constructor, .. } => matches!(
            constructor.as_str(),
            "std.js.Record"
                | "std.js.Record.Record"
                | "std.js.ReadonlyRecord"
                | "std.js.ReadonlyRecord.ReadonlyRecord"
        ),
        CoreType::Union(arms) => arms.iter().any(has_dictionary_arm),
        CoreType::Named(name) => name.rsplit_once('.').is_some_and(|(owner, leaf)| {
            let path = crate::terlan_hir::public_type_path(owner, leaf);
            crate::support::js_binding_registry::typescript_dictionary_shape(&path).is_some()
        }),
        _ => false,
    }
}

fn adapter(
    operation: &str,
    arity: usize,
    dictionary_receiver: bool,
    imports: &mut BTreeMap<String, String>,
) -> Result<(String, bool), BindingError> {
    let bridge = match operation {
        "std.js.Number.from_float"
        | "std.js.Number.to_float"
        | "std.js.Array.as_readonly"
        | "std.js.Iterable.from_array"
        | "std.js.Iterable.from_readonly_array"
        | "std.js.Iterable.from_set"
        | "std.js.Iterable.from_map"
        | "std.js.Intersection.left"
        | "std.js.Intersection.right" => Some((1, "a0")),
        "std.js.Callable.from_function"
        | "std.js.Callable.from_function_with_any_arguments"
        | "std.js.Callable.from_nullary_function" => Some((1, "a0")),
        "std.js.Callable.from_rest_function" => Some((1, "(...args) => a0(args)")),
        "std.js.Callable.string_constructor" => Some((0, "globalThis.String")),
        "std.js.Callable.number_constructor" => Some((0, "globalThis.Number")),
        "std.js.Callable.boolean_constructor" => Some((0, "globalThis.Boolean")),
        "std.js.Null.value" => Some((0, "null")),
        "std.js.Undefined.value" => Some((0, "undefined")),
        "std.js.Number.to_string" => Some((1, "String(a0)")),
        "std.js.Array.from_list" | "std.js.Array.to_list" => Some((1, "a0.slice()")),
        "std.js.Array.length" => Some((1, "a0.length")),
        "std.js.Array.get_at" => Some((2, "a0[a1]")),
        "std.js.Array.iterator" => Some((1, "a0.values()")),
        "std.js.Record.from_entries" => Some((1, "Object.fromEntries(a0)")),
        "std.js.Record.get" => Some((2, "(Object.prototype.hasOwnProperty.call(a0, a1) ? ['some', a0[a1]] : 'none')")),
        "std.js.Record.put" => Some((3, "(Object.defineProperty(a0, a1, { value: a2, writable: true, enumerable: true, configurable: true }), 'unit')")),
        "std.js.Record.as_object" => Some((1, "a0")),
        "std.js.Record.partial" => Some((1, "a0")),
        "std.js.StringKeys.as_string" => Some((1, "a0")),
        "std.js.ReadonlyRecord.get" => Some((2, "a0[a1]")),
        "std.js.ReadonlyRecord.get_optional" => Some((2, "((value) => value === undefined ? 'none' : ['some', value])(a0[a1])")),
        "std.js.Unknown.as_string" => Some((1, "(typeof a0 === 'string' ? ['some', a0] : 'none')")),
        "std.js.Unknown.as_bool" => Some((1, "(typeof a0 === 'boolean' ? ['some', a0] : 'none')")),
        "std.js.Unknown.from_bool" | "std.js.Unknown.from_object" => Some((1, "a0")),
        "std.js.Promise.from_task" | "std.js.Promise.to_task" => Some((1, "a0")),
        "std.js.Promise.observe" => Some((3, "(a0.then(a1, a2), 'unit')")),
        _ => None,
    };
    if let Some((expected, expression)) = bridge {
        return checked_arity(operation, arity, expected).map(|()| (expression.into(), false));
    }
    let (module, name) = operation.rsplit_once('.').unwrap_or(("", ""));
    let registry = crate::support::js_binding_registry::registry().map_err(BindingError)?;
    if let Some(rule) = registry.constrained_receiver_operation(module, name) {
        checked_arity(operation, arity, 2)?;
        let key = serde_json::to_string(&rule.js_name).expect("serializable property name");
        return Ok((format!("a0[{key}](a1)"), false));
    }
    let member = registry
        .modules
        .get(module)
        .into_iter()
        .flatten()
        .find(|member| member.name == name && member.arity == arity)
        .ok_or_else(|| BindingError(format!("unsupported host operation {operation}/{arity}")))?;
    // A projected dictionary read can yield Undefined when an own key is
    // absent, including when JavaScript would find it on the prototype.
    if dictionary_receiver
        && member.kind == "index"
        && member
            .return_type
            .strip_prefix(crate::support::js_binding_registry::RECORD_READ_INDEX)
            .is_some_and(|args| args.starts_with('['))
    {
        checked_arity(operation, arity, 2)?;
        return Ok((
            "(Object.prototype.hasOwnProperty.call(a0, a1) ? a0[a1] : undefined)".into(),
            true,
        ));
    }
    if dictionary_receiver
        && member.kind == "index_set"
        && member.parameters.last().is_some_and(|parameter| {
            parameter
                .ty
                .strip_prefix(crate::support::js_binding_registry::RECORD_WRITE_INDEX)
                .is_some_and(|args| args.starts_with('['))
        })
    {
        checked_arity(operation, arity, 3)?;
        return Ok((
            "(Object.prototype.hasOwnProperty.call(a0, a1) ? (a0[a1] = a2) : Object.defineProperty(a0, a1, {value: a2, writable: true, enumerable: true, configurable: true}), 'unit')".into(),
            true,
        ));
    }
    let next_index = imports.len();
    let import = member.js_module.as_ref().map(|specifier| {
        imports
            .entry(specifier.clone())
            .or_insert_with(|| format!("$jsModule${next_index}"))
            .as_str()
    });
    member_expression(member, import).map(|expression| (expression, false))
}

fn member_expression(
    member: &crate::support::js_binding_registry::Member,
    module_import: Option<&str>,
) -> Result<String, BindingError> {
    let key = serde_json::to_string(&member.js_name).expect("serializable property name");
    let result = match member.kind.as_str() {
        "identity" if member.arity == 1 && member.parameters.is_empty() => "a0".into(),
        "record_entries" => "Object.fromEntries(a0)".into(),
        "module_value" => {
            let import = module_import
                .ok_or_else(|| BindingError("missing JavaScript module import".into()))?;
            format!("{import}[{key}]")
        }
        "receiver_function" => "function(...args) { return a0(this, ...args); }".into(),
        "receiver_procedure" => "function(...args) { a0(this, ...args); }".into(),
        "receiver_variadic_function" => "function(...args) { return a0(this, args); }".into(),
        "receiver_variadic_procedure" => "function(...args) { a0(this, args); }".into(),
        "receiver_variadic_call" => "Reflect.apply(a0, a1, a2)".into(),
        "receiver_call" => {
            let args = (2..member.arity)
                .map(|index| format!("a{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Reflect.apply(a0, a1, [{args}])")
        }
        "mixin" => {
            let fields = member
                .js_names
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    format!(
                        "{}: a{}",
                        serde_json::to_string(name).expect("serializable member name"),
                        index + 1
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("Object.assign(a0, {{{fields}}})")
        }
        "property" => format!("a0[{key}]"),
        "index" | "index_set" => {
            let key = member.index_template.as_ref().map_or_else(
                || "a1".to_string(),
                |[prefix, suffix]| {
                    let prefix = serde_json::to_string(prefix).expect("serializable index prefix");
                    let suffix = serde_json::to_string(suffix).expect("serializable index suffix");
                    format!("{prefix} + a1 + {suffix}")
                },
            );
            if member.kind == "index" {
                format!("a0[{key}]")
            } else {
                format!("(a0[{key}] = a2)")
            }
        }
        "setter" => {
            let value = parameter_argument(&member.parameters[0], "a1");
            format!("(a0[{key}] = {value})")
        }
        "record" => {
            let fields = member
                .js_names
                .iter()
                .zip(&member.parameters)
                .enumerate()
                .map(|(index, (name, parameter))| {
                    let argument = format!("a{index}");
                    let value = parameter_argument(parameter, &argument);
                    object_field(name, &value, parameter.optional.then_some(index))
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("({{{fields}}})")
        }
        "shape_construct" => {
            let shape = member
                .shape
                .as_ref()
                .ok_or_else(|| BindingError("missing host binding shape".into()))?;
            shape_expression(shape, &member.parameters)
        }
        "record_narrow" => {
            let fields = member
                .record_guard
                .as_deref()
                .ok_or_else(|| BindingError("missing JavaScript record guard".into()))?;
            format!(
                "({} ? a0 : undefined)",
                record_guard_expression(fields, "a0")
            )
        }
        "record_key_narrow" => {
            format!("(a0 != null && typeof a1 === 'string' && a0[{key}] === a1 ? a0 : undefined)")
        }
        "string_narrow" => {
            let templates = member
                .string_templates
                .as_ref()
                .ok_or_else(|| BindingError("missing JavaScript string templates".into()))?;
            format!(
                "({} ? a0 : undefined)",
                string_template_expression(templates, "a0")
            )
        }
        "primitive_narrow" => format!("(typeof a0 === {key} ? a0 : undefined)"),
        "array_narrow" => "(Array.isArray(a0) ? a0 : undefined)".into(),
        "method"
        | "call"
        | "guarded_call"
        | "union_call"
        | "construct"
        | "nonconstructible_call"
        | "class_construct"
        | "tuple_pack"
        | "module_function" => {
            let offset = usize::from(!matches!(
                member.kind.as_str(),
                "tuple_pack" | "module_function"
            ));
            let fixed_arguments = member
                .fixed_key_prefix
                .iter()
                .chain(member.fixed_key.as_ref())
                .map(|key| serde_json::to_string(key).expect("serializable string key"));
            let parameters = member
                .parameters
                .iter()
                .enumerate()
                .map(|(index, parameter)| {
                    if member.predicate_subject == Some(index) {
                        return "subject".into();
                    }
                    let argument = format!("a{}", index + offset);
                    let value = parameter_argument(parameter, &argument);
                    if parameter.rest {
                        format!("...{value}")
                    } else {
                        value
                    }
                });
            let arguments = fixed_arguments
                .chain(parameters)
                .collect::<Vec<_>>()
                .join(", ");
            match member.kind.as_str() {
                "call" | "guarded_call" | "union_call" | "nonconstructible_call" => {
                    format!("a0({arguments})")
                }
                "construct" | "class_construct" => format!("new a0({arguments})"),
                "tuple_pack" => format!("[{arguments}]"),
                "module_function" => {
                    let import = module_import
                        .ok_or_else(|| BindingError("missing JavaScript module import".into()))?;
                    format!("(0, {import}[{key}])({arguments})")
                }
                "method" if member.optional_method => format!("a0[{key}]?.({arguments})"),
                _ => format!("a0[{key}]({arguments})"),
            }
        }
        _ => {
            return Err(BindingError(format!(
                "unknown host binding kind {}",
                member.kind
            )))
        }
    };
    if let Some(subject) = member.predicate_subject {
        let argument =
            parameter_argument(&member.parameters[subject], &format!("a{}", subject + 1));
        return Ok(format!(
            "((subject) => {result} ? ['some', subject] : 'none')({argument})"
        ));
    }
    if let Some(guard) = invocation_guard(&member.kind) {
        let payload = option_payload(&member.return_type).ok_or_else(|| {
            BindingError("guarded JavaScript invocation needs an Option result".into())
        })?;
        let value = adapt_host_return(result, payload, member.undefined_only);
        return Ok(format!("({guard} ? ['some', {value}] : 'none')"));
    }
    Ok(adapt_host_return(
        result,
        &member.return_type,
        member.undefined_only,
    ))
}

fn invocation_guard(kind: &str) -> Option<String> {
    // Reflect.construct checks its newTarget's constructor capability. The
    // proxy trap creates the dummy result without touching that value.
    const CONSTRUCTIBLE: &str = "((value) => { try { Reflect.construct(new Proxy(function() {}, {construct: () => ({})}), [], value); return true; } catch { return false; } })(a0)";
    const CLASS_SOURCE: &str = r"/^class(?:\s|\{|\/)/.test(Function.prototype.toString.call(a0))";
    let function = "typeof a0 === 'function'";
    Some(match kind {
        "guarded_call" => function.into(),
        "nonconstructible_call" => format!("{function} && !{CONSTRUCTIBLE}"),
        "class_construct" => format!("{function} && {CLASS_SOURCE} && {CONSTRUCTIBLE}"),
        _ => return None,
    })
}

fn adapt_host_return(result: String, return_type: &str, undefined_only: bool) -> String {
    if let Some(payload) = option_payload(return_type) {
        let missing = if undefined_only {
            "value === undefined"
        } else {
            "value == null"
        };
        let present = if is_cleanup_callback(payload) {
            "() => (value(), 'unit')"
        } else {
            "value"
        };
        format!("((value) => {missing} ? 'none' : ['some', {present}])({result})")
    } else if is_cleanup_callback(return_type) {
        format!("((cleanup) => () => (cleanup(), 'unit'))({result})")
    } else if is_unit_type(return_type) {
        format!("({result}, 'unit')")
    } else {
        result
    }
}

fn shape_expression(
    shape: &crate::support::js_binding_registry::BindingShape,
    parameters: &[crate::support::js_binding_registry::Parameter],
) -> String {
    use crate::support::js_binding_registry::BindingShape;
    match shape {
        BindingShape::Literal(value) => {
            serde_json::to_string(value).expect("serializable shape literal")
        }
        BindingShape::Null => "null".into(),
        BindingShape::Undefined => "undefined".into(),
        BindingShape::Argument(index) => {
            parameter_argument(&parameters[*index], &format!("a{index}"))
        }
        BindingShape::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(key, value)| {
                    let optional = match value {
                        BindingShape::Argument(index) if parameters[*index].optional => {
                            Some(*index)
                        }
                        _ => None,
                    };
                    object_field(key, &shape_expression(value, parameters), optional)
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("({{{fields}}})")
        }
        BindingShape::Tuple(values) => {
            let values = values
                .iter()
                .map(|value| shape_expression(value, parameters))
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{values}]")
        }
    }
}

fn record_guard_expression(
    fields: &[crate::support::js_binding_registry::BindingFieldCheck],
    value: &str,
) -> String {
    let mut checks = vec![format!(
        "({value} !== null && (typeof {value} === 'object' || typeof {value} === 'function'))"
    )];
    for field in fields {
        let key = serde_json::to_string(&field.key).expect("serializable guard key");
        let check = type_check_expression(&field.check, "item");
        if field.optional {
            checks.push(format!(
                "((item) => item === undefined || {check})({value}[{key}])"
            ));
        } else {
            checks.push(format!(
                "({key} in {value} && ((item) => {check})({value}[{key}]))"
            ));
        }
    }
    format!("({})", checks.join(" && "))
}

fn string_template_expression(templates: &[Vec<String>], value: &str) -> String {
    let templates = serde_json::to_string(templates).expect("serializable string templates");
    format!(
        r#"typeof {value} === 'string' && {templates}.some(parts => {{
            const prefix = parts[0];
            if (parts.length === 1) return {value} === prefix;
            const suffix = parts[parts.length - 1];
            let cursor = prefix.length;
            const end = {value}.length - suffix.length;
            if (cursor > end || !{value}.startsWith(prefix) || !{value}.endsWith(suffix)) return false;
            for (let index = 1; index < parts.length - 1; index++) {{
                const part = parts[index];
                const position = {value}.indexOf(part, cursor);
                if (position < 0 || position + part.length > end) return false;
                cursor = position + part.length;
            }}
            return true;
        }})"#
    )
}

fn type_check_expression(
    check: &crate::support::js_binding_registry::BindingTypeCheck,
    value: &str,
) -> String {
    use crate::support::js_binding_registry::BindingTypeCheck::*;
    match check {
        Literal(literal) => format!(
            "{value} === {}",
            serde_json::to_string(literal).expect("serializable guard literal")
        ),
        Null => format!("{value} === null"),
        Undefined => format!("{value} === undefined"),
        String => format!("typeof {value} === 'string'"),
        Number => format!("typeof {value} === 'number'"),
        Boolean => format!("typeof {value} === 'boolean'"),
        BigInt => format!("typeof {value} === 'bigint'"),
        Unknown => "true".into(),
        Never => "false".into(),
        Union(arms) => {
            let checks = arms
                .iter()
                .map(|arm| type_check_expression(arm, value))
                .collect::<Vec<_>>();
            format!("({})", checks.join(" || "))
        }
        Object(fields) => record_guard_expression(fields, value),
    }
}

fn object_field(name: &str, value: &str, optional: Option<usize>) -> String {
    // Computed keys create an own property even for __proto__.
    let key = serde_json::to_string(name).expect("serializable record key");
    if let Some(index) = optional {
        format!("...(a{index} === 'none' ? {{}} : {{[{key}]: {value}}})")
    } else {
        format!("[{key}]: {value}")
    }
}

fn parameter_argument(
    parameter: &crate::support::js_binding_registry::Parameter,
    argument: &str,
) -> String {
    let missing = if parameter.undefined_only {
        "undefined"
    } else {
        "null"
    };
    if parameter.optional {
        let inner = decode_nullable_argument(&format!("{argument}[1]"), &parameter.ty, missing);
        format!("({argument} === 'none' ? undefined : {inner})")
    } else {
        decode_nullable_argument(argument, &parameter.ty, missing)
    }
}

fn decode_nullable_argument(argument: &str, ty: &str, missing: &str) -> String {
    if let Some(inner) = option_payload(ty) {
        let present = decode_nullable_argument(&format!("{argument}[1]"), inner, "null");
        format!("({argument} === 'none' ? {missing} : {present})")
    } else {
        argument.into()
    }
}

fn checked_arity(operation: &str, actual: usize, expected: usize) -> Result<(), BindingError> {
    if actual == expected {
        Ok(())
    } else {
        Err(BindingError(format!(
            "{operation} expects {expected} arguments, got {actual}"
        )))
    }
}

#[cfg(test)]
#[path = "js_bindings_test.rs"]
mod tests;
