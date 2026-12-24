//! Resolves transparent source aliases to concrete CoreIR storage types.

#[path = "transparent_aliases/constructors.rs"]
mod constructors;
use constructors::{explicit_struct_constructor, transparent_alias_constructor_tag};

#[path = "transparent_aliases/phase.rs"]
mod phase;
use phase::Phase;

#[path = "transparent_aliases/types.rs"]
mod types;
use types::*;

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    core_type_from_text, CoreExpr, CoreIntrinsicId, CoreModule, CorePattern, CoreRecordExprField,
    CoreStructTypeField, CoreTupleTypeElem, CoreType,
};

#[cfg(test)]
#[path = "transparent_aliases_test.rs"]
mod tests;

#[derive(Clone)]
struct Alias {
    module: String,
    imports: Vec<String>,
    params: Vec<String>,
    body: CoreType,
    recursive: bool,
    // Only top-level, binder-free requests are independent of the caller.
    // Keep recursive expansion and the later storage pass separate.
    resolved: [std::sync::OnceLock<CoreType>; 2],
    record_pattern_keys: Option<Vec<String>>,
}

/// Keep ambiguous suffixes unresolved, including multi-segment suffixes.
/// Build the index once per pass from the same declarations as the resolver.
struct AliasInventory {
    storage: bool,
    entries: HashMap<String, Alias>,
    suffixes: HashMap<String, Option<String>>,
    union_variants: std::sync::OnceLock<HashSet<String>>,
}

impl AliasInventory {
    fn new(entries: HashMap<String, Alias>) -> Self {
        let mut suffixes = HashMap::new();
        for key in entries.keys() {
            for (index, _) in key.match_indices('.') {
                suffixes
                    .entry(key[index + 1..].to_string())
                    .and_modify(|entry| *entry = None)
                    .or_insert_with(|| Some(key.clone()));
            }
        }
        let mut inventory = Self {
            storage: false,
            entries,
            suffixes,
            union_variants: Default::default(),
        };
        mark_recursive_aliases(&mut inventory);
        inventory
    }
}

struct AliasScope<'a> {
    inventory: &'a AliasInventory,
    parameters: &'a [String],
    defer_inferred_constructors: bool,
}

pub(in crate::compiler::native_ir) fn expand_transparent_aliases(
    cores: &mut [CoreModule],
) -> Result<(), String> {
    super::super::dynamic_return::prepare_field_storage(cores);
    expand_aliases(cores, Phase::Initial)
}

/// Expands newly generated aliases while retaining generic constructors whose
/// result still depends on application-wide specialization.
pub(super) fn expand_pre_specialization_transparent_aliases(
    cores: &mut [CoreModule],
) -> Result<(), String> {
    expand_aliases(cores, Phase::BeforeSpecialization)
}

/// Expands aliases introduced after the initial application-wide pass without
/// unrolling recursive storage aliases by another structural layer.
pub(super) fn expand_generated_transparent_aliases(cores: &mut [CoreModule]) -> Result<(), String> {
    expand_aliases(cores, Phase::Generated)
}

/// Only after dispatch and specialization may generic opaque values use
/// their provider's declared representation for physical storage.
pub(super) fn expand_storage_aliases(cores: &mut [CoreModule]) -> Result<(), String> {
    expand_aliases(cores, Phase::Storage)
}

