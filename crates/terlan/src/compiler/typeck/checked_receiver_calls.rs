//! Carries checked receiver targets and argument projections into Core lowering.

use super::observation_guard::ObservationGuard;
use super::types::ArraySize;
use super::*;
use crate::support::js_binding_registry::FixedKeyOperation;

#[derive(Eq, Hash, PartialEq)]
struct CallSite {
    start: usize,
    end: usize,
    method: String,
    arity: usize,
    qualifier: Option<String>,
    receiver_syntax: bool,
}

impl CallSite {
    fn new(expr: &SyntaxExprOutput) -> Option<Self> {
        let callee = expr.children.first()?;
        if expr.kind == SyntaxExprKind::Cast && expr.span.start < expr.span.end {
            return Some(Self {
                start: expr.span.start,
                end: expr.span.end,
                method: "convert".to_owned(),
                arity: 0,
                qualifier: expr.text.clone(),
                receiver_syntax: true,
            });
        }
        let receiver_syntax = expr.remote.is_none() && callee.kind == SyntaxExprKind::FieldAccess;
        if expr.kind != SyntaxExprKind::Call
            || expr.span.start >= expr.span.end
            || (!receiver_syntax
                && !matches!(callee.kind, SyntaxExprKind::Atom | SyntaxExprKind::Var))
        {
            return None;
        }
        Some(Self {
            start: expr.span.start,
            end: expr.span.end,
            method: callee.text.clone()?,
            arity: expr.children.len() - 1,
            qualifier: expr.remote.clone(),
            receiver_syntax,
        })
    }
}

#[derive(Eq, Hash, PartialEq)]
struct MemberSite {
    start: usize,
    end: usize,
    alias: Option<String>,
    member: String,
}

impl MemberSite {
    fn new(expr: &SyntaxExprOutput) -> Option<Self> {
        if expr.span.start >= expr.span.end {
            return None;
        }
        Some(Self {
            start: expr.span.start,
            end: expr.span.end,
            alias: match expr.kind {
                SyntaxExprKind::FieldAccess => Some(expr.children.first()?.text.clone()?),
                SyntaxExprKind::Var => None,
                _ => return None,
            },
            member: expr.text.clone()?,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct FunctionValue {
    pub(super) module: String,
    pub(super) function: String,
    pub(super) arity: usize,
}

impl FunctionValue {
    /// Module-qualified calls must have identical call sites during
    /// checking and lowering, including calls written with lowercase aliases.
    pub(super) fn qualify_call(&self, call: &mut SyntaxExprOutput) {
        let callee = &mut call.children[0];
        callee.kind = SyntaxExprKind::Var;
        callee.children.clear();
        callee.text = Some(self.function.clone());
        call.remote = Some(self.module.clone());
    }
}

/// Keep the provider, original spelling and arity selected by the callback
/// contract. Disagreeing speculative checks cannot justify a rewrite.
pub(super) fn record_function_value(expr: &SyntaxExprOutput, value: FunctionValue) {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let (Some(calls), Some(site)) = (active.as_mut(), MemberSite::new(expr)) else {
            return;
        };
        calls
            .function_values
            .entry(site)
            .and_modify(|previous| {
                if previous.as_ref() != Some(&value) {
                    *previous = None;
                }
            })
            .or_insert(Some(value));
    });
}

pub(super) fn function_value(expr: &SyntaxExprOutput) -> Option<FunctionValue> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()?
            .function_values
            .get(&MemberSite::new(expr)?)?
            .clone()
    })
}

pub(super) fn has_function_values() -> bool {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|calls| !calls.function_values.is_empty())
    })
}

pub(super) mod inline_html;

pub(super) mod lambda;

#[derive(Eq, Hash, PartialEq)]
enum ResultSite {
    Control(usize, usize, std::mem::Discriminant<SyntaxExprKind>),
    Bound(usize, usize, String, String),
    Lambda(usize, usize, usize),
    Lift(usize, usize),
    Iterator(usize, usize),
    Primitive(usize, usize, CorePrimitiveIntrinsic),
    Representation(usize, usize, String),
}

