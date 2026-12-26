//! Standard list storage normalization must not erase user nominal identity.

use super::*;

#[test]
fn nested_trait_output_specializes_through_a_forwarded_provider() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module batch.Consumer.
import batch.Contract.{Batch, forward}.
import std.core.Option.{Option, Some, None}.
type Reader.
impl Batch[String, Option[Int]] for Reader {
    (reader: Reader) load(keys: List[String]): List[Option[Int]] ->
        case keys { [] -> []; _ -> [Some(7), None] }.
}.
pub check(): Bool ->
    forward(["a", "b"], Reader) == [Some(7), None]
        and forward([], Reader) == [].
"#,
        r#"
module batch.Contract.
import std.core.Option.Option.
pub trait Batch[P, Key, Output] {
    (provider: P) load(keys: List[Key]): List[Output].
}.
fetch[P, Key, Output](keys: List[Key], provider: Batch[P, Key, Output]): List[Output] ->
    provider.load(keys).
pub forward[P, Key, Value](keys: List[Key], provider: Batch[P, Key, Option[Value]]): List[Option[Value]] ->
    fetch(keys, provider).
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn bare_atom_and_same_tagged_tuple_preserve_distinct_union_variants() {
    for union in ["MissingField | FieldDetail", "FieldDetail | MissingField"] {
        let provider = format!(
            r#"module tagged_union.Provider.
pub type MissingField.
pub type FieldDetail = {{MissingField, field: String}}.
pub type Problem = {union}.
"#
        );
        let modules = crate::compiler::native_ir::source_constructor_test::check_sources(&[
            r#"module tagged_union.Consumer.
import tagged_union.Provider.{MissingField, FieldDetail, Problem}.
struct Holder { problem: Problem }.
describe(value: Problem): String -> case value {
    MissingField -> "bare";
    {MissingField, name} -> name
}.
reverse(value: Problem): String -> case value {
    {MissingField, name} -> name;
    MissingField -> "bare"
}.
wrapped(value: Problem): String ->
    let holder = Holder { problem: value };
    describe(holder.problem).
pub check(): Bool ->
    describe(MissingField) == "bare" and describe(FieldDetail("title")) == "title" and
    reverse(MissingField) == "bare" and reverse(FieldDetail("title")) == "title" and
    wrapped(MissingField) == "bare" and wrapped(FieldDetail("title")) == "title".
"#,
            &provider,
        ]);
        let mut names = HashMap::new();
        for encoded in modules.iter().flat_map(|module| &module.managed_layouts) {
            let descriptor =
                crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                    .expect("valid managed layout");
            if let Some(name) = descriptor.variant_name() {
                let key = (descriptor.canonical_type().to_owned(), name.to_owned());
                if let Some(previous) = names.insert(key, descriptor.discriminant()) {
                    assert_eq!(
                        previous,
                        descriptor.discriminant(),
                        "variant ABI names must be unique"
                    );
                }
            }
        }
    }
}

#[test]
fn named_atom_tagged_tuple_patterns_execute_like_structural_patterns() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"module tagged_pattern.Consumer.
import tagged_pattern.Provider.{MissingField, FieldDetail}.
named(value: FieldDetail): String -> case value { FieldDetail(name) -> name }.
structural(value: FieldDetail): String -> case value { {MissingField, name} -> name }.
pub check(): Bool ->
    named(FieldDetail("title")) == "title" and
    structural(FieldDetail("title")) == "title".
"#,
        r#"module tagged_pattern.Provider.
pub type MissingField.
pub type FieldDetail = {MissingField, field: String}.
pub type Problem = MissingField | FieldDetail.
"#,
    ]);
}

