use super::*;
use crate::{
    terlan_hir::resolve_syntax_module_output, terlan_syntax::parse_module_as_syntax_output,
    terlan_typeck::lower_syntax_module_output_to_core,
};

#[test]
fn callback_result_selects_overload_inside_capturing_lambda() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module projection.Callback.
struct Fragment { text: String }.
send(value: String, status: Int): Bool -> false.
send(value: Fragment, status: Int): Bool -> value.text == "ok" and status == 200.
invoke(handler: (String) -> Bool): Bool -> handler("ok").
view(render: (String) -> Fragment): Bool ->
    invoke((request: String) -> send(render(request), 200)).
pub check(): Bool -> view((text: String) -> Fragment { text: text }).
"#]);
}

#[test]
fn fixed_alias_does_not_erase_projected_list_element_types() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module projection.Alias.
import std.core.Result.{Result, Ok}.
struct Session { value: Int }.
type PooledSession = Session.
constructor PooledSession {
    (n: Int): PooledSession -> Session { value: n }
}.
struct Mapper { id: Int }.
struct Query { id: Int }.
struct Column[T] { value: T }.
column_id(): Column[Int] -> Column { value: 42 }.
create[T](storage: Session, field: Column[T]): Result[List[T], Int] ->
    Ok([field.value, field.value]).
(mapper: Mapper) find_many(keys: List[Int]): Bool -> keys == [mapper.id, mapper.id].
(query: Query) find_many(keys: List[Int]): Bool -> keys == [query.id].
pub check(): Bool ->
    let storage = PooledSession(1);
    when {
        Ok([first, second]) <- create(storage, column_id());
        Ok([third, fourth]) <- create[Int](storage, column_id())
    } else { _ -> false };
    Mapper { id: first }.find_many([second, second])
        and Query { id: third }.find_many([fourth]).
"#]);
}

#[test]
fn named_alias_supplies_concrete_generic_result_before_overload_selection() {
    let kind = |arg| CoreType::Apply {
        constructor: "probe.Kind".into(),
        args: vec![arg],
    };
    let parameter = CoreType::Named("T".into());
    let text = CoreType::Named("probe.Text".into());
    let aliases = AliasBodies::from([(
        "probe.Text".into(),
        AliasBody {
            opaque: false,
            params: vec![],
            body: kind(CoreType::String),
        },
    )]);
    let infer = |input| {
        specialize_callable_result(
            &[input],
            &parameter,
            &["T".into()],
            &[],
            &[Some(text.clone())],
            &aliases,
        )
    };
    assert_eq!(infer(kind(parameter.clone())), CoreType::String);
    assert_eq!(infer(parameter.clone()), text);
}

#[test]
fn nested_receiver_alias_keeps_model_and_predicate_through_filtering() {
    let named = |name: &str| CoreType::Named(name.into());
    let apply = |name: &str, args| CoreType::Apply {
        constructor: name.into(),
        args,
    };
    let filter = |model| apply("probe.Filter", vec![model]);
    let rows = |model, predicate| apply("probe.Rows", vec![model, predicate]);
    let aliases = AliasBodies::from([
        (
            "probe.Products".into(),
            AliasBody {
                opaque: false,
                params: vec![],
                body: apply("probe.Table", vec![named("Product")]),
            },
        ),
        (
            "probe.Table".into(),
            AliasBody {
                opaque: false,
                params: vec!["Item".into()],
                body: rows(named("Item"), filter(named("Item"))),
            },
        ),
        (
            "probe.ProductFilter".into(),
            AliasBody {
                opaque: false,
                params: vec![],
                body: filter(named("Product")),
            },
        ),
    ]);
    let generic = rows(named("M"), named("P"));
    let infer = |predicate| {
        specialize_callable_result(
            &[generic.clone(), named("P")],
            &generic,
            &["M".into(), "P".into()],
            &[],
            &[Some(named("probe.Products")), Some(predicate)],
            &aliases,
        )
    };
    assert_eq!(
        infer(named("probe.ProductFilter")),
        rows(named("Product"), filter(named("Product")))
    );
    assert_eq!(infer(filter(named("Warehouse"))), generic);
}