#[derive(Default)]
pub(crate) struct ReceiverCalls {
    html: inline_html::Blocks,
    sites: HashMap<CallSite, Option<CapturedReceiverCall>>,
    builtin_indices: HashMap<(usize, usize), bool>,
    results: HashMap<ResultSite, Option<CoreType>>,
    pending_results: Vec<(ResultSite, Type)>,
    function_values: HashMap<MemberSite, Option<FunctionValue>>,
    trait_providers: HashMap<CallSite, Option<String>>,
    host_arrays: HashMap<CallSite, Vec<(SyntaxExprOutput, Option<HostArrayArguments>)>>,
    lowered_host_arrays: Vec<HostArrayArgument>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct HostArrayArgument {
    pub(super) conversion: Option<HostArrayConversion>,
    pub(super) option_layers: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum HostArrayConversion {
    FromList {
        input: CoreType,
        output: CoreType,
    },
    TuplePack {
        operation: String,
        parameters: Vec<CoreType>,
        output: CoreType,
    },
}

pub(super) type HostArrayArguments = Vec<(usize, HostArrayArgument)>;

pub(super) fn record_host_array_arguments(expr: &SyntaxExprOutput, arguments: HostArrayArguments) {
    if arguments.is_empty() {
        return;
    }
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let (Some(calls), Some(site)) = (active.as_mut(), CallSite::new(expr)) else {
            return;
        };
        let entries = calls.host_arrays.entry(site).or_default();
        if let Some((_, previous)) = entries.iter_mut().find(|(source, _)| source == expr) {
            if previous.as_ref() != Some(&arguments) {
                *previous = None;
            }
        } else {
            entries.push((expr.clone(), Some(arguments)));
        }
    });
}

pub(super) fn host_array_arguments(expr: &SyntaxExprOutput) -> Option<HostArrayArguments> {
    ACTIVE.with(|active| {
        let active = active.borrow();
        let calls = active.as_ref()?;
        if calls.host_arrays.is_empty() {
            return None;
        }
        let entries = calls.host_arrays.get(&CallSite::new(expr)?)?;
        entries.iter().find(|(source, _)| source == expr)?.1.clone()
    })
}

pub(super) fn has_host_array_arguments() -> bool {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .is_some_and(|calls| !calls.host_arrays.is_empty())
    })
}

pub(super) fn insert_lowered_host_array(argument: HostArrayArgument) -> Option<usize> {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let calls = active.as_mut()?;
        let index = calls.lowered_host_arrays.len();
        calls.lowered_host_arrays.push(argument);
        Some(index)
    })
}

