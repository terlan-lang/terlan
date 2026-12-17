use std::collections::HashMap;
use std::sync::Arc;

use crate::runtime::native_image::managed::ManagedFieldType;
use crate::terlan_hir::{
    checked_in_std_interfaces_for_module, resolve_syntax_module_output,
    resolve_syntax_module_output_with_interfaces,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{
    lower_syntax_module_output_to_core, type_check_syntax_module_output, CoreConstructorDecl,
    CoreConstructorImplementation, CoreExpr, CoreParam, CoreTupleTypeElem, CoreType,
};

use super::constructor_chain::lower_constructor_chains;
use super::constructors::{
    has_direct_source_layout, install_structural_type_layouts, native_constructor_layouts,
};
use super::expression::lower_expr_with_constructors;
use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeExpr, NativeModule, NativeType};

/// Collection field types must survive constructor argument suspension splitting.
#[test]
fn struct_collection_field_survives_a_later_yielding_constructor_argument() -> Result<(), String> {
    let syntax = parse_module_as_syntax_output(
        r#"
module fixture.CollectionState.
import std.collections.Map.
import std.vm.Process.
import std.collections.Map.

struct Event { value: Int }.
struct State { entries: Map[String, Event], marker: Int }.

yielded(): Int ->
    let _yielded = Process.yield_now();
    7.

pub make_state(): State ->
    State(entries = Map[String, Event](), marker = yielded()).
"#,
    )
    .map_err(|error| format!("{error:?}"))?;
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = NativeModule::lower_application(&[&core]).map_err(|error| error.to_string())?;
    assert!(modules
        .iter()
        .any(|module| !module.continuations.is_empty()));
    let object = emit_native_application_object("constructor_collection", &modules)
        .map_err(|error| error.to_string())?;
    assert!(!object.is_empty());
    Ok(())
}

#[test]
fn transparent_generic_variant_return_keeps_the_declared_union_layout() {
    let syntax = parse_module_as_syntax_output(
        r#"
module native_constructor_return.

import std.core.Option.{None, Some}.
import std.core.Option.Option.

pub classify(value: String): Option[String] ->
    if {
        value == "present" -> Some("selected");
        true -> Some("fallback")
    }.

pub selected(): Bool ->
    case classify("present") {
        Some(value) -> value == "selected";
        None -> false
    }.
"#,
    )
    .expect("parse transparent constructor return fixture");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = NativeModule::lower_application(&[&core]).expect("lower constructor return");
    let option_layouts = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|layout| {
            crate::runtime::native_image::managed::decode_aggregate_layout(layout)
                .expect("decode Option[String] layout")
        })
        .filter(|layout| matches!(layout.variant_name(), Some("None" | "Some")))
        .collect::<Vec<_>>();
    assert!(!option_layouts.is_empty());
    assert!(
        option_layouts
            .iter()
            .all(|layout| layout.canonical_type() == "Apply(Option;String)"),
        "constructors={:#?}; layouts={option_layouts:#?}",
        core.constructors
    );
    let export_id = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "selected")
        .expect("selected export")
        .export_id;
    let object = emit_native_application_object("native_constructor_return", &modules)
        .expect("emit constructor return object");

    assert_managed_native_object_invocations(
        "native-constructor-return",
        &modules,
        &object,
        &[NativeObjectInvocation {
            export_id,
            arguments: Vec::new(),
            expected_status: status::OK,
            expected_result: Some(1),
        }],
    );
}

#[test]
fn explicit_struct_constructor_uses_the_nominal_record_layout() {
    let syntax = parse_module_as_syntax_output(
        r#"
module explicit_struct_constructor_layout.

import std.collections.List.

pub struct Board {
    rows: List[Int],
}.

pub constructor Board {
    (rows: List[Int]): Board ->
        Board {rows: rows}
}.

pub make(): Board ->
    Board(List(1, 2, 3)).

pub rows(board: Board): List[Int] ->
    board.rows.
"#,
    )
    .expect("parse explicit struct constructor fixture");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules =
        NativeModule::lower_application(&[&core]).expect("lower explicit struct constructor");

    emit_native_application_object("explicit_struct_constructor_layout", &modules)
        .expect("emit explicit struct constructor object");
}