#[test]
fn union_member_argument_preserves_the_receiver_for_chained_overloads() {
    let rows = |model, order| CoreType::Apply {
        constructor: "probe.Rows".into(),
        args: vec![model, order],
    };
    let order = CoreType::Named("Direction".into());
    let atom = |name: &str| CoreType::AtomLiteral(name.into());
    let aliases = AliasBodies::from([(
        "Direction".into(),
        AliasBody {
            opaque: false,
            params: Vec::new(),
            body: CoreType::Union(vec![atom("ascending"), atom("descending")]),
        },
    )]);
    let direction = CoreType::Named("O".into());
    let generic = rows(CoreType::Named("M".into()), direction.clone());
    let concrete = rows(CoreType::Named("Product".into()), order);
    let infer = |argument| {
        specialize_callable_result(
            &[generic.clone(), direction.clone()],
            &generic,
            &["M".into(), "O".into()],
            &[],
            &[Some(concrete.clone()), Some(argument)],
            &aliases,
        )
    };
    assert_eq!(infer(atom("descending")), concrete);
    assert_eq!(infer(atom("unrelated")), generic);
}

#[test]
fn unresolved_trait_argument_preserves_independent_receiver_result() {
    let pair = |left, right| CoreType::Apply {
        constructor: "projection.Pair".into(),
        args: vec![left, right],
    };
    let left = CoreType::Named("L".into());
    let right = CoreType::Named("R".into());
    let projected = CoreType::Named("F".into());
    let result = specialize_callable_result(
        &[
            pair(left.clone(), right.clone()),
            CoreType::List(Box::new(right)),
        ],
        &left,
        &["L".into(), "R".into()],
        &[],
        &[
            Some(pair(CoreType::String, projected)),
            Some(CoreType::List(Box::new(CoreType::Int))),
        ],
        &AliasBodies::new(),
    );
    assert_eq!(result, CoreType::String);
}

#[test]
fn conflicting_generic_arguments_still_prevent_result_specialization() {
    let parameter = CoreType::Named("T".into());
    let result = specialize_callable_result(
        &[parameter.clone(), parameter.clone()],
        &parameter,
        &["T".into()],
        &[],
        &[Some(CoreType::Int), Some(CoreType::String)],
        &AliasBodies::new(),
    );
    assert_eq!(result, parameter);
}

#[test]
fn unresolved_callee_parameter_is_not_a_nominal_overload_argument() {
    let field = |filter| CoreType::Apply {
        constructor: "projection.Field".into(),
        args: vec![filter],
    };
    let parameter = CoreType::Named("F".into());
    let signature = callable_lookup::CallableSignature {
        bound: None,
        parameters: vec![field(parameter.clone())],
        result: parameter,
        generic_params: vec!["F".into()],
    };
    let infer = |argument| {
        resolve_call_result(
            Some(&signature),
            &[],
            &mut [CoreExpr::Var("field".into())],
            &mut [argument],
            "projection.Caller",
            &HashMap::new(),
            &AliasBodies::new(),
        )
        .expect("infer receiver result")
    };
    assert_eq!(infer(None), None);
    let filter = CoreType::Named("projection.Filter".into());
    assert_eq!(infer(Some(field(filter.clone()))), Some(filter));
}

#[test]
fn remote_writer_reference_supplies_generic_result_after_overload_renaming() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module probe.Caller.
import probe.Writer.
insert[T, S, K, Stored](rows: List[T], write: (S, K, List[T]) -> List[Stored], storage: S, scope: K): List[Stored] ->
    write(storage, scope, rows).
pub check(): Bool ->
    when { [first] <- insert([2], Writer.store, 3, "x") } else { _ -> false };
    first == 5.
"#,
        r#"
module probe.Writer.
pub type Stored.
pub struct Hooks { value: Int }.
pub store(storage: Int, scope: String, drafts: List[Int]): List[Int] -> [storage + n | n <- drafts].
pub (hooks: Hooks) store(storage: Int, drafts: List[Int]): List[Int] -> [hooks.value].
pub store[T](storage: Int, scope: String, drafts: List[Int], project: (Int) -> T): List[T] ->
    [project(n) | n <- drafts].
"#,
    ]);
}