pub(super) fn lowered_host_array(index: usize) -> Option<HostArrayArgument> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()?
            .lowered_host_arrays
            .get(index)
            .cloned()
    })
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum CapturedReceiverCall {
    CallableField,
    Adapter(ReceiverCall),
    Overload(ReceiverCall, Vec<usize>),
    Mutable(ReceiverCall, Vec<usize>, Option<CorePrimitiveIntrinsic>),
    Primitive(ReceiverCall, Vec<usize>, CorePrimitiveIntrinsic),
    Indexed(CoreIntrinsicCall),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReceiverCall {
    pub(super) module: String,
    pub(super) function: String,
    pub(super) fixed_keys: Option<&'static FixedKeyOperation>,
    pub(super) type_arguments: Vec<CoreType>,
    /// Only omitted slots preceding an explicit argument. The provider's
    /// shortened arity continues to own any omitted trailing defaults.
    pub(super) defaults: Vec<(usize, std::sync::Arc<SyntaxExprOutput>)>,
    pub(super) argument_casts: Vec<(usize, CoreType)>,
    pub(super) bound_result: Option<Box<str>>,
    pub(super) callback_parameters: Vec<(usize, Vec<Option<CoreType>>)>,
}

/// Compiler-only dispatch evidence consumed before monomorphization. The
/// provider and arity do not distinguish a receiver from a free overload.
pub(crate) const RECEIVER_TYPE_EVIDENCE: &str = "$terlan.receiver.evidence";

impl ReceiverCall {
    pub(super) fn retain_overloaded_receiver(
        &mut self,
        ctx: &super::expression::ExprInferContext<'_>,
        arity: usize,
        receiver: &Type,
    ) {
        let key = (self.function.clone(), arity + self.defaults.len());
        let overloaded = if self.module == ctx.current_module {
            // The local signature table only contains free functions.
            ctx.signatures.contains_key(&key)
        } else {
            ctx.interface_map
                .get(&self.module)
                .and_then(|provider| provider.function_overloads.get(&key))
                .is_some_and(|group| group.iter().any(|signature| !signature.receiver_method))
        };
        if overloaded {
            if let Some(ty) = checked_type(receiver, ctx.current_type_parameters) {
                self.type_arguments.insert(
                    0,
                    CoreType::Apply {
                        constructor: RECEIVER_TYPE_EVIDENCE.to_owned(),
                        args: vec![ty],
                    },
                );
            }
        }
    }

    pub(super) fn new(
        module: &str,
        function: &str,
        fixed_keys: Option<&'static FixedKeyOperation>,
        type_arguments: Vec<CoreType>,
        arguments: impl Iterator<Item = (usize, Type)>,
    ) -> Self {
        let callback_parameters = arguments
            .filter_map(|(index, ty)| {
                let (Type::Function { params, .. } | Type::Callable { params, .. }) = ty else {
                    return None;
                };
                let parameters = params.iter().map(checked_parameter_type).collect();
                Some((index, parameters))
            })
            .collect();
        Self {
            module: module.into(),
            function: function.into(),
            fixed_keys,
            type_arguments,
            defaults: Vec::new(),
            argument_casts: Vec::new(),
            callback_parameters,
            bound_result: None,
        }
    }
}

thread_local! {
    static IMPORTS: RefCell<Option<std::collections::BTreeSet<String>>> = const { RefCell::new(None) };
    static ACTIVE: RefCell<Option<ReceiverCalls>> = const { RefCell::new(None) };
}

/// Observe dispatch for lint without retaining lowering plans in ordinary checks.
pub(crate) fn used_receiver_imports(action: impl FnOnce()) -> std::collections::BTreeSet<String> {
    let previous = IMPORTS.with(|slot| slot.replace(Some(Default::default())));
    let _restore = ObservationGuard::new(move || {
        IMPORTS.with(|slot| slot.replace(previous));
    });
    action();
    IMPORTS.with(|slot| slot.take().unwrap_or_default())
}

pub(super) fn used_provider(module: &str) {
    IMPORTS.with(|slot| {
        if let Some(providers) = slot.borrow_mut().as_mut() {
            if !providers.contains(module) {
                providers.insert(module.to_owned());
            }
        }
    });
}

/// Effect inference can visit a branch before its patterns bind the receiver.
/// Those provisional calls must not become lowering plans or import uses.
pub(super) fn suspend_capture() -> Option<ObservationGuard> {
    let calls = ACTIVE.with(RefCell::take);
    let imports = IMPORTS.with(RefCell::take);
    if calls.is_none() && imports.is_none() {
        return None;
    }
    Some(ObservationGuard::new(move || {
        ACTIVE.with(|slot| slot.replace(calls));
        IMPORTS.with(|slot| slot.replace(imports));
    }))
}

fn activate(calls: ReceiverCalls) -> ObservationGuard {
    let previous = ACTIVE.with(|active| active.replace(Some(calls)));
    ObservationGuard::new(move || {
        ACTIVE.with(|active| active.replace(previous));
    })
}

pub(crate) fn capture<T>(action: impl FnOnce() -> T) -> (T, ReceiverCalls) {
    let _restore = activate(ReceiverCalls::default());
    let result = action();
    let calls = ACTIVE.with(|active| active.take().unwrap_or_default());
    (result, calls)
}

impl ReceiverCalls {
    pub(crate) fn lower<T>(self, action: impl FnOnce() -> T) -> T {
        let _restore = activate(self);
        action()
    }
}

/// Imported names can change during lowering. Key checked results by the
/// selected primitive and source range so aliases and receivers agree.
pub(super) fn record_result(
    expr: &SyntaxExprOutput,
    result: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) {
    ACTIVE.with_borrow_mut(|active| {
        let Some(calls) = active else { return };
        let Some(site) = CallSite::new(expr) else {
            return;
        };
        let id = if site.receiver_syntax {
            let Some(Some(CapturedReceiverCall::Primitive(_, _, id))) = calls.sites.get(&site)
            else {
                return;
            };
            id.clone()
        } else {
            let (module, function) = if let Some(module) = &site.qualifier {
                (
                    ctx.module_aliases.get(module).unwrap_or(module),
                    &site.method,
                )
            } else if let Some([import]) = ctx.function_imports.for_call(&site.method, site.arity) {
                (&import.module, &import.function)
            } else {
                return;
            };
            let Some(id) = super::core_intrinsic_lowering::core_primitive_intrinsic(
                module, function, site.arity,
            ) else {
                return;
            };
            id
        };
        let site = ResultSite::Primitive(site.start, site.end, id);
        calls.capture_result(site, apply_subst(result, subst), ctx);
    });
}

/// A bound selects a signature before it selects a concrete provider.
/// Preserve the checked result through the passes that consume the call
/// before generic specialization can resolve the implementation.
pub(super) fn record_bound_result(
    expr: &SyntaxExprOutput,
    owner: &str,
    method: &str,
    ty: Type,
    ctx: &ExprInferContext<'_>,
) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(calls) = active {
            calls.capture_result(
                ResultSite::Bound(expr.span.start, expr.span.end, owner.into(), method.into()),
                ty,
                ctx,
            );
        }
    });
}