/// Builds one fixed constructor declaration for a shared `Result[Int, Int]` union.
fn declaration(name: &str, parameter: &str) -> CoreConstructorDecl {
    CoreConstructorDecl {
        name: name.to_owned(),
        implementation: None,
        physical_body: None,
        public: true,
        min_arity: 1,
        params: vec![CoreParam {
            name: parameter.to_owned(),
            ty: "Int".to_owned(),
            core_ty: Some(CoreType::Int),
        }],
        vararg: None,
        return_type: "Result[Int, Int]".to_owned(),
        core_return_type: Some(CoreType::Apply {
            constructor: "Result".to_owned(),
            args: vec![CoreType::Int, CoreType::Int],
        }),
    }
}

fn forwarding_source_declaration(
    name: &str,
    params: Vec<CoreParam>,
    body: CoreExpr,
    return_type: CoreType,
) -> CoreConstructorDecl {
    CoreConstructorDecl {
        implementation: Some(CoreConstructorImplementation {
            function: format!("$constructor_{name}"),
            generic_params: Vec::new(),
            defaults: vec![None; params.len()],
        }),
        physical_body: Some(body),
        name: name.to_string(),
        public: true,
        min_arity: params.len(),
        params,
        vararg: None,
        return_type: return_type.contract_text(),
        core_return_type: Some(return_type),
    }
}

