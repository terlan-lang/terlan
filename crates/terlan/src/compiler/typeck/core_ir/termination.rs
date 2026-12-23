//! Backend-independent termination and actor-productivity evidence.

use std::collections::BTreeMap;

use super::{
    CoreCaseClause, CoreConstructorDecl, CoreExpr, CoreFunction, CoreIfClause, CoreIntrinsicId,
    CoreModule, CorePrimitiveIntrinsic,
};
use terlan_runtime_abi::{BoundaryError, ErrorDomain};

pub const CORE_TERMINATION_EVIDENCE_SCHEMA: &str = "terlan.core_termination.v1";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
/// Variants representing core termination state.
pub enum CoreTerminationState {
    Proven,
    Unproven,
    IntentionalPersistent,
    ProductivePersistent,
    /// Checked unconditional recursion with no exit. Never inferred from
    /// failure to find a decreasing measure.
    ProvenNonterminating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
/// Variants representing core actor behavior.
pub enum CoreActorBehavior {
    NotActor,
    FiniteWorker,
    Persistent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
/// Variants representing core termination reason.
pub enum CoreTerminationReason {
    NonRecursive,
    UnprovenCallee,
    StructuralDescent,
    GuardedIntegerDescent,
    LexicographicDescent,
    MutualSizeChange,
    RecursiveEdgeNotDecreasing,
    UnsupportedRecursiveShape,
    ActorCycleMissingProductivityBoundary,
    ActorCycleProductive,
    UnconditionalCycle,
    NonterminatingCallee,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
/// Variants representing core decrease kind.
pub enum CoreDecreaseKind {
    Unknown,
    NonIncreasing,
    Structural,
    GuardedInteger,
}

impl CoreDecreaseKind {
    fn is_strict(self) -> bool {
        matches!(self, Self::Structural | Self::GuardedInteger)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::NonIncreasing => "non_increasing",
            Self::Structural => "structural",
            Self::GuardedInteger => "guarded_integer",
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
/// Variants representing core productivity boundary.
pub enum CoreProductivityBoundary {
    ReductionSafepoint,
    Receive,
    Yield,
    TimerWait,
    SchedulerHandoff,
    AsyncCapability,
}

impl CoreProductivityBoundary {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReductionSafepoint => "reduction_safepoint",
            Self::Receive => "receive",
            Self::Yield => "yield",
            Self::TimerWait => "timer_wait",
            Self::SchedulerHandoff => "scheduler_handoff",
            Self::AsyncCapability => "async_capability",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Data describing core recursive call evidence.
pub struct CoreRecursiveCallEvidence {
    pub caller: String,
    pub caller_arity: usize,
    pub callee: String,
    pub callee_arity: usize,
    pub argument_relations: Vec<CoreDecreaseKind>,
    pub tail_position: bool,
    pub productivity_boundaries: Vec<CoreProductivityBoundary>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Data describing core function termination evidence.
pub struct CoreFunctionTerminationEvidence {
    pub function: String,
    pub arity: usize,
    pub state: CoreTerminationState,
    pub reason: CoreTerminationReason,
    pub actor_behavior: CoreActorBehavior,
    pub component: Vec<String>,
    pub measure: Vec<usize>,
    pub recursive_calls: Vec<CoreRecursiveCallEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Data describing core termination evidence.
pub struct CoreTerminationEvidence {
    pub schema: String,
    pub functions: Vec<CoreFunctionTerminationEvidence>,
}

impl Default for CoreTerminationEvidence {
    fn default() -> Self {
        Self {
            schema: CORE_TERMINATION_EVIDENCE_SCHEMA.to_string(),
            functions: Vec::new(),
        }
    }
}

impl CoreTerminationEvidence {
    /// Returns function.
    pub fn function(&self, name: &str, arity: usize) -> Option<&CoreFunctionTerminationEvidence> {
        let mut matching = self
            .functions
            .iter()
            .filter(|item| item.function == name && item.arity == arity);
        let first = matching.next()?;
        matching.next().is_none().then_some(first)
    }

    /// Enforces a total-only compiler context without using a depth heuristic.
    pub fn require_total(&self, name: &str, arity: usize) -> Result<(), BoundaryError> {
        self.require_total_untyped(name, arity).map_err(|error| {
            BoundaryError::message(
                ErrorDomain::CompilerPhase,
                "require total CoreIR function",
                error,
            )
        })
    }

    fn require_total_untyped(&self, name: &str, arity: usize) -> Result<(), String> {
        let evidence = self.function(name, arity).ok_or_else(|| {
            format!("error[termination.evidence_missing]: no evidence for `{name}/{arity}`")
        })?;
        if evidence.state == CoreTerminationState::Proven {
            Ok(())
        } else {
            Err(format!(
                "error[termination.total_required]: `{name}/{arity}` is {:?}: {:?}",
                evidence.state, evidence.reason
            ))
        }
    }

    pub(crate) fn contract_lines(&self) -> Vec<String> {
        let mut lines = vec![format!("termination_schema={}", self.schema)];
        lines.extend(self.functions.iter().map(|item| {
            let measure = item
                .measure
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "termination={}/{} state={:?} reason={:?} actor={:?} component={} measure={}",
                item.function,
                item.arity,
                item.state,
                item.reason,
                item.actor_behavior,
                item.component.join(","),
                measure
            )
        }));
        lines.extend(self.functions.iter().flat_map(|item| {
            item.recursive_calls.iter().map(|edge| {
                let relations = edge
                    .argument_relations
                    .iter()
                    .map(|relation| relation.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                let boundaries = edge
                    .productivity_boundaries
                    .iter()
                    .map(|boundary| boundary.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "termination_edge={}/{}->{}/{} relations={} tail={} productivity={}",
                    edge.caller,
                    edge.caller_arity,
                    edge.callee,
                    edge.callee_arity,
                    relations,
                    edge.tail_position,
                    boundaries
                )
            })
        }));
        lines
    }
}

mod descent;
mod domains;
use descent::{add_integer_constraints, argument_relation, AnalysisEnvironment, Origin};

#[derive(Default)]
struct FunctionFacts {
    calls: Vec<(usize, CoreRecursiveCallEvidence)>,
    unresolved_call: bool,
    actor_operations: bool,
}

/// Analyzes core termination.
pub fn analyze_core_termination(module: &CoreModule) -> CoreTerminationEvidence {
    analyze_core_function_termination(
        &module.module,
        &module.functions,
        &module.constructors,
        &module.types,
    )
}

struct LocalFunctions<'a> {
    module: &'a str,
    domains: domains::IntegerDomains<'a>,
    indices: BTreeMap<(&'a str, usize), Option<usize>>,
    constructors: BTreeMap<&'a str, Vec<&'a CoreConstructorDecl>>,
}

enum ConstructorTarget<'a> {
    Layout,
    Function(&'a str),
    Unknown,
}

impl LocalFunctions<'_> {
    fn constructor_target(&self, identity: Option<&str>, arity: usize) -> ConstructorTarget<'_> {
        let Some(name) = identity.filter(|name| !name.contains('.')) else {
            return ConstructorTarget::Unknown;
        };
        let Some(constructors) = self.constructors.get(name) else {
            return ConstructorTarget::Layout;
        };
        let mut candidates = constructors.iter().filter(|ctor| {
            arity >= ctor.min_arity && (ctor.vararg.is_some() || arity <= ctor.params.len())
        });
        let Some(ctor) = candidates.next() else {
            return ConstructorTarget::Unknown;
        };
        // Arity alone cannot choose an overload or prove descent through a packed list.
        if candidates.next().is_some() || ctor.vararg.is_some() {
            return ConstructorTarget::Unknown;
        }
        match &ctor.implementation {
            Some(implementation) => ConstructorTarget::Function(&implementation.function),
            None => ConstructorTarget::Layout,
        }
    }
}

pub(crate) fn analyze_core_function_termination(
    module: &str,
    functions: &[CoreFunction],
    constructors: &[CoreConstructorDecl],
    types: &[super::CoreTypeDecl],
) -> CoreTerminationEvidence {
    let mut indices = BTreeMap::new();
    for (index, function) in functions.iter().enumerate() {
        // A name and arity may not uniquely identify an overloaded receiver.
        indices
            .entry((function.name.as_str(), function.arity))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(index));
    }
    let mut known = LocalFunctions {
        module,
        domains: domains::IntegerDomains::new(module, types),
        indices,
        constructors: BTreeMap::new(),
    };
    for ctor in constructors {
        known.constructors.entry(&ctor.name).or_default().push(ctor);
    }
    let facts = functions
        .iter()
        .map(|function| analyze_function(function, &known))
        .collect::<Vec<_>>();
    let mut evidence = size_change::analyze_components(functions, &facts);
    evidence.sort_by(|left, right| {
        left.function
            .cmp(&right.function)
            .then_with(|| left.arity.cmp(&right.arity))
    });
    CoreTerminationEvidence {
        schema: CORE_TERMINATION_EVIDENCE_SCHEMA.to_string(),
        functions: evidence,
    }
}

/// Rejects missing, stale, or forged evidence by recomputing it from CoreIR.
pub fn validate_core_termination_evidence(module: &CoreModule) -> Result<(), BoundaryError> {
    validate_core_termination_evidence_untyped(module).map_err(|error| {
        BoundaryError::message(
            ErrorDomain::CompilerPhase,
            "validate CoreIR termination evidence",
            error,
        )
    })
}

fn validate_core_termination_evidence_untyped(module: &CoreModule) -> Result<(), String> {
    let expected = analyze_core_termination(module);
    if module.termination == expected {
        Ok(())
    } else {
        Err(
            "error[termination.evidence_invalid]: attached evidence does not match checked CoreIR"
                .to_string(),
        )
    }
}

fn analyze_function(function: &CoreFunction, known: &LocalFunctions<'_>) -> FunctionFacts {
    let mut facts = FunctionFacts {
        unresolved_call: function.clauses.is_empty() || function.native_operation.is_some(),
        ..FunctionFacts::default()
    };
    for clause in &function.clauses {
        let mut environment = AnalysisEnvironment::for_clause(function, clause);
        if let Some(guard) = &clause.guard {
            let Some(guard) = guard.core_expr.as_ref() else {
                facts.unresolved_call = true;
                continue;
            };
            collect_guard(guard, function, known, &mut environment, &mut facts);
        }
        if let Some(body) = clause.body.core_expr.as_ref() {
            collect_expr(body, function, known, &mut environment, &mut facts, true);
        } else {
            facts.unresolved_call = true;
        }
    }
    facts
}

impl FunctionFacts {
    fn record_call(
        &mut self,
        caller: &CoreFunction,
        known: &LocalFunctions<'_>,
        environment: &AnalysisEnvironment,
        name: &str,
        args: &[CoreExpr],
        tail_position: bool,
    ) {
        if let Some(&Some(target)) = known.indices.get(&(name, args.len())) {
            let mut boundaries = environment.boundaries.clone();
            if tail_position {
                boundaries.insert(CoreProductivityBoundary::ReductionSafepoint);
            }
            self.calls.push((
                target,
                CoreRecursiveCallEvidence {
                    caller: caller.name.clone(),
                    caller_arity: caller.arity,
                    callee: name.to_owned(),
                    callee_arity: args.len(),
                    argument_relations: args
                        .iter()
                        .enumerate()
                        .map(|(index, argument)| {
                            argument_relation(caller, argument, index, environment, &known.domains)
                        })
                        .collect(),
                    tail_position,
                    productivity_boundaries: boundaries.into_iter().collect(),
                },
            ));
        } else {
            self.unresolved_call = true;
        }
    }
}

fn collect_expr(
    expr: &CoreExpr,
    caller: &CoreFunction,
    known: &LocalFunctions<'_>,
    environment: &mut AnalysisEnvironment,
    facts: &mut FunctionFacts,
    tail_position: bool,
) {
    match expr {
        CoreExpr::Call { function, args, .. } | CoreExpr::RemoteCall { function, args, .. } => {
            for argument in args {
                collect_expr(argument, caller, known, environment, facts, false);
            }
            // Checked receivers carry an owner before native normalization and
            // a qualified function afterwards. Only local edges form this graph.
            let name = match expr {
                CoreExpr::RemoteCall { module, .. } if module != known.module => {
                    facts.unresolved_call = true;
                    return;
                }
                CoreExpr::Call { .. } => function
                    .rsplit_once('.')
                    .filter(|(owner, _)| *owner == known.module)
                    .map_or(function.as_str(), |(_, local)| local),
                _ => function.as_str(),
            };
            facts.record_call(caller, known, environment, name, args, tail_position);
        }
        CoreExpr::Let { bindings, body } => {
            let mut scope = environment.clone();
            for binding in bindings {
                collect_expr(&binding.value, caller, known, &mut scope, facts, false);
                scope.bind(&binding.pattern, scope.origin(&binding.value));
            }
            collect_expr(body, caller, known, &mut scope, facts, tail_position);
            environment.boundaries = scope.boundaries;
        }
        CoreExpr::Case { scrutinee, clauses } => {
            collect_expr(scrutinee, caller, known, environment, facts, false);
            for clause in clauses {
                collect_case_clause(
                    clause,
                    environment.origin(scrutinee),
                    caller,
                    known,
                    environment,
                    facts,
                    tail_position,
                );
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                collect_if_clause(clause, caller, known, environment, facts, tail_position);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            collect_expr(body, caller, known, environment, facts, false);
            for clause in of_clauses {
                collect_case_clause(
                    clause,
                    environment.origin(body),
                    caller,
                    known,
                    environment,
                    facts,
                    false,
                );
            }
            for clause in catch_clauses {
                collect_case_clause(clause, None, caller, known, environment, facts, false);
            }
            if let Some(after) = after_clause {
                collect_expr(&after.trigger, caller, known, environment, facts, false);
                collect_expr(&after.body, caller, known, environment, facts, false);
            }
        }
        CoreExpr::Intrinsic(call) => {
            for argument in &call.args {
                collect_expr(argument, caller, known, environment, facts, false);
            }
            if let Some(boundary) = intrinsic_boundary(&call.id) {
                facts.actor_operations = true;
                environment.boundaries.insert(boundary);
            } else if intrinsic_is_actor_operation(&call.id) {
                facts.actor_operations = true;
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            for item in items {
                collect_expr(item, caller, known, environment, facts, false);
            }
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        } => {
            collect_expr(head, caller, known, environment, facts, false);
            collect_expr(tail, caller, known, environment, facts, false);
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            collect_expr(left, caller, known, environment, facts, false);
            if matches!(operator.as_str(), "and" | "or") {
                // The right operand executes only on this path. Its constraints
                // and productivity boundaries cannot escape into the other path.
                let mut branch = environment.clone();
                add_integer_constraints(left, operator == "and", &mut branch);
                collect_expr(right, caller, known, &mut branch, facts, tail_position);
            } else {
                collect_expr(right, caller, known, environment, facts, false);
            }
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut scope = environment.clone();
            for generator in generators {
                collect_expr(&generator.source, caller, known, &mut scope, facts, false);
                scope.bind(&generator.pattern, None);
            }
            for guard in guards {
                collect_guard(guard, caller, known, &mut scope, facts);
            }
            collect_expr(expr, caller, known, &mut scope, facts, false);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                collect_expr(&field.value, caller, known, environment, facts, false);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                collect_expr(&field.value, caller, known, environment, facts, false);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            collect_expr(base, caller, known, environment, facts, false);
            for field in fields {
                collect_expr(&field.value, caller, known, environment, facts, false);
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            collect_expr(base, caller, known, environment, facts, false);
        }
        CoreExpr::ConstructorChain {
            base_constructor_identity: identity,
            args,
            ..
        }
        | CoreExpr::ConstructorCall {
            constructor_identity: identity,
            args,
            ..
        } => {
            for argument in args {
                collect_expr(argument, caller, known, environment, facts, false);
            }
            let chain = matches!(expr, CoreExpr::ConstructorChain { .. });
            // Local data construction is inert. An explicit constructor runs a
            // provider function, with checked default expressions already in args.
            match known.constructor_target(identity.as_deref(), args.len()) {
                ConstructorTarget::Layout => {}
                ConstructorTarget::Unknown => facts.unresolved_call = true,
                ConstructorTarget::Function(name) => {
                    facts.record_call(
                        caller,
                        known,
                        environment,
                        name,
                        args,
                        tail_position && !chain,
                    );
                }
            }
            if let CoreExpr::ConstructorChain { record, .. } = expr {
                collect_expr(record, caller, known, environment, facts, false);
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            facts.unresolved_call = true;
            collect_expr(receiver, caller, known, environment, facts, false);
            for argument in args {
                collect_expr(argument, caller, known, environment, facts, false);
            }
        }
        CoreExpr::FunctionCall { callee, args } => {
            facts.unresolved_call = true;
            collect_expr(callee, caller, known, environment, facts, false);
            for argument in args {
                collect_expr(argument, caller, known, environment, facts, false);
            }
        }
        CoreExpr::Lam { .. } => {}
        CoreExpr::SqlQuery { parameters, .. } => {
            environment
                .boundaries
                .insert(CoreProductivityBoundary::AsyncCapability);
            for parameter in parameters {
                collect_expr(parameter, caller, known, environment, facts, false);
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

fn collect_case_clause(
    clause: &CoreCaseClause,
    source: Option<Origin>,
    caller: &CoreFunction,
    known: &LocalFunctions<'_>,
    environment: &AnalysisEnvironment,
    facts: &mut FunctionFacts,
    tail_position: bool,
) {
    let mut branch = environment.clone();
    branch.bind(&clause.pattern, source);
    if let Some(guard) = &clause.guard {
        collect_guard(guard, caller, known, &mut branch, facts);
    }
    collect_expr(
        &clause.body,
        caller,
        known,
        &mut branch,
        facts,
        tail_position,
    );
}

fn collect_if_clause(
    clause: &CoreIfClause,
    caller: &CoreFunction,
    known: &LocalFunctions<'_>,
    environment: &AnalysisEnvironment,
    facts: &mut FunctionFacts,
    tail_position: bool,
) {
    let mut branch = environment.clone();
    collect_guard(&clause.condition, caller, known, &mut branch, facts);
    collect_expr(
        &clause.body,
        caller,
        known,
        &mut branch,
        facts,
        tail_position,
    );
}

fn collect_guard(
    guard: &CoreExpr,
    caller: &CoreFunction,
    known: &LocalFunctions<'_>,
    environment: &mut AnalysisEnvironment,
    facts: &mut FunctionFacts,
) {
    // Calls in a guard run before its outcome is known.
    collect_expr(guard, caller, known, environment, facts, false);
    add_integer_constraints(guard, true, environment);
}

fn intrinsic_is_actor_operation(id: &CoreIntrinsicId) -> bool {
    match id {
        CoreIntrinsicId::VmEffectFail
        | CoreIntrinsicId::VmProcessSendMessage(_)
        | CoreIntrinsicId::VmProcessReceiveMessage(_)
        | CoreIntrinsicId::VmProcessSpawn(_)
        | CoreIntrinsicId::VmProcessSpawnDetached(_)
        | CoreIntrinsicId::VmProcessCurrent(_)
        | CoreIntrinsicId::VmProcessLink(_)
        | CoreIntrinsicId::VmProcessUnlink(_)
        | CoreIntrinsicId::VmProcessMonitor(_)
        | CoreIntrinsicId::VmProcessDemonitor(_)
        | CoreIntrinsicId::VmProcessAcquireResource(_)
        | CoreIntrinsicId::VmProcessReleaseResource(_)
        | CoreIntrinsicId::VmProcessCancel(_) => true,
        CoreIntrinsicId::Primitive(primitive) => matches!(
            primitive,
            CorePrimitiveIntrinsic::VmProcessYield
                | CorePrimitiveIntrinsic::VmProcessSendInt
                | CorePrimitiveIntrinsic::VmProcessReceiveInt
                | CorePrimitiveIntrinsic::VmProcessSendString
                | CorePrimitiveIntrinsic::VmProcessReceiveString
                | CorePrimitiveIntrinsic::VmProcessSendBytes
                | CorePrimitiveIntrinsic::VmProcessReceiveBytes
                | CorePrimitiveIntrinsic::VmProcessSendBinary
                | CorePrimitiveIntrinsic::VmProcessReceiveBinary
                | CorePrimitiveIntrinsic::VmProcessSendAtom
                | CorePrimitiveIntrinsic::VmProcessReceiveAtom
                | CorePrimitiveIntrinsic::VmProcessSleep
                | CorePrimitiveIntrinsic::VmProcessFail
                | CorePrimitiveIntrinsic::VmProcessSchedule
        ),
        CoreIntrinsicId::ErasedValueIs(_)
        | CoreIntrinsicId::MemoryLayoutOf(_)
        | CoreIntrinsicId::MemoryShallowSize(_)
        | CoreIntrinsicId::MemoryRetainedSize(_)
        | CoreIntrinsicId::VmProcessEntry(_)
        | CoreIntrinsicId::NativeOperation { .. }
        | CoreIntrinsicId::Runtime(_) => false,
    }
}

fn intrinsic_boundary(id: &CoreIntrinsicId) -> Option<CoreProductivityBoundary> {
    match id {
        CoreIntrinsicId::VmProcessReceiveMessage(_) => Some(CoreProductivityBoundary::Receive),
        CoreIntrinsicId::VmProcessAcquireResource(_)
        | CoreIntrinsicId::NativeOperation { .. }
        | CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::VmTcpListen
            | CorePrimitiveIntrinsic::VmTcpListenWithBacklog
            | CorePrimitiveIntrinsic::VmTcpAccept
            | CorePrimitiveIntrinsic::VmTcpConnect
            | CorePrimitiveIntrinsic::VmTcpSend
            | CorePrimitiveIntrinsic::VmTcpReceive
            | CorePrimitiveIntrinsic::VmTcpClose
            | CorePrimitiveIntrinsic::VmTcpCloseListener
            | CorePrimitiveIntrinsic::VmTcpLocalPort
            | CorePrimitiveIntrinsic::VmPortOpen
            | CorePrimitiveIntrinsic::VmPortClose
            | CorePrimitiveIntrinsic::VmPortRead
            | CorePrimitiveIntrinsic::VmPortWrite,
        )
        | CoreIntrinsicId::Runtime(_) => Some(CoreProductivityBoundary::AsyncCapability),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessYield) => {
            Some(CoreProductivityBoundary::Yield)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSleep) => {
            Some(CoreProductivityBoundary::TimerWait)
        }
        CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::VmProcessReceiveInt
            | CorePrimitiveIntrinsic::VmProcessReceiveString
            | CorePrimitiveIntrinsic::VmProcessReceiveBytes
            | CorePrimitiveIntrinsic::VmProcessReceiveBinary
            | CorePrimitiveIntrinsic::VmProcessReceiveAtom,
        ) => Some(CoreProductivityBoundary::Receive),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSchedule) => {
            Some(CoreProductivityBoundary::SchedulerHandoff)
        }
        _ => None,
    }
}

mod size_change;

#[cfg(test)]
#[path = "termination_test.rs"]
#[cfg(test)]
mod termination_test;