pub(super) fn bound_result(expr: &SyntaxExprOutput, call: &ReceiverCall) -> Option<CoreType> {
    let declared = call.bound_result.as_deref()?;
    let checked = ACTIVE.with_borrow(|active| {
        active
            .as_ref()?
            .results
            .get(&ResultSite::Bound(
                expr.span.start,
                expr.span.end,
                call.module.clone(),
                call.function.clone(),
            ))?
            .clone()
    })?;
    if !checked.any_type(|ty| matches!(ty, CoreType::Binary)) {
        return Some(checked);
    }
    checked.with_declared_text_layout(&core_type_from_text(declared)?)
}

/// A representation call is resolved only inside its owner. Keep its full
/// application until dispatch and specialization have selected their targets.
pub(super) fn record_representation(
    span: Span,
    name: &str,
    result: Type,
    ctx: &ExprInferContext<'_>,
) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(calls) = active {
            let site = ResultSite::Representation(span.start, span.end, name.to_owned());
            calls.capture_result(site, result, ctx);
        }
    });
}

pub(super) fn representation(span: Span, name: &str) -> Option<CoreType> {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()?
            .results
            .get(&ResultSite::Representation(
                span.start,
                span.end,
                name.to_owned(),
            ))?
            .clone()
    })
}

/// Sibling controls may inherit the same enclosing clause range. The
/// parser gives each explicit result arm its own source range, including
/// catch-only `try` and the fallback of a refutable binding.
fn control_site(expr: &SyntaxExprOutput) -> Option<ResultSite> {
    let arm = expr
        .clauses
        .first()
        .or_else(|| expr.catch_clauses.first())?;
    let span = &arm.body.span;
    (span.start < span.end)
        .then(|| ResultSite::Control(span.start, span.end, std::mem::discriminant(&expr.kind)))
}

/// Scope the join like checked calls, excluding speculative effect checks.
pub(super) fn record_control(expr: &SyntaxExprOutput, result: Option<CoreType>) {
    ACTIVE.with_borrow_mut(|active| {
        if let (Some(calls), Some(site)) = (active, control_site(expr)) {
            calls.merge_result(site, result);
        }
    });
}

pub(super) fn control_result(expr: &SyntaxExprOutput) -> Option<CoreType> {
    ACTIVE.with_borrow(|active| active.as_ref()?.results.get(&control_site(expr)?)?.clone())
}

impl ReceiverCalls {
    fn capture_result(&mut self, site: ResultSite, ty: Type, ctx: &ExprInferContext<'_>) {
        let checked = checked_type(&ty, ctx.current_type_parameters);
        if checked.is_none() && max_type_var(&ty).is_some() {
            self.pending_results.push((site, ty));
        } else {
            self.merge_result(site, checked);
        }
    }

    fn merge_result(&mut self, site: ResultSite, checked: Option<CoreType>) {
        self.results
            .entry(site)
            .and_modify(|previous| {
                // Conflicting speculative checks do not prove a result.
                if *previous != checked {
                    *previous = None;
                }
            })
            .or_insert(checked);
    }
}

/// A clause's return annotation can solve variables after the call has been
/// visited. Resolve these before another clause reuses the inference IDs.
pub(super) struct ResultScope(Option<usize>);