#[test]
fn forwarding_source_layouts_follow_semantic_union_order() {
    let union = CoreType::Union(vec![
        CoreType::AtomLiteral("zeta".to_string()),
        CoreType::AtomLiteral("alpha".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("payload".to_string())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("named_payload".to_string())),
            CoreTupleTypeElem::Field {
                name: "reason".to_string(),
                ty: CoreType::Int,
            },
        ]),
    ]);
    let reason = CoreParam {
        name: "reason".to_string(),
        ty: "Int".to_string(),
        core_ty: Some(CoreType::Int),
    };
    let declarations = vec![
        forwarding_source_declaration(
            "Alpha",
            Vec::new(),
            CoreExpr::Atom("alpha".to_string()),
            union.clone(),
        ),
        forwarding_source_declaration(
            "Payload",
            vec![reason.clone()],
            CoreExpr::Tuple(vec![
                CoreExpr::Atom("payload".to_string()),
                CoreExpr::Var("reason".to_string()),
            ]),
            union.clone(),
        ),
        forwarding_source_declaration(
            "Zeta",
            Vec::new(),
            CoreExpr::Cast {
                expr: Box::new(CoreExpr::Atom("zeta".to_string())),
                target_type: union.clone(),
            },
            union.clone(),
        ),
        forwarding_source_declaration(
            "NamedPayload",
            vec![reason.clone()],
            CoreExpr::Tuple(vec![
                CoreExpr::Atom("named_payload".to_string()),
                CoreExpr::Var("reason".to_string()),
            ]),
            union.clone(),
        ),
    ];
    assert!(declarations.iter().all(has_direct_source_layout));
    let mut layouts =
        native_constructor_layouts(&[("forwarding", declarations.as_slice())], "forwarding")
            .expect("forwarding constructor layouts");
    assert_eq!(
        layouts[&("Zeta".to_string(), 0)].descriptor.discriminant(),
        Some(0)
    );
    assert_eq!(
        layouts[&("Alpha".to_string(), 0)].descriptor.discriminant(),
        Some(1)
    );
    assert_eq!(
        layouts[&("Payload".to_string(), 1)]
            .descriptor
            .discriminant(),
        Some(2)
    );
    assert_eq!(
        layouts[&("NamedPayload".to_string(), 1)]
            .descriptor
            .discriminant(),
        Some(3)
    );
    assert_eq!(
        layouts[&("NamedPayload".to_string(), 1)]
            .descriptor
            .variant_name(),
        Some("Named_payload")
    );
    assert_eq!(
        layouts[&("Payload".to_string(), 1)].descriptor.fields()[0].name(),
        None
    );
    assert_eq!(
        layouts[&("NamedPayload".to_string(), 1)]
            .descriptor
            .fields()[0]
            .name(),
        Some("reason")
    );
    assert!(layouts
        .values()
        .all(|layout| layout.descriptor.variant_count() == Some(4)));

    let before = layouts.len();
    install_structural_type_layouts([&union], &mut layouts)
        .expect("complete constructor union suppresses structural duplicates");
    assert_eq!(layouts.len(), before);

    let mut rejected = declarations[1].clone();
    rejected.physical_body = Some(CoreExpr::Tuple(vec![
        CoreExpr::Atom("payload".to_string()),
        CoreExpr::Int(1),
    ]));
    assert!(!has_direct_source_layout(&rejected));
    rejected.physical_body = None;
    assert!(!has_direct_source_layout(&rejected));
    rejected = declarations[1].clone();
    rejected.min_arity = 0;
    assert!(!has_direct_source_layout(&rejected));
    rejected = declarations[1].clone();
    rejected.vararg = Some(reason.clone());
    assert!(!has_direct_source_layout(&rejected));
    rejected = declarations[1].clone();
    rejected.implementation.as_mut().unwrap().defaults[0] = Some("default".to_string());
    assert!(!has_direct_source_layout(&rejected));
    rejected = declarations[1].clone();
    rejected
        .implementation
        .as_mut()
        .unwrap()
        .generic_params
        .push("Reason".to_string());
    assert!(!has_direct_source_layout(&rejected));
    assert!(!has_direct_source_layout(&declaration(
        "LayoutOnly",
        "value"
    )));

    let atom_union = CoreType::Union(vec![
        CoreType::AtomLiteral("enabled".to_string()),
        CoreType::AtomLiteral("disabled".to_string()),
    ]);
    let atom_only = forwarding_source_declaration(
        "Enabled",
        Vec::new(),
        CoreExpr::Atom("enabled".to_string()),
        atom_union,
    );
    assert!(!has_direct_source_layout(&atom_only));

    let tuple = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("framed".to_string())),
        CoreTupleTypeElem::Type(CoreType::Int),
    ]);
    let tuple_only = forwarding_source_declaration(
        "Wrap",
        vec![reason.clone()],
        CoreExpr::Tuple(vec![
            CoreExpr::Atom("framed".to_string()),
            CoreExpr::Var("reason".to_string()),
        ]),
        tuple,
    );
    assert!(!has_direct_source_layout(&tuple_only));

    let unknown = forwarding_source_declaration(
        "Unknown",
        Vec::new(),
        CoreExpr::Atom("unknown".to_string()),
        union,
    );
    assert!(!has_direct_source_layout(&unknown));
    assert!(
        native_constructor_layouts(&[("forwarding", &[unknown])], "forwarding")
            .expect("unknown physical variant is excluded")
            .is_empty()
    );
}

#[test]
fn fixed_constructor_calls_lower_to_canonical_managed_native_ir() {
    let declarations = vec![declaration("Ok", "value"), declaration("Error", "reason")];
    let modules = [("result", declarations.as_slice())];
    let layouts = native_constructor_layouts(&modules, "result").expect("constructor layouts");
    let call = CoreExpr::ConstructorCall {
        type_args: Vec::new(),
        constructor: "Ok".to_owned(),
        constructor_identity: Some("result.Ok".to_owned()),
        args: vec![CoreExpr::Int(42)],
    };
    let lowered = lower_expr_with_constructors(
        &call,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &layouts,
    )
    .expect("constructor lowering");

    let NativeExpr::Construct {
        descriptor,
        encoded_layout,
        fields,
    } = lowered
    else {
        panic!("expected managed constructor NativeIR");
    };
    assert_eq!(descriptor.discriminant(), Some(1));
    assert_eq!(descriptor.variant_count(), Some(2));
    assert_eq!(descriptor.fields()[0].name(), Some("value"));
    assert_eq!(descriptor.fields()[0].field_type(), ManagedFieldType::Int);
    assert_eq!(fields, vec![NativeExpr::Int(42)]);
    assert_eq!(
        crate::runtime::native_image::managed::decode_aggregate_layout(&encoded_layout)
            .expect("encoded NativeIR layout"),
        *descriptor
    );
    assert!(matches!(
        layouts
            .get(&("Ok".to_owned(), 1))
            .map(|layout| layout.result),
        Some(NativeType::ManagedRef(_))
    ));
}