#[test]
fn projected_generic_record_selects_receiver_in_comprehension() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module projection.Receivers.
import std.core.Result.{Result, Ok}.
struct First { value: Int }.
struct Second { value: Int }.
(draft: First) relate(parent: Int): Int -> draft.value + parent.
(draft: Second) relate(parent: Int): Int -> draft.value - parent.
pairs[P, T](parent: P, draft: T): Result[List[{parent: P, draft: T}], Int] ->
    Ok([{parent: parent, draft: draft}]).
pub check(): Bool ->
    when { Ok(rows) <- pairs(2, Second { value: 5 }) } else { _ -> false };
    [row.draft.relate(row.parent) | row <- rows] == [3].
"#]);
}

#[test]
fn concrete_imported_string_rule_executes_through_intermediate_module() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"module rules.Application.
import rules.Fields.
pub check(): Bool -> Fields.read("blank") == ["blank"] and Fields.read("valid") == [].
"#,
        r#"module rules.Fields.
import std.core.{String}.
import rules.Validation.{Rule, Nonblank}.
pub read(value: String): List[String] ->
    let rule = Nonblank;
    rule.violations(value).
"#,
        r#"module rules.Validation.
import std.core.{String}.
pub trait Rule[R, V] { (rule: R) violations(value: V): List[String]. }.
pub type Nonblank.
pub impl Rule[String] for Nonblank {
    (rule: Nonblank) violations(value: String): List[String] ->
        if { value == "blank" -> ["blank"]; _ -> [] }.
}.
"#,
    ]);
}

/// Trait bounds are selected after generic arguments become concrete, in the
/// caller's module so a declaration-site implementation remains usable.
#[test]
fn generic_trait_dispatch_uses_the_instantiated_argument() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module generic_trait.Caller.
import generic_trait.Library.{Measure}.
struct Value { number: Int }.
impl Measure for Value { (value: Value) measure(): Int -> value.number. }.
measure[T: Measure](value: T): Int -> value.measure().
pub check(): Bool -> measure(Value { number: 42 }) == 42 and measure(7) == 7.
"#,
        r#"
module generic_trait.Library.
pub trait Measure[T] { (value: T) measure(): Int. }.
pub impl Measure for Int { (value: Int) measure(): Int -> value. }.
"#,
    ]);
}
/// Keep checked trait dispatch for empty collections.
#[test]
fn concrete_trait_receiver_uses_checked_empty_collection_type() {
    let candidate = OverloadCandidate {
        module: "app.Template".to_string(),
        selected_import: false,
        receiver_method: false,
        public: true,
        trait_method: true,
        generic_trait_method: false,
        arity: 1,
        internal_name: "join".to_string(),
        parameters: vec![CoreType::List(Box::new(CoreType::Named(
            "app.Html".to_string(),
        )))],
        result: CoreType::Named("app.Html".to_string()),
        generic_params: Vec::new(),
    };
    let erased = Some(CoreType::List(Box::new(CoreType::Named("T".to_string()))));

    let selected = select_candidate(
        std::slice::from_ref(&candidate),
        false,
        &[erased],
        "app.JoinHtml[List[app.Html]].join",
        "app.Consumer",
        &HashMap::new(),
    )
    .expect("checked trait target remains authoritative");

    assert_eq!(selected.internal_name, "join");
}

/// Rooting preserves an implementation whose nominal type owns its module path.
#[test]
fn same_named_nominal_trait_implementation_survives_rooting() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module trait_identity.Main.
import trait_identity.{Model, Validate}.
pub check(): Bool -> Model().validate().
"#,
        r#"
module trait_identity.Model.
import trait_identity.Validate.
pub struct Model {}.
pub constructor Model { (): Model -> Model {} }.
pub impl Validate for Model {
    (_model: Model) validate(): Bool -> true.
}.
"#,
        r#"
module trait_identity.Validate.
pub trait Validate[T] { (value: T) validate(): Bool. }.
"#,
    ]);
}