#[test]
fn only_the_qualified_standard_list_uses_builtin_storage() {
    let inventory = HashMap::new();
    let inventory = AliasInventory::new(inventory);
    let scope = AliasScope {
        inventory: &inventory,
        parameters: &[],
        defer_inferred_constructors: false,
    };
    let resolve_type = |ty: &CoreType| resolve(ty, "app", &[], &scope, &mut HashSet::new(), true);
    for constructor in ["app.Containers.List", "app.List", "List"] {
        let user_type = CoreType::Apply {
            constructor: constructor.into(),
            args: vec![CoreType::Int],
        };
        assert_eq!(resolve_type(&user_type), user_type);
    }
    let names = ["std.collections.List", "std.collections.List.List"];
    for constructor in names {
        let standard = CoreType::Apply {
            constructor: constructor.into(),
            args: vec![CoreType::Int],
        };
        assert_eq!(
            resolve_type(&standard),
            CoreType::List(Box::new(CoreType::Int))
        );
        for args in [vec![], vec![CoreType::Int, CoreType::Int]] {
            let malformed = CoreType::Apply {
                constructor: constructor.into(),
                args,
            };
            assert_eq!(resolve_type(&malformed), malformed);
        }
        for outer in names {
            let nested = CoreType::Apply {
                constructor: outer.into(),
                args: vec![standard.clone()],
            };
            let resolved = resolve_type(&nested);
            assert_eq!(
                resolved,
                CoreType::List(Box::new(CoreType::List(Box::new(CoreType::Int))))
            );
            assert_eq!(resolve_type(&resolved), resolved);
        }
    }
}

#[test]
fn generic_parameters_shadow_aliases_without_hiding_qualified_references() {
    let inventory = HashMap::from([(
        "another.Events".into(),
        Alias {
            module: "another".into(),
            imports: Vec::new(),
            params: Vec::new(),
            body: CoreType::Int,
            recursive: false,
            resolved: Default::default(),
            record_pattern_keys: None,
        },
    )]);
    let parameters = vec!["Events".into()];
    let inventory = AliasInventory::new(inventory);
    let scope = AliasScope {
        inventory: &inventory,
        parameters: &parameters,
        defer_inferred_constructors: false,
    };
    let parameter = CoreType::Named("Events".into());
    assert_eq!(
        resolve(
            &parameter,
            "binding",
            &[],
            &scope,
            &mut HashSet::new(),
            true
        ),
        parameter,
    );
    assert_eq!(
        resolve(
            &CoreType::Named("another.Events".into()),
            "binding",
            &[],
            &scope,
            &mut HashSet::new(),
            true,
        ),
        CoreType::Int,
    );
}