fn expand_aliases(cores: &mut [CoreModule], phase: Phase) -> Result<(), String> {
    let aliases = phase.inventory(cores);
    let nominal_parameters = super::super::generic_specialization::nominal_parameter_catalog(cores);
    let expand_recursive = phase == Phase::Initial;
    let defer_inferred_constructors = matches!(phase, Phase::Initial | Phase::BeforeSpecialization);
    crate::compiler_workers::for_each_mut("native-alias-expansion", cores, 16, |core| {
        let module = core.module.clone();
        let imports = core
            .imports
            .iter()
            .map(|import| import.module.clone())
            .collect::<Vec<_>>();
        for declaration in &mut core.types {
            let parameters = declaration.parameter_names();
            let scope = AliasScope {
                inventory: &aliases,
                parameters: &parameters,
                defer_inferred_constructors,
            };
            if expand_recursive
                && parameters.is_empty()
                && matches!(declaration.core_body, Some(CoreType::Union(_)))
            {
                let key = format!("{module}.{}", declaration.name);
                if let Some(body) = recursive_union(&key, &module, &imports, &scope) {
                    declaration.core_body = Some(body);
                }
            }
            // The Effect intrinsic survives pruning of its source `run`
            // declaration. Retain the same expanded generic schema used by its
            // operands so result inference can use the canonical type instead.
            // The registry also reads the declaration of a recursive union.
            // Close its field representations alongside the expanded signatures
            // without unfolding the recursion anchor a second time.
            if (module == "std.core.Effect" && declaration.name == "Effect")
                || (phase == Phase::Storage
                    && parameters.is_empty()
                    && declaration.core_body.as_ref().is_some_and(|body| {
                        super::super::constructors::has_recursive_payload(
                            &format!("{module}.{}", declaration.name),
                            body,
                        )
                    }))
            {
                if let Some(body) = &mut declaration.core_body {
                    *body = resolve(
                        body,
                        &module,
                        &imports,
                        &scope,
                        &mut HashSet::new(),
                        expand_recursive,
                    );
                }
            }
            if let Some(CoreType::Struct { fields, .. }) = &mut declaration.core_body {
                *fields = CoreStructTypeField::map_types(fields, |ty| {
                    resolve(
                        ty,
                        &module,
                        &imports,
                        &scope,
                        &mut HashSet::new(),
                        expand_recursive,
                    )
                });
            }
        }
        let scope = AliasScope {
            inventory: &aliases,
            parameters: &[],
            defer_inferred_constructors,
        };
        for constructor in &mut core.constructors {
            for parameter in &mut constructor.params {
                if let Some(ty) = &mut parameter.core_ty {
                    *ty = resolve(
                        ty,
                        &module,
                        &imports,
                        &scope,
                        &mut HashSet::new(),
                        expand_recursive,
                    );
                }
            }
            if let Some(parameter) = &mut constructor.vararg {
                if let Some(ty) = &mut parameter.core_ty {
                    *ty = resolve(
                        ty,
                        &module,
                        &imports,
                        &scope,
                        &mut HashSet::new(),
                        expand_recursive,
                    );
                }
            }
            if let Some(ty) = &mut constructor.core_return_type {
                *ty = resolve(
                    ty,
                    &module,
                    &imports,
                    &scope,
                    &mut HashSet::new(),
                    expand_recursive,
                );
            }
        }
        for function in &mut core.functions {
            let mut parameters = function.generic_parameter_names();
            parameters.extend(
                super::super::generic_specialization::inherited_nominal_parameters(
                    function,
                    &nominal_parameters,
                ),
            );
            let scope = AliasScope {
                inventory: &aliases,
                parameters: &parameters,
                defer_inferred_constructors,
            };
            for bound in &mut function.generic_bounds {
                // Conformance arguments already use expanded aliases. Resolve
                // the required arguments in the caller's lexical scope too,
                // keeping the trait identity separate from type aliases.
                if let CoreType::Apply { args, .. } = bound {
                    for argument in args {
                        *argument = resolve(
                            argument,
                            &module,
                            &imports,
                            &scope,
                            &mut HashSet::new(),
                            expand_recursive,
                        );
                    }
                }
            }
            for parameter in &mut function.params {
                if parameter.core_ty.is_none() {
                    parameter.core_ty = core_type_from_text(&parameter.ty);
                }
                if let Some(ty) = &mut parameter.core_ty {
                    *ty = resolve(
                        ty,
                        &module,
                        &imports,
                        &scope,
                        &mut HashSet::new(),
                        expand_recursive,
                    );
                }
            }
            if function.core_return_type.is_none() {
                function.core_return_type = core_type_from_text(&function.return_type);
            }
            if let Some(ty) = &mut function.core_return_type {
                *ty = resolve(
                    ty,
                    &module,
                    &imports,
                    &scope,
                    &mut HashSet::new(),
                    expand_recursive,
                );
            }
            for clause in &mut function.clauses {
                for pattern in clause.core_patterns.iter_mut().flatten() {
                    resolve_pattern(pattern, &module, &imports, &scope);
                }
                if let Some(guard) = clause
                    .guard
                    .as_mut()
                    .and_then(|summary| summary.core_expr.as_mut())
                {
                    resolve_expr(guard, &module, &imports, &scope, expand_recursive);
                }
                if let Some(body) = clause.body.core_expr.as_mut() {
                    resolve_expr(body, &module, &imports, &scope, expand_recursive);
                }
            }
        }
        Ok(())
    })
}