#[test]
fn constructor_layouts_are_stable_across_declaration_order() {
    let forward = vec![declaration("Ok", "value"), declaration("Error", "reason")];
    let reverse = vec![declaration("Error", "reason"), declaration("Ok", "value")];
    let first = native_constructor_layouts(&[("result", forward.as_slice())], "consumer")
        .expect("forward layouts");
    let second = native_constructor_layouts(&[("result", reverse.as_slice())], "consumer")
        .expect("reverse layouts");

    assert_eq!(first, second);
    assert!(!first.contains_key(&("Ok".to_owned(), 1)));
    assert!(first.contains_key(&("result.Ok".to_owned(), 1)));
}

/// Verifies explicit transparent-record constructors retain nominal identity.
///
/// Imported signatures carry a record's module-qualified name while its
/// visible body carries the full structural shape. Both forms must lower to
/// one semantic ID so record values survive native suspension boundaries.
#[test]
fn transparent_record_constructor_uses_qualified_nominal_semantic_identity() {
    let canonical = "std.range.Range.Range";
    let declaration = CoreConstructorDecl {
        name: "Range".to_owned(),
        implementation: None,
        physical_body: None,
        public: true,
        min_arity: 4,
        params: vec![
            CoreParam {
                name: "start".to_owned(),
                ty: "Int".to_owned(),
                core_ty: Some(CoreType::Int),
            },
            CoreParam {
                name: "stop".to_owned(),
                ty: "Int".to_owned(),
                core_ty: Some(CoreType::Int),
            },
            CoreParam {
                name: "step".to_owned(),
                ty: "Int".to_owned(),
                core_ty: Some(CoreType::Int),
            },
            CoreParam {
                name: "inclusive".to_owned(),
                ty: "Bool".to_owned(),
                core_ty: Some(CoreType::Bool),
            },
        ],
        vararg: None,
        return_type: "Range".to_owned(),
        core_return_type: Some(CoreType::Struct {
            name: canonical.to_owned(),
            fields: std::sync::Arc::from([
                crate::terlan_typeck::CoreStructTypeField {
                    name: "start".to_owned(),
                    ty: CoreType::Int,
                    is_private: false,
                },
                crate::terlan_typeck::CoreStructTypeField {
                    name: "stop".to_owned(),
                    ty: CoreType::Int,
                    is_private: false,
                },
                crate::terlan_typeck::CoreStructTypeField {
                    name: "step".to_owned(),
                    ty: CoreType::Int,
                    is_private: false,
                },
                crate::terlan_typeck::CoreStructTypeField {
                    name: "inclusive".to_owned(),
                    ty: CoreType::Bool,
                    is_private: false,
                },
            ]),
        }),
    };

    let layouts = native_constructor_layouts(
        &[("std.range.Range", std::slice::from_ref(&declaration))],
        "consumer",
    )
    .expect("transparent record constructor layout");
    let layout = &layouts[&("std.range.Range.Range".to_owned(), 4)];
    let semantic_contract = format!("Named({canonical})");
    let expected =
        crate::runtime::native_image::managed::SemanticTypeId::from_canonical(&semantic_contract)
            .expect("nominal semantic");

    assert_eq!(layout.descriptor.canonical_type(), semantic_contract);
    assert_eq!(layout.descriptor.discriminant(), None);
    assert_eq!(layout.result, NativeType::ManagedRef(expected));
    assert_eq!(layout.descriptor.managed().semantic_id(), expected);
}