pub(super) fn result_scope() -> ResultScope {
    ResultScope(ACTIVE.with_borrow(|slot| slot.as_ref().map(|calls| calls.pending_results.len())))
}

impl ResultScope {
    pub(super) fn finish(
        mut self,
        subst: &HashMap<TypeVarId, Type>,
        parameters: &HashMap<TypeVarId, &str>,
    ) {
        let Some(start) = self.0.take() else { return };
        ACTIVE.with_borrow_mut(|slot| {
            let Some(calls) = slot else { return };
            if calls.pending_results.len() == start {
                return;
            }
            // Unifying the declared result with a fresh constructor may
            // redirect a declaration binder to a fresh inference variable.
            // Retain its source name at the resolved endpoint.
            let mut resolved = HashMap::new();
            for (&id, &name) in parameters {
                if let Type::Var(key) = apply_subst(&Type::Var(id), subst) {
                    resolved.insert(key, name);
                }
            }
            while calls.pending_results.len() > start {
                let (site, ty) = calls.pending_results.pop().unwrap();
                calls.merge_result(site, checked_type(&apply_subst(&ty, subst), &resolved));
            }
        });
    }
}

impl Drop for ResultScope {
    fn drop(&mut self) {
        if let Some(start) = self.0 {
            ACTIVE.with_borrow_mut(|slot| {
                if let Some(calls) = slot {
                    calls.pending_results.truncate(start);
                }
            });
        }
    }
}

pub(super) fn result(span: Span, id: &CorePrimitiveIntrinsic) -> Option<CoreType> {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()?
            .results
            .get(&ResultSite::Primitive(span.start, span.end, id.clone()))?
            .clone()
    })
}

pub(super) fn record(expr: &SyntaxExprOutput, call: Option<ReceiverCall>) {
    if expr.arg_names.iter().any(Option::is_some)
        || (!expr.type_args.is_empty()
            && expr.remote.is_none()
            && expr
                .children
                .first()
                .is_some_and(|callee| callee.kind == SyntaxExprKind::FieldAccess))
    {
        return;
    }
    record_capture(expr, call.map(CapturedReceiverCall::Adapter));
}

pub(super) fn record_overload(expr: &SyntaxExprOutput, call: Option<(ReceiverCall, Vec<usize>)>) {
    record_capture(
        expr,
        call.map(|(call, order)| CapturedReceiverCall::Overload(call, order)),
    );
}

/// Resolve canonical names once, including aliased and ordinary receiver calls.
/// Mutators need lexical writeback even when the operation is a primitive.
pub(super) fn record_resolved(
    expr: &SyntaxExprOutput,
    (call, order): (ReceiverCall, Vec<usize>),
    mutable: bool,
) {
    let intrinsic = super::core_intrinsic_lowering::core_primitive_intrinsic(
        &call.module,
        &call.function,
        expr.arity
            + call.defaults.len()
            + usize::from(
                expr.remote.is_none()
                    && expr
                        .children
                        .first()
                        .is_some_and(|callee| callee.kind == SyntaxExprKind::FieldAccess),
            ),
    );
    let target = if mutable
        && intrinsic
            .as_ref()
            .is_none_or(CorePrimitiveIntrinsic::requires_receiver_writeback)
    {
        CapturedReceiverCall::Mutable(call, order, intrinsic)
    } else if let Some(id) = intrinsic {
        CapturedReceiverCall::Primitive(call, order, id)
    } else {
        CapturedReceiverCall::Overload(call, order)
    };
    record_capture(expr, Some(target));
}

/// Records the exact executable module selected for a trait receiver call.
pub(super) fn record_trait_provider(expr: &SyntaxExprOutput, provider_module: &str) {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let (Some(calls), Some(site)) = (active.as_mut(), CallSite::new(expr)) else {
            return;
        };
        let provider = Some(provider_module.to_string());
        calls
            .trait_providers
            .entry(site)
            .and_modify(|previous| {
                if *previous != provider {
                    *previous = None;
                }
            })
            .or_insert(provider);
    });
}

/// Returns only providers selected consistently for checked trait calls.
pub(super) fn selected_trait_provider_modules() -> Vec<String> {
    ACTIVE.with(|active| {
        let mut providers = active
            .borrow()
            .as_ref()
            .into_iter()
            .flat_map(|calls| calls.trait_providers.values())
            .filter_map(Clone::clone)
            .collect::<Vec<_>>();
        providers.sort();
        providers.dedup();
        providers
    })
}