fn resolve(
    ty: &CoreType,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    visiting: &mut HashSet<String>,
    expand_recursive: bool,
) -> CoreType {
    resolve_bound(
        ty,
        module,
        imports,
        aliases,
        visiting,
        expand_recursive,
        &[],
    )
}

fn prepare_mailbox_record(
    owner: &str,
    args: &mut [CoreType],
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) {
    if let Some((_, alias)) = find_alias(owner, module, imports, aliases) {
        if let CoreType::Struct { fields, .. } = &alias.body {
            super::super::dynamic_return::prepare_record_storage(fields, &alias.params, args);
        }
    }
}

fn resolve_bound(
    ty: &CoreType,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    visiting: &mut HashSet<String>,
    expand_recursive: bool,
    arguments: &[CoreType],
) -> CoreType {
    let mut child = |ty: &CoreType| {
        resolve_bound(
            ty,
            module,
            imports,
            aliases,
            visiting,
            expand_recursive,
            arguments,
        )
    };
    match ty {
        // Value refinements distinguish overloads until selection. Only
        // physical lowering shares their scalar representation.
        CoreType::IntLiteral(_) => CoreType::Int,
        // Unit's public alias and source sentinel share one native storage type,
        // including inside callback signatures and generic aggregate arguments.
        CoreType::AtomLiteral(value) if value == "unit" => CoreType::unit(),
        CoreType::Named(name) if name != "Unit" && CoreType::is_unit_name(name) => CoreType::unit(),
        CoreType::Apply { constructor, args } => {
            let mut args = args.iter().map(&mut child).collect::<Vec<_>>();
            // Both ends of a mailbox use the same protocol layout even when
            // only the sender has evidence of scalar storage. Handles remain
            // opaque identifiers and never store a copy of the message.
            if super::super::standard_abi::message(constructor)
                || (aliases.inventory.storage
                    && super::super::standard_abi::mailbox_handle(constructor))
            {
                if let [payload] = args.as_mut_slice() {
                    // A wrapper cast may survive specialization inside a send.
                    // Give its literal the receiver's full storage contract
                    // before allocating it, including nested open fields.
                    if aliases.inventory.storage {
                        super::super::dynamic_return::prepare_mailbox_payload(
                            payload,
                            |owner, args| {
                                prepare_mailbox_record(owner, args, module, imports, aliases);
                            },
                        );
                    } else {
                        super::super::dynamic_return::prepare_open_payload(payload);
                    }
                }
            }
            if let Some(projected) = native_application(constructor, &args) {
                return projected;
            }
            if let Some((key, alias)) = find_alias(constructor, module, imports, aliases) {
                if alias.recursive && !expand_recursive {
                    return CoreType::Apply {
                        constructor: key,
                        args,
                    };
                }
                // Nominal struct applications keep their type arguments in
                // their managed identity; only transparent aliases erase them.
                if let CoreType::Struct { fields, .. } = &alias.body {
                    if !alias.params.is_empty() {
                        if aliases.inventory.storage {
                            super::super::dynamic_return::prepare_record_storage(
                                fields,
                                &alias.params,
                                &mut args,
                            );
                        }
                        return CoreType::Apply {
                            constructor: key,
                            args,
                        };
                    }
                }
                if alias.params.len() == args.len() && visiting.insert(key.clone()) {
                    let resolved = resolve_bound(
                        &alias.body,
                        &alias.module,
                        &alias.imports,
                        &AliasScope {
                            parameters: &alias.params,
                            ..*aliases
                        },
                        visiting,
                        expand_recursive,
                        &args,
                    );
                    visiting.remove(&key);
                    return resolved;
                }
            }
            CoreType::Apply {
                constructor: constructor.clone(),
                args,
            }
        }
        CoreType::Named(name) => {
            // Arguments were resolved in the caller's scope. Reopening them here
            // captures caller names and unfolds recursive fields once per alias.
            if let Some((_, value)) = aliases
                .parameters
                .iter()
                .zip(arguments)
                .find(|(param, _)| *param == name)
            {
                return value.clone();
            }
            if let Some((key, alias)) = find_alias(name, module, imports, aliases) {
                if alias.recursive && (!expand_recursive || visiting.contains(&key)) {
                    return CoreType::Named(key);
                }
                let cacheable = visiting.is_empty() && aliases.parameters.is_empty();
                if alias.params.is_empty() && visiting.insert(key.clone()) {
                    let mut expand = || {
                        resolve(
                            &alias.body,
                            &alias.module,
                            &alias.imports,
                            aliases,
                            visiting,
                            expand_recursive,
                        )
                    };
                    let resolved = if cacheable {
                        alias.resolved[usize::from(expand_recursive)]
                            .get_or_init(expand)
                            .clone()
                    } else {
                        expand()
                    };
                    visiting.remove(&key);
                    return resolved;
                }
            }
            if name == "Unit" && !aliases.parameters.contains(name) {
                return CoreType::unit();
            }
            ty.clone()
        }
        CoreType::List(element) => CoreType::List(Box::new(child(element))),
        CoreType::Tuple(elements) => CoreType::Tuple(
            elements
                .iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => CoreTupleTypeElem::Type(child(ty)),
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty: child(ty),
                    },
                })
                .collect(),
        ),
        CoreType::Struct { name, fields } => CoreType::Struct {
            name: name.clone(),
            fields: CoreStructTypeField::map_types(fields, child),
        },
        CoreType::Map(fields) => CoreType::Map(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    field.value = child(&field.value);
                    field
                })
                .collect(),
        ),
        CoreType::Arrow {
            params,
            return_type,
        } => CoreType::Arrow {
            params: params.iter().map(&mut child).collect(),
            return_type: Box::new(child(return_type)),
        },
        CoreType::Union(types) => native_union(types.iter().map(&mut child).collect()),
        _ => ty.clone(),
    }
}