#[test]
fn inferred_generic_alias_constructors_wait_for_specialization() {
    let tagged_alias = |tag: &str, fields: Vec<CoreTupleTypeElem>| Alias {
        module: "app".into(),
        imports: Vec::new(),
        params: vec!["T".into()],
        body: CoreType::Tuple(
            [
                vec![CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.into()))],
                fields,
            ]
            .concat(),
        ),
        recursive: false,
        resolved: Default::default(),
        record_pattern_keys: None,
    };
    let inventory = HashMap::from([
        (
            "app.CommandKind".into(),
            Alias {
                module: "app".into(),
                imports: Vec::new(),
                params: Vec::new(),
                body: CoreType::Union(vec![
                    CoreType::AtomLiteral("await".into()),
                    CoreType::AtomLiteral("cancel".into()),
                ]),
                recursive: false,
                resolved: Default::default(),
                record_pattern_keys: None,
            },
        ),
        (
            "app.Envelope".into(),
            tagged_alias(
                "envelope",
                vec![
                    CoreTupleTypeElem::Field {
                        name: "kind".into(),
                        ty: CoreType::Named("app.CommandKind".into()),
                    },
                    CoreTupleTypeElem::Field {
                        name: "value".into(),
                        ty: CoreType::Named("T".into()),
                    },
                ],
            ),
        ),
        (
            "app.Task".into(),
            tagged_alias(
                "task",
                vec![
                    CoreTupleTypeElem::Field {
                        name: "process".into(),
                        ty: CoreType::Apply {
                            constructor: "std.vm.Process.Process".into(),
                            args: vec![CoreType::Apply {
                                constructor: "app.Envelope".into(),
                                args: vec![CoreType::Named("T".into())],
                            }],
                        },
                    },
                    CoreTupleTypeElem::Field {
                        name: "witness".into(),
                        ty: CoreType::Named("T".into()),
                    },
                ],
            ),
        ),
        (
            "app.Reply".into(),
            tagged_alias(
                "reply",
                vec![
                    CoreTupleTypeElem::Field {
                        name: "request_id".into(),
                        ty: CoreType::Int,
                    },
                    CoreTupleTypeElem::Field {
                        name: "value".into(),
                        ty: CoreType::Named("T".into()),
                    },
                ],
            ),
        ),
        (
            "app.Some".into(),
            tagged_alias(
                "some",
                vec![CoreTupleTypeElem::Field {
                    name: "value".into(),
                    ty: CoreType::Named("T".into()),
                }],
            ),
        ),
        (
            "app.Option".into(),
            Alias {
                module: "app".into(),
                imports: Vec::new(),
                params: vec!["T".into()],
                body: CoreType::Union(vec![
                    CoreType::AtomLiteral("none".into()),
                    CoreType::Apply {
                        constructor: "app.Some".into(),
                        args: vec![CoreType::Named("T".into())],
                    },
                ]),
                recursive: false,
                resolved: Default::default(),
                record_pattern_keys: None,
            },
        ),
    ]);
    let parameters = vec!["T".into()];
    let inventory = AliasInventory::new(inventory);
    let deferred_scope = AliasScope {
        inventory: &inventory,
        parameters: &parameters,
        defer_inferred_constructors: true,
    };
    let generated_scope = AliasScope {
        inventory: &inventory,
        parameters: &parameters,
        defer_inferred_constructors: false,
    };
    let constructor = || CoreExpr::ConstructorCall {
        constructor: "Envelope".into(),
        constructor_identity: Some("app.Envelope".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Atom("await".into()), CoreExpr::Int(1)],
    };

    let mut initial = constructor();
    resolve_expr(&mut initial, "app", &[], &deferred_scope, true);
    assert_eq!(initial, constructor());

    let mut generated = constructor();
    resolve_expr(&mut generated, "app", &[], &generated_scope, false);
    assert_eq!(
        generated,
        CoreExpr::Tuple(vec![
            CoreExpr::Atom("envelope".into()),
            CoreExpr::Atom("await".into()),
            CoreExpr::Int(1),
        ])
    );

    let mut explicit = constructor();
    let CoreExpr::ConstructorCall { type_args, .. } = &mut explicit else {
        unreachable!()
    };
    type_args.push(CoreType::Int);
    resolve_expr(&mut explicit, "app", &[], &deferred_scope, true);
    assert!(matches!(
        explicit,
        CoreExpr::Cast {
            expr,
            target_type: CoreType::Tuple(_),
        } if matches!(expr.as_ref(), CoreExpr::Tuple(_))
    ));

    let mut union_variant = CoreExpr::ConstructorCall {
        constructor: "Some".into(),
        constructor_identity: Some("app.Some".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Int(1)],
    };
    resolve_expr(&mut union_variant, "app", &[], &deferred_scope, true);
    assert!(matches!(union_variant, CoreExpr::Tuple(_)));

    let reply = || CoreExpr::ConstructorCall {
        constructor: "Reply".into(),
        constructor_identity: Some("app.Reply".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Int(7), CoreExpr::Int(1)],
    };
    let mut generic_reply = reply();
    resolve_expr(&mut generic_reply, "app", &[], &deferred_scope, true);
    assert_eq!(generic_reply, reply());

    let reply_type = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("reply".into())),
        CoreTupleTypeElem::Field {
            name: "request_id".into(),
            ty: CoreType::Int,
        },
        CoreTupleTypeElem::Field {
            name: "value".into(),
            ty: CoreType::Int,
        },
    ]);
    let mut specialized_reply = CoreExpr::Cast {
        expr: Box::new(CoreExpr::ConstructorCall {
            constructor: "Reply".into(),
            constructor_identity: Some("app.Reply".into()),
            type_args: vec![CoreType::Int],
            args: vec![CoreExpr::Int(7), CoreExpr::Int(1)],
        }),
        target_type: reply_type.clone(),
    };
    resolve_expr(&mut specialized_reply, "app", &[], &generated_scope, false);
    assert_eq!(
        specialized_reply,
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::Tuple(vec![
                CoreExpr::Atom("reply".into()),
                CoreExpr::Int(7),
                CoreExpr::Int(1),
            ])),
            target_type: reply_type,
        }
    );

    let mut contextual_variant = CoreExpr::Cast {
        expr: Box::new(CoreExpr::ConstructorCall {
            constructor: "Some".into(),
            constructor_identity: Some("app.Some".into()),
            type_args: vec![CoreType::Int],
            args: vec![CoreExpr::Int(1)],
        }),
        target_type: CoreType::Union(vec![
            CoreType::AtomLiteral("none".into()),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                CoreTupleTypeElem::Field {
                    name: "value".into(),
                    ty: CoreType::Int,
                },
            ]),
        ]),
    };
    resolve_expr(&mut contextual_variant, "app", &[], &generated_scope, false);
    assert!(matches!(
        contextual_variant,
        CoreExpr::Cast { expr, .. }
            if matches!(expr.as_ref(), CoreExpr::ConstructorCall { .. })
    ));

    let mut nominal_wrapper = CoreExpr::ConstructorCall {
        constructor: "Task".into(),
        constructor_identity: Some("app.Task".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Int(7), CoreExpr::Int(1)],
    };
    resolve_expr(&mut nominal_wrapper, "app", &[], &deferred_scope, true);
    assert_eq!(
        nominal_wrapper,
        CoreExpr::Tuple(vec![
            CoreExpr::Atom("task".into()),
            CoreExpr::Int(7),
            CoreExpr::Int(1),
        ])
    );
}

