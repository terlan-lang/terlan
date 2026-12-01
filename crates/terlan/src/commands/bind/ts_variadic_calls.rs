//! Plans direct invocation for checked JavaScript rest signatures.

use super::*;

pub(super) fn project_alias_calls(
    alias: &TsTypeAliasDeclaration,
    module: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
    members: &mut Vec<DomMemberPlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) {
    let receiver = alias_receiver(module, &alias.type_params);
    let plan = |method, skipped| map_method(&alias.name, &receiver, method, false, skipped);
    if let Some(method) = alias_invocation(&alias.ty) {
        if let Some(method) = plan(&method, skipped) {
            members.push(DomMemberPlan::Method(Box::new(method)));
        }
    } else if let Some((method, array)) = guarded_union_call(alias, declarations) {
        if let Some(method) = plan(&method, skipped) {
            members.push(DomMemberPlan::Method(Box::new(method)));
            if let Some(array) = array.and_then(|ty| map_ts_type_to_terlan(ty).terlan_type) {
                let DomMemberPlan::Method(mut narrow) = identity_member(
                    "as_array",
                    format!("std.core.Option[{array}]"),
                    "Returns the original JavaScript array when the value is the array member of the union.",
                ) else {
                    unreachable!("identity is a method");
                };
                narrow.call_kind = TsCallKind::ArrayNarrow;
                narrow.undefined_only = true;
                members.push(DomMemberPlan::Method(narrow));
            }
        }
    } else if let Some(method) = conditional_union_construct(alias, module, declarations) {
        members.push(method);
    } else if let Some(methods) = mixed_union_invocations(&alias.ty, declarations) {
        for method in methods {
            if let Some(method) = map_method(&alias.name, &receiver, &method, false, skipped) {
                members.push(DomMemberPlan::Method(Box::new(method)));
            }
        }
    }
}

