//! Resolve and validate a direct call once, then emit that exact target.

use super::*;

pub(super) enum Owner<'a> {
    Local(&'a str),
    Import {
        requested: &'a str,
        current: &'a str,
    },
}

#[derive(Clone, Copy)]
pub(super) enum CallResult {
    Value(NativeType),
    Mutable(NativeType),
}

impl CallResult {
    fn accepts(self, result: NativeType) -> bool {
        match self {
            Self::Value(expected) => result == expected,
            Self::Mutable(receiver) => result == receiver || result == NativeType::Unit,
        }
    }

    fn continuation(self, result: NativeType) -> Option<NativeType> {
        match self {
            Self::Mutable(receiver) if result != receiver => Some(receiver),
            _ => None,
        }
    }
}

pub(super) fn invoke_call(
    owner: Owner<'_>,
    callee: &str,
    arguments: &[String],
    result: CallResult,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    let arity = arguments.len();
    let validate_receiver = |actual: Option<&NativeType>, expected: NativeType| {
        let actual = actual.ok_or_else(|| {
            adapter_error(
                "call",
                format!("mutable call `{callee}/0` has no receiver argument"),
            )
        })?;
        if *actual != expected {
            return Err(adapter_error(
                    "call",
                    format!(
                        "mutable call `{callee}/{arity}` continuation does not preserve its receiver type"
                    ),
                ));
        }
        Ok(())
    };
    let mut args = Vec::with_capacity(arity);
    let mut types = Vec::with_capacity(arity);
    let mut read = |expected_receiver: Option<NativeType>| -> NativeIrResult<()> {
        if let (Some(expected), []) = (expected_receiver, arguments) {
            validate_receiver(None, expected)?;
        }
        for (index, name) in arguments.iter().enumerate() {
            let (expr, ty) = value_operand(name, values)?;
            if let (Some(expected), 0) = (expected_receiver, index) {
                validate_receiver(Some(&ty), expected)?;
            }
            args.push(expr);
            types.push(ty);
        }
        Ok(())
    };
    let (target, preserve) = match owner {
        Owner::Local(module) => {
            let target = functions
                .get(&(module.to_owned(), callee.to_owned(), arity))
                .ok_or_else(|| {
                    adapter_error(
                        "call",
                        format!("local callable `{callee}/{arity}` is not in this ABI module"),
                    )
                })?;
            if !result.accepts(target.result) {
                let message = match result {
                    CallResult::Value(_) => {
                        format!("local call `{callee}/{arity}` has the wrong result type")
                    }
                    CallResult::Mutable(_) => format!(
                        "mutable call `{callee}/{arity}` returns neither its receiver nor Unit"
                    ),
                };
                return Err(adapter_error("call", message));
            }
            let continuation = result.continuation(target.result);
            read(continuation)?;
            if types != target.parameters {
                return Err(adapter_error(
                    "call",
                    format!(
                        "local call `{callee}/{arity}` has incompatible arguments: expected {:?}, found {:?}",
                        target.parameters,
                        types,
                    ),
                ));
            }
            (target, continuation.is_some())
        }
        Owner::Import { requested, current } => {
            read(None)?;
            let target = select_import(requested, current, callee, &types, result, functions)?;
            let continuation = result.continuation(target.result);
            if let Some(expected) = continuation {
                validate_receiver(types.first(), expected)?;
            }
            (target, continuation.is_some())
        }
    };
    let continuation = preserve.then(|| args[0].clone());
    let call = NativeExpr::Call {
        function: target.index,
        args,
    };
    Ok(match continuation {
        Some(receiver) => NativeExpr::Let {
            bindings: vec![call],
            body: Box::new(receiver),
        },
        None => call,
    })
}

/// A qualified declaration wins first. Short names restrict the candidates
/// only if at least one signature-compatible owner has that name.
fn select_import<'a>(
    requested: &str,
    current: &str,
    callee: &str,
    arguments: &[NativeType],
    result: CallResult,
    functions: &'a FunctionCatalog,
) -> NativeIrResult<&'a LocalFunction> {
    let arity = arguments.len();
    let preferred = if requested.is_empty() {
        current
    } else {
        requested
    };
    let matches =
        |target: &LocalFunction| result.accepts(target.result) && target.parameters == arguments;
    if let Some(target) = functions.get(&(preferred.to_owned(), callee.to_owned(), arity)) {
        if matches(target) {
            return Ok(target);
        }
    }
    let mut candidates = Vec::new();
    let mut restricted = false;
    for ((module, name, count), target) in functions.iter() {
        if *count != arity || name != callee || module == preferred {
            continue;
        }
        let scoped = requested.is_empty() || module.rsplit('.').next() == Some(requested);
        if (restricted && !scoped) || !matches(target) {
            continue;
        }
        if scoped && !restricted {
            restricted = true;
            candidates.clear();
        }
        candidates.push((module.as_str(), target));
    }
    match candidates.as_slice() {
        [(_, target)] => Ok(*target),
        [] => {
            let message = match result {
                CallResult::Mutable(_) => {
                    format!("mutable callable `{callee}/{arity}` has no signature-compatible owner")
                }
                CallResult::Value(expected) => {
                    let available = functions
                        .iter()
                        .filter(|((_module, name, count), _)| name == callee && *count == arity)
                        .map(|((module, _, _), target)| {
                            format!("{module}({:?}) -> {:?}", target.parameters, target.result)
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("callable `{callee}/{arity}` has no signature-compatible owner for ({arguments:?}) -> {expected:?}; available: {available}")
                }
            };
            Err(adapter_error("call", message))
        }
        _ => {
            let prefix = match result {
                CallResult::Value(_) => "",
                CallResult::Mutable(_) => "mutable ",
            };
            let owners = candidates
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
                .join(", ");
            Err(adapter_error(
                "call",
                format!(
                    "{prefix}callable `{callee}/{arity}` has ambiguous signature-compatible owners: {owners}"
                ),
            ))
        }
    }
}