#[test]
fn bounded_type_parameters_substitute_through_public_aliases() {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"
module alias_bounds.
pub type Bounded[S => std.js.String.JsString] =
      S
    | Bool.
pub type Public[S => std.js.String.JsString] = Bounded[S].
pub via_alias(value: Public[String]): Public[String] -> value.
pub direct(value: String | Bool): String | Bool -> value.
"#,
    )
    .unwrap();
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
            .module;
    let mut cores = [crate::terlan_typeck::lower_syntax_module_output_to_core(
        &syntax, &resolved,
    )];
    super::super::super::nominal_identity::qualify_application_nominal_types(&mut cores);
    expand_transparent_aliases(&mut cores).expect("expand aliases");
    let [first, second] = cores[0].functions.as_slice() else {
        panic!("expected the two equivalent functions");
    };
    assert_eq!(first.params[0].core_ty, second.params[0].core_ty);
    assert_eq!(first.core_return_type, second.core_return_type);
}

#[test]
fn recursive_argument_keeps_its_storage_shape_through_nested_aliases() {
    let mut cores = crate::compiler::native_ir::source_constructor_test::checked_source_cores(&[
        r#"module recursive_arguments.
pub struct Node { left: List[Node], right: List[Node] }.
pub type Identity[T] = T.
pub direct(value: Node): Node -> value.
pub wrapped(value: Identity[Identity[Node]]): Identity[Identity[Node]] -> value.
"#,
    ]);
    super::super::super::nominal_identity::qualify_application_nominal_types(&mut cores);
    expand_transparent_aliases(&mut cores).expect("expand aliases");
    let [direct, wrapped] = cores[0].functions.as_slice() else {
        panic!("expected direct and wrapped functions");
    };
    assert_eq!(direct.params[0].core_ty, wrapped.params[0].core_ty);
    assert_eq!(direct.core_return_type, wrapped.core_return_type);
}