#[test]
fn unresolved_and_vararg_constructors_are_rejected_without_partial_lowering() {
    let mut vararg = declaration("Many", "first");
    vararg.vararg = Some(CoreParam {
        name: "rest".to_owned(),
        ty: "Int".to_owned(),
        core_ty: Some(CoreType::Int),
    });
    let layouts = native_constructor_layouts(
        &[("result", &[declaration("Ok", "value"), vararg])],
        "result",
    )
    .expect("vararg declaration inventory");
    assert!(layouts.is_empty());

    let call = CoreExpr::ConstructorCall {
        type_args: Vec::new(),
        constructor: "Missing".to_owned(),
        constructor_identity: None,
        args: vec![CoreExpr::Int(1)],
    };
    let error = lower_expr_with_constructors(
        &call,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &layouts,
    )
    .expect_err("unknown constructor must fail");
    assert!(error.contains("fixed constructor `Missing/1` has no native layout"));
}

#[test]
fn constructor_lowering_rejects_a_field_that_disagrees_with_checked_layout() {
    let declarations = vec![declaration("Ok", "value"), declaration("Error", "reason")];
    let layouts = native_constructor_layouts(&[("result", declarations.as_slice())], "result")
        .expect("constructor layouts");
    let call = CoreExpr::ConstructorCall {
        type_args: Vec::new(),
        constructor: "Ok".to_owned(),
        constructor_identity: Some("result.Ok".to_owned()),
        args: vec![CoreExpr::Atom("true".to_owned())],
    };
    let error = lower_expr_with_constructors(
        &call,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &layouts,
    )
    .expect_err("field type mismatch must fail");

    assert!(
        error.starts_with("error[native_ir.collection_value]"),
        "{error}"
    );
    assert!(error.contains("expected Int"), "{error}");
    assert!(error.contains("found Bool"), "{error}");
}

#[test]
fn structural_string_option_uses_the_intrinsic_semantic_identity() {
    let option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
            CoreTupleTypeElem::Type(CoreType::String),
        ]),
    ]);
    let mut layouts = super::NativeConstructorLayouts::new();

    install_structural_type_layouts([&option], &mut layouts)
        .expect("install structural Option[String] layouts");

    let variants = layouts
        .iter()
        .filter(|((identity, _), _)| identity.starts_with("$structural.Apply(Option;String)."))
        .map(|(_, layout)| layout)
        .collect::<Vec<_>>();
    assert_eq!(variants.len(), 2);
    assert!(variants.iter().all(|layout| {
        layout.descriptor.canonical_type() == "Apply(Option;String)"
            && layout.result == NativeType::ManagedRef(layout.descriptor.managed().semantic_id())
    }));

    let inventoried = super::aggregate_types::managed_aggregate_layouts([&option])
        .expect("inventory structural Option[String] layouts")
        .into_iter()
        .map(|layout| {
            crate::runtime::native_image::managed::decode_aggregate_layout(&layout)
                .expect("decode inventoried Option[String] layout")
        })
        .collect::<Vec<_>>();
    assert_eq!(inventoried.len(), 2);
    assert!(inventoried
        .iter()
        .all(|layout| layout.canonical_type() == "Apply(Option;String)"));
    assert!(inventoried.iter().any(|layout| {
        layout.variant_name() == Some("Some") && layout.fields()[0].name() == Some("value")
    }));
}

#[test]
fn checked_tuple_alias_constructor_preserves_its_explicit_tag() {
    let target = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("css_rule".to_string())),
        CoreTupleTypeElem::Field {
            name: "selector".to_string(),
            ty: CoreType::Int,
        },
        CoreTupleTypeElem::Field {
            name: "style".to_string(),
            ty: CoreType::Int,
        },
    ]);
    let call = CoreExpr::ConstructorCall {
        type_args: vec![CoreType::Int],
        constructor: "Rule".to_string(),
        constructor_identity: Some("std.css.Stylesheet.Rule".to_string()),
        args: vec![CoreExpr::Int(1), CoreExpr::Int(7)],
    };

    let lowered = super::constructors::lower_structural_constructor_call(
        &call,
        &target,
        &Default::default(),
        |field, expected| {
            let CoreExpr::Int(value) = field else {
                panic!("unexpected field {field:?}")
            };
            let lowered = NativeExpr::Int(*value);
            let ty = super::native_type(Some(expected), &expected.contract_text())
                .expect("native field type");
            Ok((lowered, ty))
        },
    )
    .expect("lower checked tuple alias")
    .expect("tuple alias constructor");

    let NativeExpr::Construct {
        descriptor, fields, ..
    } = lowered
    else {
        panic!("expected managed tuple construction")
    };
    assert_eq!(descriptor.canonical_type(), target.contract_text());
    assert_eq!(descriptor.variant_name(), None);
    assert_eq!(descriptor.discriminant(), None);
    assert_eq!(
        fields,
        vec![
            NativeExpr::AtomLiteral(Arc::from("css_rule")),
            NativeExpr::Int(1),
            NativeExpr::Int(7),
        ]
    );
}