/// A checked sequence or tuple projection cannot be redirected to a trait
/// implementation while a closure parameter still awaits specialization.
pub(super) fn record_index_dispatch(expr: &SyntaxExprOutput, builtin: bool) {
    if expr.span.start >= expr.span.end {
        return;
    }
    ACTIVE.with_borrow_mut(|active| {
        if let Some(calls) = active {
            calls
                .builtin_indices
                .entry((expr.span.start, expr.span.end))
                // Speculative checks must agree before bypassing trait dispatch.
                .and_modify(|previous| *previous &= builtin)
                .or_insert(builtin);
        }
    });
}

pub(super) fn builtin_index(expr: &SyntaxExprOutput) -> bool {
    ACTIVE.with_borrow(|active| {
        active.as_ref().is_some_and(|calls| {
            calls.builtin_indices.get(&(expr.span.start, expr.span.end)) == Some(&true)
        })
    })
}

/// Preserve the selected GuardResult container across syntax rewrites.
/// Guard expressions need not be named calls, and their names do not
/// identify a unique provider or overload.
pub(super) fn record_lift(expr: &SyntaxExprOutput, container: Type, ctx: &ExprInferContext<'_>) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(calls) = active {
            calls.capture_result(
                ResultSite::Lift(expr.span.start, expr.span.end),
                container,
                ctx,
            );
        }
    });
}

pub(super) fn comprehension_lift(expr: &SyntaxExprOutput) -> Option<String> {
    ACTIVE.with_borrow(|active| {
        match active
            .as_ref()?
            .results
            .get(&ResultSite::Lift(expr.span.start, expr.span.end))?
            .as_ref()?
        {
            CoreType::Named(name) => Some(name.clone()),
            _ => None,
        }
    })
}

/// Retain the checked payload of an implicit Iterable.iterator call.
pub(super) fn record_iterator(source: &SyntaxExprOutput, item: Type, ctx: &ExprInferContext<'_>) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(calls) = active {
            calls.capture_result(
                ResultSite::Iterator(source.span.start, source.span.end),
                item,
                ctx,
            );
        }
    });
}

pub(super) fn generator_source(source: &SyntaxExprOutput, value: CoreExpr) -> CoreExpr {
    let item = ACTIVE.with_borrow(|active| {
        active
            .as_ref()?
            .results
            .get(&ResultSite::Iterator(source.span.start, source.span.end))?
            .clone()
    });
    let Some(item) = item else { return value };
    CoreExpr::Cast {
        expr: Box::new(CoreExpr::RemoteCall {
            module: bound_trait_dispatch_owner("std.collections.Iterable"),
            function: "iterator".into(),
            type_args: Vec::new(),
            args: vec![value],
        }),
        target_type: CoreType::Apply {
            constructor: "std.collections.Iterator.Iterator".into(),
            args: vec![item],
        },
    }
}

pub(super) fn record_indexed(
    expr: &SyntaxExprOutput,
    operation: String,
    receiver: &Type,
    result: &Type,
    type_parameters: &HashMap<TypeVarId, &str>,
) -> bool {
    if expr.arg_names.iter().any(Option::is_some) {
        return false;
    }
    let call = checked_type(receiver, type_parameters)
        .zip(checked_type(result, type_parameters))
        .map(|(receiver, return_type)| {
            CapturedReceiverCall::Indexed(CoreIntrinsicCall {
                id: CoreIntrinsicId::NativeOperation {
                    operation,
                    parameter_types: vec![receiver, CoreType::String],
                },
                args: Vec::new(),
                return_type,
                effects: CoreEffectSet {
                    effects: vec!["js-host".into()],
                },
                span: expr.span.into(),
            })
        });
    let checked = call.is_some();
    record_capture(expr, call);
    checked
}

pub(super) fn record_callable_field(expr: &SyntaxExprOutput) {
    record_capture(expr, Some(CapturedReceiverCall::CallableField));
}

fn record_capture(expr: &SyntaxExprOutput, call: Option<CapturedReceiverCall>) {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let (Some(calls), Some(site)) = (active.as_mut(), CallSite::new(expr)) else {
            return;
        };
        calls
            .sites
            .entry(site)
            .and_modify(|previous| {
                // Macro expansion and speculative inference can revisit a span.
                if *previous != call {
                    *previous = None;
                }
            })
            .or_insert(call);
    });
}