/// A generic bound invokes its trait implementation, not an ordinary method.
#[test]
fn generic_bound_preserves_its_checked_trait_provider() {
    let sources = [
        r#"
module bound_dispatch.Main.
import bound_dispatch.Model.{Model}.
import bound_dispatch.Rank.{Rank}.
rank[T: Rank](value: T): Int -> value.rank().
pub check(): Bool -> Model().rank() == 1 and rank(Model()) == 2.
"#,
        r#"
module bound_dispatch.Model.
import bound_dispatch.Rank.{Rank}.
pub struct Model {}.
pub constructor Model { (): Model -> Model {} }.
pub (_model: Model) rank(): Int -> 1.
pub impl Rank for Model {
    (_model: Model) rank(): Int -> 2.
}.
"#,
        r#"
module bound_dispatch.Rank.
pub trait Rank[T] { (value: T) rank(): Int. }.
"#,
    ];
    super::super::super::source_constructor_test::check_sources(&sources);
}

/// Imported receiver syntax keeps its provider through generic lowering.
#[test]
fn imported_builder_receiver_calls_keep_their_provider() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module builders.Caller.
import builders.Library.
pub check(): Bool ->
    let command = if {
        true -> Library.command(20).with_arguments(22);
        false -> Library.command(1).with_arguments(2)
    };
    Library.value(command) == 42.
"#,
        r#"
module builders.Library.
pub struct Command { value: Int }.
pub command(value: Int): Command -> Command { value: value }.
pub (command: Command) with_arguments(value: Int): Command ->
    Command { value: command.value + value }.
pub value(command: Command): Int -> command.value.
"#,
    ]);
}

/// A concrete constructor variant retains the generic union receiver method
/// selected by source typechecking after structural constructor lowering.
#[test]
fn imported_generic_union_variant_receiver_keeps_its_provider() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module option_receiver.Caller.
import option_receiver.Library.{Some}.
import option_receiver.Library.
compare_int(left: Int, right: Int): Int -> left - right.
pub check(): Bool -> Some(1).compare(Some(2), compare_int) < 0.
"#,
        r#"
module option_receiver.Library.
pub type None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
pub (left: Option[A]) compare(right: Option[A], value_compare: (A, A) -> Int): Int ->
    case left {
        None -> 0;
        Some(left_value) -> case right {
            None -> 1;
            Some(right_value) -> value_compare(left_value, right_value)
        }
    }.
"#,
    ]);
}

/// Receiver qualification precedes renaming same-arity free-function overloads.
#[test]
fn method_and_free_function_overloads_keep_their_distinct_receiver_targets() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module methods.Caller.
import methods.Library.
pub check(): Bool ->
    let adapter = Library.adapter();
    let policy = Library.policy();
    adapter.available()
        and not Library.available(policy)
        and not methods.Library.available(policy).
"#,
        r#"
module methods.Library.
pub struct Policy { enabled: Bool }.
pub struct Adapter { enabled: Bool }.
pub adapter(): Adapter -> Adapter { enabled: true }.
pub policy(): Policy -> Policy { enabled: false }.
pub available(policy: Policy): Bool -> policy.enabled.
pub (adapter: Adapter) available(): Bool -> adapter.enabled.
"#,
    ]);
}

/// A selected foreign receiver must not capture a same-named String receiver.
#[test]
fn selected_receiver_provider_does_not_capture_string_receiver() {
    let sources = [
        r#"
module receiver_collision.Caller.
import receiver_collision.Foreign.{expression, foreign_map, put, replace}.
import std.collections.Map.
import std.core.{String}.
import std.core.Option.{Some}.
clean(value: String): String -> value.replace("q", "Q").
pub check(): Bool ->
    let values = Map[Int, String]();
    values.put(1, "retained");
    let foreign = expression().replace(expression(), expression());
    let _used = foreign;
    clean("quoted") != "" and values.get(1) == Some("retained").
"#,
        r#"
module receiver_collision.Foreign.
pub opaque type Expression = String.
pub struct ForeignMap { value: String }.
pub expression(): Expression -> "expression".
pub foreign_map(): ForeignMap -> ForeignMap { value: "" }.
pub (mut map: ForeignMap) put(_key: Int, _value: String): Unit -> map.
pub (expression: Expression) replace(
    _old: Expression,
    _new: Expression,
): Expression -> expression.
"#,
    ];
    let cores = super::super::super::source_constructor_test::checked_source_cores(&sources);
    let contract = cores[0].contract_text();
    assert!(
        contract.contains("RemoteCall(receiver_collision.Foreign:replace"),
        "checked foreign receiver provider was not retained: {contract}"
    );
    assert!(
        !contract.contains("RemoteCall(__receiver__:replace"),
        "checked receiver provider became deferred: {contract}"
    );
    assert!(
        contract.contains("MutableReceiverCall(Var(values).put"),
        "mutable provider collision lost receiver mutation: {contract}"
    );
    super::super::super::source_constructor_test::check_sources(&sources);
}