#[test]
fn imported_generic_tuple_alias_constructor_lowers_after_specialization() {
    super::source_constructor_test::check_sources(&[
        r#"
module fixture.App.

import fixture.Stylesheet.{rule}.
import fixture.Stylesheet.{Rule}.

pub struct Style { width: Int }.

pub check(): Bool ->
    case rule("main", Style { width: 7 }) {
        {_tag, selector, style} -> selector == "main" and style.width == 7
    }.
"#,
        r#"
module fixture.Stylesheet.

pub type Rule[T] = {Atom["css_rule"], selector: String, style: T}.

pub rule[T](selector: String, style: T): Rule[T] ->
    Rule(selector, style).
"#,
    ]);
}

#[test]
fn constructor_chain_is_eliminated_before_native_admission() {
    let syntax = parse_module_as_syntax_output(
        "module constructor_chain_native.\n\n\
         pub constructor User {\n\
             (id: Int): Dynamic -> id\n\
         }.\n\n\
         pub make(id: Int): Dynamic ->\n\
             User(id) with Admin { id: id }.\n",
    )
    .expect("parse constructor-chain source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let mut core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let original = core
        .functions
        .iter()
        .find(|function| function.name == "make")
        .and_then(|function| function.clauses[0].body.core_expr.as_ref())
        .expect("constructor-chain body");
    assert!(matches!(original, CoreExpr::ConstructorChain { .. }));

    lower_constructor_chains(&mut core);

    let rewritten = core
        .functions
        .iter()
        .find(|function| function.name == "make")
        .and_then(|function| function.clauses[0].body.core_expr.as_ref())
        .expect("rewritten constructor-chain body");
    let CoreExpr::Let { bindings, body } = rewritten else {
        panic!("constructor chain survived mandatory rewrite")
    };
    assert!(matches!(
        bindings.as_slice(),
        [crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::ConstructorCall {
                constructor,
                constructor_identity: Some(identity),
                ..
            },
        }] if name == "$native_constructor_chain_0"
            && constructor == "User"
            && identity == "User"
    ));
    assert!(matches!(body.as_ref(), CoreExpr::RecordConstruct { name, .. } if name == "Admin"));
}

#[test]
fn imported_default_struct_calls_use_the_provider_layout() {
    let provider = parse_module_as_syntax_output(
        "module app.Entry. pub struct Entry { key: Int, flag: Bool }.",
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&provider).module;
    let provider_core = lower_syntax_module_output_to_core(&provider, &resolved);
    let interfaces = HashMap::from([(provider.module_name.clone(), resolved.interface)]);
    for (import, name) in [
        ("app.Entry", "Entry"),
        ("app.Entry.{Entry as Item}", "Item"),
    ] {
        let consumer = parse_module_as_syntax_output(&format!(
            "module app.Client. import {import}. pub read(): Int -> let value = {name}(flag = true, key = 7); value.key."
        )).unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
        let diagnostics = type_check_syntax_module_output(&consumer, &resolved);
        assert!(diagnostics.is_empty(), "{import}: {diagnostics:?}");
        let consumer_core = lower_syntax_module_output_to_core(&consumer, &resolved);
        let modules = NativeModule::lower_application(&[&provider_core, &consumer_core])
            .unwrap_or_else(|error| panic!("{import}: {error}"));
        let object = emit_native_application_object("imported_default_fields", &modules).unwrap();
        assert!(!object.is_empty());
    }
}