#[test]
fn later_alias_passes_do_not_unroll_recursive_storage_again() {
    let aliases = HashMap::from([
        (
            "app.Tree".to_string(),
            Alias {
                module: "app".to_string(),
                imports: Vec::new(),
                params: Vec::new(),
                body: CoreType::Union(vec![
                    CoreType::AtomLiteral("leaf".to_string()),
                    CoreType::List(Box::new(CoreType::Named("app.Branch".to_string()))),
                ]),
                recursive: false,
                resolved: Default::default(),
                record_pattern_keys: None,
            },
        ),
        (
            "app.Branch".to_string(),
            Alias {
                module: "app".to_string(),
                imports: Vec::new(),
                params: Vec::new(),
                body: CoreType::Tuple(vec![CoreTupleTypeElem::Type(CoreType::Named(
                    "app.Tree".to_string(),
                ))]),
                recursive: false,
                resolved: Default::default(),
                record_pattern_keys: None,
            },
        ),
    ]);
    let aliases = AliasInventory::new(aliases);
    assert!(aliases.entries.values().all(|alias| alias.recursive));
    let scope = AliasScope {
        inventory: &aliases,
        parameters: &[],
        defer_inferred_constructors: false,
    };

    let first = resolve(
        &CoreType::Named("app.Tree".to_string()),
        "app",
        &[],
        &scope,
        &mut HashSet::new(),
        true,
    );
    let second = resolve(&first, "app", &[], &scope, &mut HashSet::new(), false);
    assert_eq!(second, first);
}

#[test]
fn effect_run_keeps_its_declared_result_after_alias_expansion() {
    use crate::terlan_typeck::{CoreExpr, CoreIntrinsicId, CorePrimitiveIntrinsic};

    let sources = [
        r#"
module effect_result_types.
import std.core.Effect.
pub integer(plan: Effect[Int]): Int -> Effect.run(plan).
pub text(plan: Effect[String]): String -> Effect.run(plan).
pub nested(plan: Effect[List[String]]): List[String] -> Effect.run(plan).
pub alias(plan: Effect[Bool]): Bool -> let saved = plan; Effect.run(saved).
pub generic[T](plan: Effect[T]): T -> Effect.run(plan).
"#,
        include_str!("../../../../../../std/core/Effect.terl"),
    ];
    let mut cores = sources
        .iter()
        .map(|source| {
            let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
            let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
            let resolved = crate::terlan_hir::resolve_syntax_module_output_with_interfaces(
                &syntax,
                &interfaces,
            )
            .module;
            assert!(
                crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved)
                    .is_empty()
            );
            crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved)
        })
        .collect::<Vec<_>>();
    let roots = cores[0]
        .functions
        .iter()
        .map(|function| {
            (
                cores[0].module.clone(),
                function.name.clone(),
                function.arity,
            )
        })
        .collect::<Vec<_>>();
    super::super::super::open_std_pruning::prune_application_to_function_roots(&mut cores, &roots)
        .unwrap();
    assert!(cores[1]
        .functions
        .iter()
        .all(|function| function.name != "run"));
    super::super::super::nominal_identity::qualify_application_nominal_types(&mut cores);
    expand_transparent_aliases(&mut cores).expect("expand aliases");
    for _ in 0..2 {
        super::super::super::collection_intrinsic_specialization::specialize_collection_intrinsic_results(&mut cores)
            .expect("specialize collections");
        for function in &cores[0].functions {
            let mut body = function.clauses[0].body.core_expr.as_ref().unwrap();
            if let CoreExpr::Let { body: nested, .. } = body {
                body = nested;
            }
            let CoreExpr::Intrinsic(call) = body else {
                panic!("expected intrinsic for {}: {body:?}", function.name);
            };
            assert_eq!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmEffectRun)
            );
            assert_eq!(
                Some(&call.return_type),
                function.core_return_type.as_ref(),
                "{}",
                function.name
            );
            assert_eq!(call.effects.effects, ["vm_effect_execution"]);
        }
    }
    for unrelated in [
        CoreType::Int,
        CoreType::Dynamic,
        CoreType::Apply {
            constructor: "app.Effect".to_string(),
            args: vec![CoreType::Int],
        },
    ] {
        let mut invalid = cores.clone();
        let index = invalid[0]
            .functions
            .iter()
            .position(|function| function.name == "integer")
            .unwrap();
        let function = &mut invalid[0].functions[index];
        function.params[0].core_ty = Some(unrelated);
        let Some(CoreExpr::Intrinsic(call)) = function.clauses[0].body.core_expr.as_mut() else {
            panic!("expected intrinsic");
        };
        call.return_type = CoreType::Dynamic;
        super::super::super::collection_intrinsic_specialization::specialize_collection_intrinsic_results(&mut invalid)
            .expect("specialize collections");
        let Some(CoreExpr::Intrinsic(call)) = invalid[0].functions[index].clauses[0]
            .body
            .core_expr
            .as_ref()
        else {
            panic!("expected intrinsic");
        };
        assert_eq!(call.return_type, CoreType::Dynamic);
    }
}