/// Same-named receiver methods must keep distinct providers inside a helper.
#[test]
fn receiver_helper_keeps_both_nominal_providers() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module receiver_identity.Caller.
import receiver_identity.{Mark, Position}.
pub check(): Bool -> Position.position(7).matches(Mark.mark(7)).
"#,
        r#"
module receiver_identity.Position.
import receiver_identity.Mark.
import receiver_identity.Mark.{Mark}.
pub struct Position { value: Int }.
pub position(value: Int): Position -> Position { value: value }.
pub (position: Position) identity(): Int -> position.value.
pub (position: Position) matches(mark: Mark): Bool ->
    mark.identity() == position.identity().
"#,
        r#"
module receiver_identity.Mark.
pub struct Mark { value: Int }.
pub mark(value: Int): Mark -> Mark { value: value }.
pub (mark: Mark) identity(): Int -> mark.value.
"#,
    ]);
}

/// Explicit import families keep the ABI selected by argument types, including
/// lexical bindings and typed parameters, rather than failing as module imports.
#[test]
fn selected_import_overloads_execute_with_their_concrete_provider() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module imports.Caller.
import imports.Integer.{choose}.
import imports.Floating.{choose}.
integer(value: Int): Int -> let bound = value; choose(bound).
floating(value: Float): Float -> choose(value).
pub check(): Bool -> integer(41) == 42 and floating(40.0) == 42.0.
"#,
        "module imports.Integer. pub choose(value: Int): Int -> value + 1.",
        "module imports.Floating. pub choose(value: Float): Float -> value + 2.0.",
    ]);
}

/// Standard module spelling must not override the declared argument types.
#[test]
fn selected_imports_use_declared_types_not_standard_module_names() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module imports.SourceAuthority.
import std.core.Int.{equal}.
import imports.Numbers.{equal}.
pub check(): Bool -> equal("same", "same") and equal(1, 2).
"#,
        "module std.core.Int. pub equal(left: String, right: String): Bool -> left == right.",
        "module imports.Numbers. pub equal(left: Int, right: Int): Bool -> left != right.",
    ]);
}

/// Explicit selection takes precedence over a same-name whole-module provider.
#[test]
fn selected_import_keeps_its_provider_beside_a_whole_module_import() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module imports.Single.
import imports.Other.
import imports.Selected.{choose}.
pub check(): Bool -> choose(40) == 42 and Other.choose(40) == 140.
"#,
        "module imports.Selected. pub choose(value: Int): Int -> value + 2.",
        "module imports.Other. pub choose(value: Int): Int -> value + 100.",
    ]);
}

/// A single selected generic alias needs qualification without overload scoring.
#[test]
fn selected_import_alias_keeps_its_provider_beside_a_whole_module_import() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module imports.SingleAlias.
import imports.Other.
import imports.Selected.{convert as choose}.
pub check(): Bool -> choose(42) == 42 and Other.choose(40) == 140.
"#,
        "module imports.Selected. pub convert[T](value: T): T -> value.",
        "module imports.Other. pub choose(value: Int): Int -> value + 100.",
    ]);
}

/// Import aliases retain the different public names of their checked providers.
#[test]
fn selected_import_aliases_execute_without_losing_provider_names() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module imports.Aliases.
import imports.Integer.{integer as choose}.
import imports.Floating.{floating as choose}.
pub check(): Bool -> choose(41) == 42 and choose(40.0) == 42.0.
"#,
        "module imports.Integer. pub integer(value: Int): Int -> value + 1.",
        "module imports.Floating. pub floating(value: Float): Float -> value + 2.0.",
    ]);
}