fn conditional_union_construct(
    alias: &TsTypeAliasDeclaration,
    module: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMemberPlan> {
    use crate::support::js_binding_registry::{CONSTRUCTOR_ARGUMENTS, CONSTRUCTOR_RESULT};

    let (parameter, bound) = constructor_aliases::constructible_union(alias, declarations)?;
    let DomMemberPlan::Method(mut method) = identity_member(
        "new",
        format!("std.core.Option[{CONSTRUCTOR_RESULT}[{parameter}]]"),
        "Constructs a JavaScript class with arguments accepted by the declared constructor signatures.",
    ) else {
        unreachable!("a constructor is a binding method");
    };
    method.call_kind = TsCallKind::ClassConstruct;
    method.partial = true;
    method.explicit_receiver = Some(format!("{module}[{parameter}]"));
    method.type_params = vec![parameter.clone()];
    method.type_constraints = vec![Some(bound)];
    method.params.push(DomParamPlan {
        js_name: "arguments".into(),
        terlan_name: "arguments".into(),
        terlan_type: format!("{CONSTRUCTOR_ARGUMENTS}[{parameter}]"),
        optional: false,
        rest: true,
        skip_inference: false,
        optional_alternatives: Vec::new(),
    });
    Some(DomMemberPlan::Method(method))
}

fn mixed_union_invocations(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<[TsMethodDeclaration; 2]> {
    let mut arms = InvocationArms::default();
    arms.collect(ty, declarations, &mut BTreeSet::new())?;
    let mut call = arms.call?;
    let mut construct = arms.construct?;
    // A structural record can carry an undeclared function signature. A
    // runtime function test only proves an unrestricted host result for it.
    if arms.structural_record
        && [&call, &construct].into_iter().any(|method| {
            !matches!(&method.return_type, TsTypeRef::Named(name) if name == "std.js.Unknown")
                || !matches!(method.params.as_slice(), [parameter] if parameter.rest)
        })
    {
        return None;
    }
    call.call_kind = TsCallKind::NonconstructibleCall;
    call.doc = Some("Calls a function that cannot be used as a JavaScript constructor.".into());
    call.partial = true;
    construct.call_kind = TsCallKind::ClassConstruct;
    construct.doc = Some("Constructs the instance when the value is a JavaScript class.".into());
    construct.partial = true;
    Some([call, construct])
}

#[derive(Default)]
struct InvocationArms {
    call: Option<TsMethodDeclaration>,
    construct: Option<TsMethodDeclaration>,
    structural_record: bool,
}

impl InvocationArms {
    fn collect(
        &mut self,
        ty: &TsTypeRef,
        declarations: &BTreeMap<String, &TsDeclaration>,
        active: &mut BTreeSet<String>,
    ) -> Option<()> {
        if let TsTypeRef::Union(arms) = ty {
            return arms
                .iter()
                .try_for_each(|arm| self.collect(arm, declarations, active));
        }
        if let Some(method) = alias_invocation(ty) {
            let slot = if method.call_kind == TsCallKind::Construct {
                &mut self.construct
            } else {
                &mut self.call
            };
            if slot.as_ref().is_some_and(|previous| previous != &method) {
                return None;
            }
            *slot = Some(method);
            return Some(());
        }
        if matches!(
            ty,
            TsTypeRef::Primitive(_) | TsTypeRef::Never | TsTypeRef::Null | TsTypeRef::Undefined
        ) || array_arm(ty, declarations, &mut BTreeSet::new())
        {
            return Some(());
        }
        if matches!(
            ty,
            TsTypeRef::Record(_) | TsTypeRef::ProjectedRecord(_) | TsTypeRef::HostRecord(_)
        ) {
            self.structural_record = true;
            return Some(());
        }
        let (name, args) = match ty {
            TsTypeRef::Named(name) => (name, &[][..]),
            TsTypeRef::Generic { name, args } => (name, args.as_slice()),
            _ => return None,
        };
        let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
            return None;
        };
        if alias.imported || alias.type_params.len() != args.len() || !active.insert(name.clone()) {
            return None;
        }
        let mut body = alias.ty.clone();
        super::super::ts_parser_adapter::specialize_type_arguments(
            &mut body,
            &alias.type_params,
            args,
        );
        let result = self.collect(&body, declarations, active);
        active.remove(name);
        result
    }
}

/// A variadic callable in a union is directly invocable when each other arm
/// has a JavaScript representation known to be a nonfunction.
fn guarded_union_call<'a>(
    alias: &'a TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(TsMethodDeclaration, Option<&'a TsTypeRef>)> {
    let TsTypeRef::Union(arms) = &alias.ty else {
        return None;
    };
    if alias.type_constraints.iter().any(Option::is_some)
        || !record_variants::recursive_unions::is_raw_generic_value(
            &alias.ty,
            declarations,
            &alias.type_params,
        )
    {
        return None;
    }
    let mut callable = None;
    let mut arrays = Vec::new();
    for arm in arms {
        if let Some(method) =
            alias_invocation(arm).filter(|method| method.call_kind == TsCallKind::Call)
        {
            if callable.replace(method).is_some() {
                return None;
            }
        } else if array_arm(arm, declarations, &mut BTreeSet::new()) {
            arrays.push(arm);
        } else if !matches!(arm, TsTypeRef::Primitive(kind) if *kind != TsPrimitiveType::Void) {
            return None;
        }
    }
    if arrays.is_empty() {
        return None;
    }
    let mut method = callable?;
    method.call_kind = TsCallKind::GuardedCall;
    method.doc = Some("Invokes the value when it is the callable member of the union.".into());
    let array = match arrays.as_slice() {
        [array] => Some(*array),
        _ => None,
    };
    Some((method, array))
}

pub(super) fn array_arm(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    active: &mut BTreeSet<String>,
) -> bool {
    let (name, args) = match ty {
        TsTypeRef::Array(_)
        | TsTypeRef::ReadonlyArray(_)
        | TsTypeRef::Tuple(_)
        | TsTypeRef::ReadonlyTuple(_) => return true,
        TsTypeRef::Named(name) => (name, &[][..]),
        TsTypeRef::Generic { name, args } => (name, args.as_slice()),
        _ => return false,
    };
    if matches!(name.as_str(), "std.js.Array" | "std.js.ReadonlyArray") && args.len() == 1 {
        return true;
    }
    let Some(TsDeclaration::TypeAlias(alias)) = declarations.get(name) else {
        return false;
    };
    if alias.imported || alias.type_params.len() != args.len() || !active.insert(name.clone()) {
        return false;
    }
    let mut body = alias.ty.clone();
    super::super::ts_parser_adapter::specialize_type_arguments(&mut body, &alias.type_params, args);
    array_arm(&body, declarations, active)
}