#[test]
fn nested_tagged_error_aliases_construct_and_match_at_both_boundaries() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module route_error.
import std.core.Result.{Err, Result}.
type InvalidPattern = {Atom["invalid_pattern"], value: String}.
type Absent.
type InvalidKey.
type UrlError = InvalidPattern | Absent.
type LinkError = UrlError | InvalidKey.
inner(): UrlError -> InvalidPattern("path").
target(): Result[String, LinkError] -> Err(InvalidPattern("oops")).
check_inner(): Bool -> case inner() { InvalidPattern(text) -> text == "path"; _ -> false }.
check_outer(): Bool -> case target() { Err(InvalidPattern(text)) -> text == "oops"; _ -> false }.
forward(): Result[String, LinkError] -> Err(inner()).
check_forward(): Bool -> case forward() { Err(InvalidPattern(text)) -> text == "path"; _ -> false }.
pub check(): Bool -> check_inner() and check_outer() and check_forward().
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn nested_nominal_error_aliases_keep_record_identity() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module nominal_error.
import std.core.Result.{Err, Result}.
struct InvalidPattern { value: String }.
struct Absent { message: String }.
type InvalidKey.
type UrlError = InvalidPattern | Absent.
type LinkError = UrlError | InvalidKey.
target(): Result[String, LinkError] -> Err(InvalidPattern(value = "oops")).
inner(): UrlError -> Absent(message = "missing").
forward(): Result[String, LinkError] -> Err(inner()).
check_forward(): Bool -> case forward() { Err(Absent {message: text}) -> text == "missing"; _ -> false }.
pub check(): Bool -> check_forward() and case target() {
    Err(InvalidPattern {value: value}) -> value == "oops";
    _ -> false
}.
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn tagged_record_locals_keep_their_payloads_in_mixed_lists() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"module tagged_keys.Consumer.
import tagged_keys.Keys.{Key, PartKey, DepotKey, labels}.
typed(item: Key, place: Key): List[String] -> labels([place, item, item]).
pub check(): Bool ->
    let item = PartKey({project: "p", code: "a"});
    let place = DepotKey({tenant: "t", depot: "z"});
    labels([place, item, item]) == ["t/z", "p/a", "p/a"]
        and typed(item, place) == ["t/z", "p/a", "p/a"].
"#,
        r#"module tagged_keys.Keys.
pub type PartKey = {Atom["part_key"], key: {project: String, code: String}}.
pub type DepotKey = {Atom["depot_key"], key: {tenant: String, depot: String}}.
pub type Key = PartKey | DepotKey.
describe(key: Key): String ->
    case key {
        PartKey(item) -> item.project + "/" + item.code;
        DepotKey(place) -> place.tenant + "/" + place.depot
    }.
pub labels(keys: List[Key]): List[String] -> [describe(key) | key <- keys].
"#,
    ]);
}