/// Compiler-cache serialization preserves selected names and aliases exactly.
#[test]
fn selected_import_provenance_survives_core_serialization() {
    let caller = core(
        "module imports.Caller. import imports.Integer.{integer as choose}. \
         import imports.Floating.{floating as choose}. pub check(): Int -> choose(1).",
    );
    assert_eq!(caller.selected_function_imports.len(), 2);
    let encoded = serde_json::to_vec(&caller).expect("serialize selected import provenance");
    let restored: CoreModule = serde_json::from_slice(&encoded).expect("restore selected imports");
    assert_eq!(
        restored.selected_function_imports,
        caller.selected_function_imports
    );
    assert_eq!(restored.contract_text(), caller.contract_text());
}

/// Equivalent selected signatures remain an error, independent of source order.
#[test]
fn selected_import_overloads_reject_indistinguishable_providers() {
    let left = core("module imports.Left. pub choose(value: Int): Int -> value.");
    let right = core("module imports.Right. pub choose(value: Int): Int -> value.");
    let caller = core(
        "module imports.Caller. import imports.Left.{choose}. \
         import imports.Right.{choose}. pub check(): Int -> choose(1).",
    );
    for mut modules in [
        vec![caller.clone(), left.clone(), right.clone()],
        vec![right, left, caller],
    ] {
        let error = resolve_selected_imports(&mut modules).expect_err("ambiguous import");
        assert!(error.contains("native_ir.overload_ambiguous"), "{error}");
    }
}

/// Source-backed Boolean calls resolve alongside the remaining intrinsic providers.
#[test]
fn selected_imports_admit_primitive_and_source_backed_candidates_together() {
    let boolean =
        core("module std.core.Bool. pub equal(left: Bool, right: Bool): Bool -> left == right.");
    let integer =
        core("module std.core.Int. pub equal(left: Int, right: Int): Bool -> left == right.");
    let caller = core(
        "module imports.Caller. import std.core.Bool.{equal}. \
         import std.core.Int.{equal}. pub check(): Bool -> equal(true, true).",
    );
    let mut modules = vec![caller, boolean, integer];
    resolve_selected_imports(&mut modules).expect("resolve selected intrinsic signature");
    assert_eq!(
        direct_call_target(&modules[0], "check"),
        "std.core.Bool.equal"
    );
}

/// Lowers one source fixture into CoreIR without entering NativeIR.
fn core(source: &str) -> CoreModule {
    let syntax = parse_module_as_syntax_output(source).expect("parse overload fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

/// Returns the direct call target retained by one zero-arity function.
fn direct_call_target<'a>(core: &'a CoreModule, function_name: &str) -> &'a str {
    let expression = core
        .functions
        .iter()
        .find(|function| function.name == function_name)
        .and_then(|function| function.clauses.first())
        .and_then(|clause| clause.body.core_expr.as_ref())
        .expect("typed direct-call body");
    match expression {
        CoreExpr::Call { function, .. } => function,
        other => panic!("expected direct call, found {other:?}"),
    }
}

/// Type-distinct same-arity native overloads retain their selected ABI.
#[test]
fn typed_native_overloads_receive_distinct_internal_call_identities() {
    let mut modules = vec![core(
        "module app.Overload.\n\n\
         @compiler.native {fixture.int}\n\
         choose(_value: Int): Int.\n\n\
         @compiler.native {fixture.list}\n\
         choose(_value: List[Int]): Int.\n\n\
         pub scalar(): Int -> choose(1).\n\n\
         pub collection(): Int -> choose([1, 2]).\n",
    )];

    assert_eq!(
        modules[0]
            .functions
            .iter()
            .filter(|function| function.name == "choose")
            .count(),
        2
    );
    resolve_typed_overloads(&mut modules).expect("resolve typed overloads");

    let integer = modules[0]
        .functions
        .iter()
        .find(|function| function.native_operation.as_deref() == Some("fixture.int"))
        .expect("integer native overload");
    let list = modules[0]
        .functions
        .iter()
        .find(|function| function.native_operation.as_deref() == Some("fixture.list"))
        .expect("list native overload");
    assert_ne!(integer.name, list.name);
    assert_eq!(direct_call_target(&modules[0], "scalar"), integer.name);
    assert_eq!(direct_call_target(&modules[0], "collection"), list.name);
}