fn resolve_expr(
    expr: &mut CoreExpr,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    expand_recursive: bool,
) {
    let mut resolve_type = |ty: &mut CoreType| {
        *ty = resolve(
            ty,
            module,
            imports,
            aliases,
            &mut HashSet::new(),
            expand_recursive,
        );
    };
    match expr {
        CoreExpr::Cast { expr, target_type } => {
            resolve_type(target_type);
            // An explicit open cast commits to a shared representation.
            // Make it visible before generic calls collect input witnesses.
            if matches!(target_type, CoreType::Term | CoreType::Dynamic) {
                super::super::dynamic_return::prepare_open_payload(target_type);
            }
            if constructors::resolve_cast_constructor(
                expr,
                target_type,
                module,
                imports,
                aliases,
                expand_recursive,
            ) {
                return;
            }
            resolve_expr(expr, module, imports, aliases, expand_recursive);
        }
        CoreExpr::Intrinsic(call) => {
            for arg in &mut call.args {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
            resolve_type(&mut call.return_type);
            match &mut call.id {
                CoreIntrinsicId::VmProcessSendMessage(ty)
                | CoreIntrinsicId::VmProcessReceiveMessage(ty)
                | CoreIntrinsicId::VmProcessSpawn(ty)
                | CoreIntrinsicId::VmProcessSpawnDetached(ty)
                | CoreIntrinsicId::VmProcessEntry(ty)
                | CoreIntrinsicId::VmProcessCurrent(ty)
                | CoreIntrinsicId::VmProcessLink(ty)
                | CoreIntrinsicId::VmProcessUnlink(ty)
                | CoreIntrinsicId::VmProcessMonitor(ty)
                | CoreIntrinsicId::VmProcessDemonitor(ty)
                | CoreIntrinsicId::VmProcessAcquireResource(ty)
                | CoreIntrinsicId::VmProcessReleaseResource(ty)
                | CoreIntrinsicId::VmProcessCancel(ty)
                | CoreIntrinsicId::MemoryLayoutOf(ty)
                | CoreIntrinsicId::MemoryShallowSize(ty)
                | CoreIntrinsicId::MemoryRetainedSize(ty)
                | CoreIntrinsicId::ErasedValueIs(ty) => resolve_type(ty),
                CoreIntrinsicId::NativeOperation {
                    parameter_types, ..
                } => parameter_types.iter_mut().for_each(&mut resolve_type),
                CoreIntrinsicId::Primitive(_)
                | CoreIntrinsicId::Runtime(_)
                | CoreIntrinsicId::VmEffectFail => {}
            }
            super::super::dynamic_return::prepare_mailbox_storage(call, |owner, args| {
                prepare_mailbox_record(owner, args, module, imports, aliases);
            });
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            items
                .iter_mut()
                .for_each(|item| resolve_expr(item, module, imports, aliases, expand_recursive));
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            resolve_expr(head, module, imports, aliases, expand_recursive);
            resolve_expr(tail, module, imports, aliases, expand_recursive);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            resolve_expr(expr, module, imports, aliases, expand_recursive);
            for generator in generators {
                resolve_pattern(&mut generator.pattern, module, imports, aliases);
                resolve_expr(
                    &mut generator.source,
                    module,
                    imports,
                    aliases,
                    expand_recursive,
                );
            }
            for guard in guards {
                resolve_expr(guard, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                if expand_recursive {
                    super::super::static_callable::select_argument_storage(binding);
                }
                resolve_pattern(&mut binding.pattern, module, imports, aliases);
                resolve_expr(
                    &mut binding.value,
                    module,
                    imports,
                    aliases,
                    expand_recursive,
                );
            }
            resolve_expr(body, module, imports, aliases, expand_recursive);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                resolve_expr(&mut field.value, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                resolve_expr(&mut field.value, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            resolve_expr(base, module, imports, aliases, expand_recursive);
            for field in fields {
                resolve_expr(&mut field.value, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::ConstructorCall {
            type_args,
            constructor,
            constructor_identity,
            args,
        } => {
            type_args.iter_mut().for_each(&mut resolve_type);
            for arg in args.iter_mut() {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            // The first alias pass runs before application-wide generic
            // specialization. Expanding an inferred generic constructor here
            // erases its declared result and leaves only the literal's narrow
            // field types. Keep the call until specialization can infer its
            // complete result and wrap it in that checked context. The later
            // generated-alias pass then lowers the constructor through the
            // contextual cast without inventing a second managed identity.
            if aliases.defer_inferred_constructors
                && type_args.is_empty()
                && find_alias(identity, module, imports, aliases).is_some_and(
                    |(identity, alias)| {
                        !alias.params.is_empty()
                            && !alias_is_union_variant(&identity, aliases)
                            && alias_constructor_needs_context(&identity, aliases)
                    },
                )
                && transparent_alias_constructor_tag(identity, args.len(), module, imports, aliases)
                    .is_some()
            {
                return;
            }
            if let Some(record) = explicit_struct_constructor(
                identity,
                type_args,
                args,
                module,
                imports,
                aliases,
                expand_recursive,
            ) {
                *expr = record;
                return;
            }
            if let Some((canonical, alias)) = find_alias(identity, module, imports, aliases) {
                if matches!(
                    canonical.as_str(),
                    "std.core.Effect.Mapped" | "std.core.Effect.FlatMap"
                ) {
                    // Retain the canonical checked storage witness even for
                    // these non-generic aliases. Effect callback admission must
                    // not depend on which helper constructed the descriptor.
                    let target_type = resolve(
                        &alias.body,
                        &alias.module,
                        &alias.imports,
                        aliases,
                        &mut HashSet::new(),
                        expand_recursive,
                    );
                    let tag = if canonical == "std.core.Effect.Mapped" {
                        "mapped"
                    } else {
                        "flat_map"
                    };
                    let mut items = vec![CoreExpr::Atom(tag.to_string())];
                    items.append(args);
                    *expr = CoreExpr::Cast {
                        expr: Box::new(CoreExpr::Tuple(items)),
                        target_type,
                    };
                    return;
                }
            }
            if let Some(tag) =
                transparent_alias_constructor_tag(identity, args.len(), module, imports, aliases)
            {
                if expand_recursive {
                    constructors::type_recursive_children(identity, args, module, imports, aliases);
                }
                let target_type = (!type_args.is_empty()).then(|| {
                    resolve(
                        &CoreType::Apply {
                            constructor: identity.to_string(),
                            args: type_args.clone(),
                        },
                        module,
                        imports,
                        aliases,
                        &mut HashSet::new(),
                        expand_recursive,
                    )
                });
                let mut items = Vec::with_capacity(args.len().saturating_add(1));
                items.push(CoreExpr::Atom(tag));
                items.append(args);
                let tuple = CoreExpr::Tuple(items);
                *expr = match target_type {
                    Some(target_type) => CoreExpr::Cast {
                        expr: Box::new(tuple),
                        target_type,
                    },
                    None => tuple,
                };
            }
        }
        CoreExpr::RemoteCall {
            type_args, args, ..
        }
        | CoreExpr::Call {
            type_args, args, ..
        } => {
            for ty in type_args {
                *ty = resolve(
                    ty,
                    module,
                    imports,
                    aliases,
                    &mut HashSet::new(),
                    expand_recursive,
                );
            }
            for arg in args {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::ConstructorChain {
            type_args,
            args,
            record,
            ..
        } => {
            type_args.iter_mut().for_each(&mut resolve_type);
            for arg in args {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
            resolve_expr(record, module, imports, aliases, expand_recursive);
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            resolve_expr(receiver, module, imports, aliases, expand_recursive);
            for arg in args {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::FunctionCall { callee, args } => {
            resolve_expr(callee, module, imports, aliases, expand_recursive);
            for arg in args {
                resolve_expr(arg, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            resolve_expr(base, module, imports, aliases, expand_recursive)
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            for pattern in params {
                resolve_pattern(pattern, module, imports, aliases);
            }
            parameter_types
                .iter_mut()
                .flatten()
                .for_each(&mut resolve_type);
            resolve_expr(body, module, imports, aliases, expand_recursive);
        }
        CoreExpr::Case { scrutinee, clauses } => {
            resolve_expr(scrutinee, module, imports, aliases, expand_recursive);
            for clause in clauses {
                resolve_pattern(&mut clause.pattern, module, imports, aliases);
                if let Some(guard) = &mut clause.guard {
                    resolve_expr(guard, module, imports, aliases, expand_recursive);
                }
                resolve_expr(&mut clause.body, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            resolve_expr(body, module, imports, aliases, expand_recursive);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                resolve_pattern(&mut clause.pattern, module, imports, aliases);
                if let Some(guard) = &mut clause.guard {
                    resolve_expr(guard, module, imports, aliases, expand_recursive);
                }
                resolve_expr(&mut clause.body, module, imports, aliases, expand_recursive);
            }
            if let Some(after) = after_clause {
                resolve_expr(
                    &mut after.trigger,
                    module,
                    imports,
                    aliases,
                    expand_recursive,
                );
                resolve_expr(&mut after.body, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                resolve_expr(
                    &mut clause.condition,
                    module,
                    imports,
                    aliases,
                    expand_recursive,
                );
                resolve_expr(&mut clause.body, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::SqlQuery {
            parameters,
            result_core_type,
            ..
        } => {
            resolve_type(result_core_type);
            for parameter in parameters {
                resolve_expr(parameter, module, imports, aliases, expand_recursive);
            }
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}

/// Only an unambiguous, one-to-one forwarding constructor is invertible.
/// Follow its parameter order even when the literal or the alias lists fields
/// in a different order. Defaults apply to construction, never to patterns.
fn record_pattern_keys(core: &CoreModule, name: &str, body: &CoreType) -> Option<Vec<String>> {
    let CoreType::Map(fields) = body else {
        return None;
    };
    let mut matches = core.constructors.iter().filter(|ctor| ctor.name == name);
    let constructor = matches.next()?;
    if matches.next().is_some()
        || constructor.vararg.is_some()
        || fields.len() != constructor.params.len()
    {
        return None;
    }
    let mut body = constructor.physical_body.as_ref()?;
    if let CoreExpr::Cast { expr, .. } = body {
        body = expr;
    }
    let CoreExpr::Map(values) = body else {
        return None;
    };
    if fields.len() != values.len() {
        return None;
    }
    let mut keys = HashMap::new();
    for field in values {
        let CoreExpr::Var(parameter) = &field.value else {
            return None;
        };
        if !fields
            .iter()
            .any(|ty| ty.key == field.key && ty.operator == ":")
            || keys.insert(parameter, &field.key).is_some()
        {
            return None;
        }
    }
    constructor
        .params
        .iter()
        .map(|param| keys.get(&param.name).map(|key| (*key).clone()))
        .collect()
}

fn resolve_pattern(
    pattern: &mut CorePattern,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) {
    match pattern {
        CorePattern::Constructor {
            name,
            constructor_identity,
            args,
        } => {
            for arg in args.iter_mut() {
                resolve_pattern(arg, module, imports, aliases);
            }
            let identity = constructor_identity.as_deref().unwrap_or(name);
            if let Some(tag) =
                transparent_alias_constructor_tag(identity, args.len(), module, imports, aliases)
            {
                let mut items = Vec::with_capacity(args.len().saturating_add(1));
                items.push(CorePattern::Atom(tag));
                items.append(args);
                *pattern = CorePattern::Tuple(items);
            } else if let Some(keys) = find_alias(identity, module, imports, aliases)
                .and_then(|(_, alias)| alias.record_pattern_keys.as_ref())
                .filter(|keys| keys.len() == args.len())
            {
                *pattern = CorePattern::Map(
                    keys.iter()
                        .cloned()
                        .zip(std::mem::take(args))
                        .map(|(key, value)| crate::terlan_typeck::CoreMapPatternField {
                            key,
                            required: true,
                            value,
                        })
                        .collect(),
                );
            }
        }
        CorePattern::Tuple(items) | CorePattern::List(items) => {
            for item in items {
                resolve_pattern(item, module, imports, aliases);
            }
        }
        CorePattern::Alias { pattern, .. } => {
            resolve_pattern(pattern, module, imports, aliases);
        }
        CorePattern::ListCons { head, tail } => {
            resolve_pattern(head, module, imports, aliases);
            resolve_pattern(tail, module, imports, aliases);
        }
        CorePattern::Map(fields) => {
            for field in fields {
                resolve_pattern(&mut field.value, module, imports, aliases);
            }
        }
        CorePattern::Record { fields, .. } => {
            for field in fields {
                resolve_pattern(&mut field.value, module, imports, aliases);
            }
        }
        CorePattern::Wildcard
        | CorePattern::Var(_)
        | CorePattern::Int(_)
        | CorePattern::Float(_)
        | CorePattern::String(_)
        | CorePattern::StringPattern(_)
        | CorePattern::Atom(_)
        | CorePattern::BinaryLayout { .. } => {}
    }
}