#[test]
fn shared_struct_fields_detach_on_write_and_preserve_wire_format() {
    let ty = CoreType::Struct {
        name: "app.Record".into(),
        fields: std::sync::Arc::from([CoreStructTypeField {
            name: "nested".into(),
            ty: CoreType::Named("app.Value".into()),
            is_private: true,
        }]),
    };
    let before = serde_json::to_value(&ty).unwrap();
    assert_eq!(
        before,
        serde_json::json!({"Struct":{"name":"app.Record","fields":[
            {"name":"nested","ty":{"Named":"app.Value"},"is_private":true}
        ]}})
    );
    assert_eq!(
        serde_json::from_value::<CoreType>(before.clone()).unwrap(),
        ty
    );
    let CoreType::Struct { fields, .. } = &ty else {
        unreachable!()
    };
    let unchanged = CoreStructTypeField::map_types(fields, Clone::clone);
    assert!(std::sync::Arc::ptr_eq(fields, &unchanged));
    let mut other = ty.clone();
    let CoreType::Struct { fields: copy, .. } = &other else {
        unreachable!()
    };
    assert!(std::sync::Arc::ptr_eq(fields, copy));
    other.visit_names_mut(&mut |name| *name = format!("new.{name}"));
    let CoreType::Struct { fields: copy, .. } = &other else {
        unreachable!()
    };
    assert!(!std::sync::Arc::ptr_eq(fields, copy));
    assert_eq!(copy[0].ty, CoreType::Named("new.app.Value".into()));
    assert_eq!(serde_json::to_value(&ty).unwrap(), before);
}

#[test]
fn indexed_aliases_preserve_ambiguity_imports_and_shadowing_after_reuse() {
    let alias = |module: &str, body| Alias {
        module: module.into(),
        imports: vec![],
        params: vec![],
        body,
        recursive: false,
        resolved: Default::default(),
        record_pattern_keys: None,
    };
    let inventory = AliasInventory::new(HashMap::from([
        ("app.First.Value".into(), alias("app.First", CoreType::Int)),
        (
            "app.Second.Value".into(),
            alias("app.Second", CoreType::Bool),
        ),
        (
            "app.First.Wrapper".into(),
            alias("app.First", CoreType::Named("Value".into())),
        ),
    ]));
    let lookup = |name: &str, imports: &[String], parameters: &[String]| {
        let scope = AliasScope {
            inventory: &inventory,
            parameters,
            defer_inferred_constructors: false,
        };
        resolve(
            &CoreType::Named(name.into()),
            "client",
            imports,
            &scope,
            &mut HashSet::new(),
            true,
        )
    };
    assert_eq!(lookup("Value", &[], &[]), CoreType::Named("Value".into()));
    assert_eq!(lookup("Value", &["app.Second".into()], &[]), CoreType::Bool);
    for imports in [["app.First", "app.Second"], ["app.Second", "app.First"]] {
        assert_eq!(
            lookup("Value", &imports.map(String::from), &[]),
            CoreType::Named("Value".into())
        );
    }
    assert_eq!(lookup("First.Value", &[], &[]), CoreType::Int);
    assert_eq!(lookup("Wrapper", &[], &[]), CoreType::Int);
    assert_eq!(
        lookup("Wrapper", &[], &["Value".into()]),
        CoreType::Named("Value".into())
    );
    assert_eq!(lookup("Wrapper", &[], &[]), CoreType::Int);
}

#[test]
fn only_aliases_with_a_path_back_to_themselves_are_recursive() {
    let named = |name: &str| CoreType::Named(name.to_owned());
    let mut entries = HashMap::new();
    let mut insert = |module: &str, name: &str, body, params| {
        entries.insert(
            format!("{module}.{name}"),
            Alias {
                module: module.into(),
                imports: vec![],
                params,
                body,
                recursive: false,
                resolved: Default::default(),
                record_pattern_keys: None,
            },
        );
    };
    insert("left", "Node", named("right.Node"), vec![]);
    insert(
        "right",
        "Node",
        CoreType::List(Box::new(named("left.Node"))),
        vec![],
    );
    insert("app", "SelfLoop", named("SelfLoop"), vec![]);
    insert("app", "Shadow", named("Shadow"), vec!["Shadow".into()]);
    insert("app", "Ambiguous", named("Node"), vec![]);
    let mut previous = "left.Node".to_owned();
    for i in 0..384 {
        let name = format!("Via{i}");
        insert("app", &name, named(&previous), vec![]);
        previous = name;
    }
    let inventory = AliasInventory::new(entries);
    let recursive = inventory
        .entries
        .iter()
        .filter(|(_, alias)| alias.recursive)
        .map(|(name, _)| name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(
        recursive,
        HashSet::from(["left.Node", "right.Node", "app.SelfLoop"])
    );
}