/// A projected variadic signature retains its call or construct operation.
fn alias_invocation(ty: &TsTypeRef) -> Option<TsMethodDeclaration> {
    let TsTypeRef::Generic { name, args } = ty else {
        return None;
    };
    let (call_kind, domain, result) = match (name.as_str(), args.as_slice()) {
        ("std.js.Callable.VariadicCallable", [domain]) => (
            TsCallKind::Call,
            domain,
            TsTypeRef::Named("std.js.Unknown".into()),
        ),
        ("std.js.Callable.VariadicFunction", [domain, result]) => {
            (TsCallKind::Call, domain, result.clone())
        }
        ("std.js.Callable.VariadicConstructor", [domain]) => (
            TsCallKind::Construct,
            domain,
            TsTypeRef::Named("std.js.Unknown".into()),
        ),
        ("std.js.Callable.VariadicConstructorOf", [domain, result]) => {
            (TsCallKind::Construct, domain, result.clone())
        }
        _ => return None,
    };
    let TsTypeRef::Named(domain) = domain else {
        return None;
    };
    let params = match domain.as_str() {
        "std.js.Callable.AnyArguments" | "std.js.Callable.UnknownArguments" => {
            vec![TsParameterDeclaration {
                name: "arguments".into(),
                optional: false,
                rest: true,
                ty: TsTypeRef::Array(Box::new(TsTypeRef::Any)),
            }]
        }
        "std.js.Callable.NeverArguments" => Vec::new(),
        _ => return None,
    };
    Some(TsMethodDeclaration {
        name: if call_kind == TsCallKind::Construct {
            "construct_signature"
        } else {
            "call_signature"
        }
        .into(),
        call_kind,
        explicit_this: false,
        const_type_params: Vec::new(),
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        partial: false,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        type_defaults: Vec::new(),
        doc: None,
        optional: false,
        params,
        return_type: result,
    })
}

pub(super) fn alias_receiver(module: &str, parameters: &[String]) -> TsTypeRef {
    if parameters.is_empty() {
        TsTypeRef::Named(module.into())
    } else {
        TsTypeRef::Generic {
            name: module.into(),
            args: parameters.iter().cloned().map(TsTypeRef::Named).collect(),
        }
    }
}

/// Any and unknown rest domains accept all values in a native argument array.
/// A method type parameter preserves that input without widening its result.
pub(super) fn project_open_arguments(
    method: &TsMethodDeclaration,
    receiver: &TsTypeRef,
) -> Option<TsMethodDeclaration> {
    let rest = method.params.last()?;
    let TsTypeRef::Array(element) = &rest.ty else {
        return None;
    };
    let open_domain = match element.as_ref() {
        TsTypeRef::Any | TsTypeRef::Unknown => true,
        TsTypeRef::Named(name) => name == "std.js.Unknown",
        _ => false,
    };
    if !matches!(
        method.call_kind,
        TsCallKind::Call
            | TsCallKind::GuardedCall
            | TsCallKind::Construct
            | TsCallKind::NonconstructibleCall
            | TsCallKind::ClassConstruct
    ) || !rest.rest
        || !open_domain
    {
        return None;
    }

    let mut method = method.clone();
    let mut reserved = method.type_params.iter().cloned().collect();
    for mut ty in std::iter::once(receiver.clone())
        .chain(method.params.iter().map(|param| param.ty.clone()))
        .chain(method.type_constraints.iter().flatten().cloned())
        .chain(std::iter::once(method.return_type.clone()))
    {
        collect_names(&mut ty, &mut reserved);
    }
    let name = record_narrowing::fresh_name("RestValue", |name| !reserved.contains(name));
    method.params.last_mut()?.ty = TsTypeRef::Array(Box::new(TsTypeRef::Named(name.clone())));
    method.type_params.push(name);
    method.type_constraints.push(None);
    Some(method)
}

fn collect_names(ty: &mut TsTypeRef, names: &mut BTreeSet<String>) {
    if let TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } = ty {
        names.insert(name.clone());
    }
    ty.for_each_child_mut(|child| collect_names(child, names));
}