/// Alias, list, and Bool literals select a complete same-arity overload.
#[test]
fn typed_overloads_infer_alias_list_and_bool_literal_arguments() {
    let mut modules = vec![core(
        "module app.StructuralOverload.\n\n\
         /** Structural alias used to select the integer overload. */\n\
         pub type Mode: Int = DEFAULT = 0 | OTHER = 1.\n\n\
         choose(_value: Int, _mode: Mode, _axes: List[Int], _keep: Bool): Int -> 1.\n\n\
         choose(_value: Int, _order: Float, _axes: List[Int], _keep: Bool): Int -> 2.\n\n\
         pub selected(): Int -> choose(1, Mode.DEFAULT, [0, 1], true).\n",
    )];

    resolve_typed_overloads(&mut modules).expect("resolve structural overload literals");
    let selected = direct_call_target(&modules[0], "selected");
    let alias = modules[0]
        .functions
        .iter()
        .find(|function| {
            function
                .params
                .get(1)
                .and_then(|parameter| parameter.core_ty.as_ref())
                == Some(&CoreType::Named("Mode".to_string()))
        })
        .expect("alias overload");
    assert_eq!(selected, alias.name);
}

/// Duplicate typed declarations remain for application admission.
#[test]
fn duplicate_core_signature_is_left_for_application_admission() {
    let mut module = core(
        "module app.DuplicateOverload.\n\n\
         @compiler.native {fixture.int}\n\
         choose(_value: Int): Int.\n",
    );
    module.functions.push(module.functions[0].clone());

    resolve_typed_overloads(std::slice::from_mut(&mut module))
        .expect("duplicate declarations are not typed overloads");
    assert_eq!(module.functions[0].name, "choose");
    assert_eq!(module.functions[1].name, "choose");
}

/// Result constructor payloads retain their type for downstream overloads.
#[test]
fn result_pattern_payload_type_selects_nested_overloads() {
    let result = CoreType::Apply {
        constructor: "Result".to_string(),
        args: vec![
            CoreType::Named("Expr".to_string()),
            CoreType::Named("Error".to_string()),
        ],
    };
    let pattern = CorePattern::Constructor {
        name: "Ok".to_string(),
        constructor_identity: Some("std.core.Result.Ok".to_string()),
        args: vec![CorePattern::Var("expression".to_string())],
    };
    let mut environment = HashMap::new();

    bind_local_pattern(
        &pattern,
        Some(&result),
        &mut environment,
        "probe",
        &AliasBodies::new(),
    );

    assert_eq!(
        environment.get("expression"),
        Some(&CoreType::Named("Expr".to_string()))
    );
}

/// A checked nominal field keeps its type while selecting receiver overloads.
#[test]
fn nominal_field_receiver_selects_its_concrete_trait_implementation() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module field_receiver.Validate.
pub trait Validate[T] { (value: T) validate(): Bool. }.
pub struct Leaf implements Validate { value: Int }.
pub (leaf: Leaf) validate(): Bool -> leaf.value > 0.
pub struct Container implements Validate { leaf: Leaf }.
pub (container: Container) validate(): Bool -> container.leaf.validate().
pub check(): Bool -> Container {leaf: Leaf {value: 1}}.validate().
"#]);
}

/// Applied nominal fields substitute their concrete receiver payload type.
#[test]
fn applied_field_receiver_selects_its_concrete_trait_implementation() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module field_receiver.GenericValidate.
pub trait Validate[T] { (value: T) validate(): Bool. }.
pub struct Leaf implements Validate { value: Int }.
pub (leaf: Leaf) validate(): Bool -> leaf.value > 0.
pub struct Wrapper[T] { value: T }.
pub struct Container implements Validate { leaf: Wrapper[Leaf] }.
pub (container: Container) validate(): Bool -> container.leaf.value.validate().
pub check(): Bool -> Container {leaf: Wrapper {value: Leaf {value: 1}}}.validate().
"#]);
}