pub(super) fn selected(expr: &SyntaxExprOutput) -> Option<CapturedReceiverCall> {
    ACTIVE.with(|active| {
        let active = active.borrow();
        let call = active
            .as_ref()?
            .sites
            .get(&CallSite::new(expr)?)?
            .as_ref()?;
        match call {
            CapturedReceiverCall::CallableField
            | CapturedReceiverCall::Indexed(_)
            | CapturedReceiverCall::Overload(_, _)
            | CapturedReceiverCall::Mutable(..)
            | CapturedReceiverCall::Primitive(..) => Some(call.clone()),
            CapturedReceiverCall::Adapter(adapter) => adapter
                .fixed_keys
                .is_none_or(|operation| {
                    operation.agrees_with_source_literals(expr.children.iter().skip(1).map(
                        |argument| {
                            (argument.kind == SyntaxExprKind::Binary)
                                .then_some(argument.text.as_deref())
                                .flatten()
                        },
                    ))
                })
                .then(|| call.clone()),
        }
    })
}

pub(super) fn has_checked_direct_call(expr: &SyntaxExprOutput) -> bool {
    ACTIVE.with(|active| {
        let active = active.borrow();
        let Some((calls, site)) = active.as_ref().zip(CallSite::new(expr)) else {
            return false;
        };
        !site.receiver_syntax
            && matches!(
                calls.sites.get(&site),
                Some(Some(
                    CapturedReceiverCall::Indexed(_)
                        | CapturedReceiverCall::Overload(..)
                        | CapturedReceiverCall::Primitive(..)
                ))
            )
    })
}

pub(super) fn checked_parameter_type(ty: &Type) -> Option<CoreType> {
    checked_type(ty, &HashMap::new())
}

pub(super) fn checked_type(
    ty: &Type,
    type_parameters: &HashMap<TypeVarId, &str>,
) -> Option<CoreType> {
    let items = |types: &[Type]| {
        types
            .iter()
            .map(|ty| checked_type(ty, type_parameters))
            .collect::<Option<Vec<_>>>()
    };
    Some(match ty {
        Type::Var(id) => CoreType::Named(normalize_type_param_name(type_parameters.get(id)?)),
        Type::Placeholder | Type::Apply { .. } | Type::Existential { .. } => {
            return None;
        }
        Type::Array {
            size: ArraySize::Param(_),
            ..
        } => return None,
        Type::LiteralInt(value) => CoreType::IntLiteral(*value),
        Type::LiteralAtom(atom) => CoreType::AtomLiteral(atom.clone()),
        Type::Named { module, name, args } => {
            let name = module.as_ref().map_or_else(
                || name.clone(),
                |module| crate::terlan_hir::public_type_path(module, name),
            );
            if args.is_empty() {
                CoreType::Named(name)
            } else {
                CoreType::Apply {
                    constructor: name,
                    args: items(args)?,
                }
            }
        }
        Type::Array {
            size: ArraySize::Known(size),
            elem,
        } => CoreType::Apply {
            constructor: "Array".into(),
            args: vec![
                CoreType::Named(size.to_string()),
                checked_type(elem, type_parameters)?,
            ],
        },
        Type::List(item) => CoreType::List(Box::new(checked_type(item, type_parameters)?)),
        Type::Tuple(tuple) => CoreType::Tuple(
            items(tuple)?
                .into_iter()
                .map(CoreTupleTypeElem::Type)
                .collect(),
        ),
        Type::Union(arms) => CoreType::Union(items(arms)?),
        Type::Map(fields) => CoreType::Map(
            fields
                .iter()
                .map(|field| {
                    Some(CoreMapTypeField {
                        key: field.key.clone(),
                        operator: if field.required { ":" } else { "?:" }.into(),
                        readonly: field.readonly,
                        value: checked_type(&field.value, type_parameters)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        ),
        Type::Function { params, ret } => CoreType::Arrow {
            params: items(params)?,
            return_type: Box::new(checked_type(ret, type_parameters)?),
        },
        scalar => core_type_from_text(&pretty_type(scalar))?,
    })
}