/// Transparent Result lowering uses an equivalent tagged-tuple pattern.
#[test]
fn tagged_result_pattern_payload_type_is_retained() {
    let result = CoreType::Apply {
        constructor: "std.core.Result.Result".to_string(),
        args: vec![CoreType::Int, CoreType::String],
    };
    let pattern = CorePattern::Tuple(vec![
        CorePattern::Atom("ok".to_string()),
        CorePattern::Var("value".to_string()),
    ]);
    let mut environment = HashMap::new();

    bind_local_pattern(
        &pattern,
        Some(&result),
        &mut environment,
        "probe",
        &AliasBodies::new(),
    );

    assert_eq!(environment.get("value"), Some(&CoreType::Int));
}

/// A singleton literal selects the union overload that contains its alias.
#[test]
fn atom_literal_matches_a_transparent_union_member() {
    let expected = CoreType::Named("DataType".to_string());
    let actual = CoreType::AtomLiteral("int_64".to_string());
    let aliases = HashMap::from([
        (
            "DataType".to_string(),
            AliasBody {
                opaque: false,
                params: Vec::new(),
                body: CoreType::Union(vec![
                    CoreType::Named("Int64".to_string()),
                    CoreType::Named("Float64".to_string()),
                ]),
            },
        ),
        (
            "Int64".to_string(),
            AliasBody {
                opaque: false,
                params: Vec::new(),
                body: CoreType::AtomLiteral("int_64".to_string()),
            },
        ),
        (
            "Float64".to_string(),
            AliasBody {
                opaque: false,
                params: Vec::new(),
                body: CoreType::AtomLiteral("float_64".to_string()),
            },
        ),
    ]);

    assert!(type_match_score(&expected, &actual, &aliases).is_some());
    assert!(type_match_score(
        &expected,
        &CoreType::AtomLiteral("utf_8".to_string()),
        &aliases
    )
    .is_none());
}

#[path = "overloads_trait_test.rs"]
mod trait_dispatch;

#[test]
fn template_argument_exposes_the_html_facade_before_rendering() {
    let mut value = CoreExpr::TemplateInstantiate {
        name: "Greeting".into(),
        fields: vec![],
    };
    let ty = rewrite_expr(
        &mut value,
        "views",
        &mut HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(
        ty,
        Some(CoreType::Named("std.template.Template.Html".into()))
    );
}

#[test]
fn generic_receivers_preserve_intrinsic_and_record_arguments_through_overloads() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module samples.Letters.
import std.core.{String}.
struct Batch[T] { #first: T, #rest: List[T] }.
constructor Batch[T] {
    (first: T, ...rest: T): Batch[T] -> Batch { #first: first, #rest: rest }
}.
struct Entry[T] { value: T }.
struct Counter { value: Int }.
(batch: Batch[T]) including[T](values: List[T]): Batch[T] ->
    Batch { #first: batch.#first, #rest: values }.
(number: Counter) including(values: List[Int]): Counter -> number.
(batch: Batch[T]) sample(seed: Int): Entry[T] -> Entry { value: batch.#first }.
(number: Counter) sample(seed: Int): Entry[Int] -> Entry { value: number.value }.
(entry: Entry[String]) matches(text: String): Bool -> entry.value == text.
(number: Counter) matches(text: String): Bool -> false.
letters(text: String): Bool ->
    when { [first | rest] <- text.characters() } else { _ -> false };
    let local = Batch { #rest: rest, #first: first };
    local.sample(1).matches("a") and Batch(first).including(rest).sample(2).matches("a").
pub check(): Bool -> letters("abc").
"#]);
}

/// Generic overloads can depend on a constructor inside a receiver alias.
/// The argument can then be one member of the union bound by that constructor.
#[test]
fn nested_receiver_alias_selects_generic_overload_with_union_argument() {
    super::super::super::source_constructor_test::check_sources(&[r#"
module samples.Policies.
type All.
struct Required[T] { initial: T }.
struct Optional[T] { initial: T }.
struct Reader[Policy] { policy: Policy }.
type Choice = Optional[String | All].
type Names = Reader[Choice].
(reader: Reader[Optional[T]]) select(value: T): Int -> 1.
(reader: Reader[Required[T]]) select(value: T): Int -> 2.
read(names: Names): Bool -> names.select("one") == 1 and names.select(All) == 1.
pub check(): Bool -> read(Reader {policy: Optional {initial: All}}).
"#]);
}
