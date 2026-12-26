use super::*;
use crate::compiler::native_ir::lowering_test_support::signature_payloads;
use crate::terlan_typeck::{CoreMapTypeField, CoreStructTypeField};

#[test]
fn imported_standard_string_and_primitive_share_generic_substitution() {
    let variable = CoreType::Named("Value".into());
    let parameters = vec!["Value".into()];
    for name in ["std.core.String", "std.core.String.String"] {
        for reversed in [false, true] {
            let named = CoreType::Named(name.into());
            let pair = if reversed {
                [CoreType::String, named]
            } else {
                [named, CoreType::String]
            };
            let mut substitution = HashMap::new();
            for concrete in pair {
                unify(&variable, &concrete, &parameters, &mut substitution).unwrap();
            }
            assert_eq!(substitution.get("Value"), Some(&CoreType::String));
            assert!(unify(&variable, &CoreType::Int, &parameters, &mut substitution).is_err());
            assert!(unify(
                &variable,
                &CoreType::Named("app.String".into()),
                &parameters,
                &mut substitution
            )
            .is_err());
        }
    }
}

#[test]
fn intersection_arguments_infer_a_consistent_specialization() {
    let application = |name: &str, args| CoreType::Apply {
        constructor: name.into(),
        args,
    };
    let config = |item| application("app.Config", vec![item]);
    let intersection =
        |left, right| application("std.js.Intersection.Intersection", vec![left, right]);
    let parameters = ["T".into()];
    let expected = config(CoreType::Named("T".into()));
    let string_config = config(CoreType::String);
    let bool_config = config(CoreType::Bool);
    let record = CoreType::Map(Vec::new());
    let mut substitution = HashMap::new();
    let compatible = intersection(
        string_config.clone(),
        intersection(record.clone(), string_config.clone()),
    );
    unify(&expected, &compatible, &parameters, &mut substitution).unwrap();
    assert_eq!(substitution["T"], CoreType::String);

    let ambiguous = intersection(intersection(string_config, record), bool_config);
    substitution.clear();
    let error = unify(&expected, &ambiguous, &parameters, &mut substitution).unwrap_err();
    assert!(error.contains("intersection operands infer different type arguments"));
    assert!(substitution.is_empty());
}

#[test]
fn checked_union_arguments_keep_the_established_specialization() {
    let parameters = ["T".into()];
    let undefined = CoreType::Named("std.js.Undefined.Undefined".into());
    let expected = CoreType::Union(vec![CoreType::String, CoreType::Bool, undefined]);
    let subset = CoreType::Union(vec![CoreType::Bool, CoreType::String]);
    assert_eq!(
        contextual_union_argument(expected.clone(), subset, &parameters),
        expected
    );
    assert_eq!(
        contextual_union_argument(expected.clone(), CoreType::String, &parameters),
        expected
    );
    assert_eq!(
        contextual_union_argument(expected, CoreType::Int, &parameters),
        CoreType::Int
    );
    let open = CoreType::Union(vec![CoreType::String, CoreType::Named("T".into())]);
    assert_eq!(
        contextual_union_argument(open, CoreType::String, &parameters),
        CoreType::String
    );
}

#[test]
fn specialization_matches_reordered_nested_concrete_union_arms() {
    let promise = |arms| CoreType::Apply {
        constructor: "std.js.Promise.Promise".into(),
        args: vec![CoreType::Union(arms)],
    };
    let expected = CoreType::Union(vec![
        CoreType::Bool,
        promise(vec![CoreType::String, CoreType::Bool]),
    ]);
    let mut substitution = HashMap::new();
    let parameters = ["Key".into()];
    assert!(unify(
        &expected,
        &promise(vec![CoreType::Bool, CoreType::String]),
        &parameters,
        &mut substitution,
    )
    .is_ok());
    assert!(unify(
        &expected,
        &promise(vec![CoreType::Bool, CoreType::Int]),
        &parameters,
        &mut substitution,
    )
    .is_err());
}

#[test]
fn callback_specialization_matches_qualified_core_unit() {
    let callback = |result: &str| CoreType::Arrow {
        params: vec![CoreType::Bool],
        return_type: Box::new(CoreType::Named(result.to_string())),
    };
    let mut substitution = HashMap::new();
    let template = callback("std.core.Unit");
    assert!(unify(&template, &callback("Unit"), &[], &mut substitution).is_ok());
    assert!(unify(&template, &callback("app.Unit"), &[], &mut substitution).is_err());
}

#[test]
fn variadic_javascript_factory_specialization_keeps_its_result() {
    let factory = CoreType::Arrow {
        params: vec![CoreType::String],
        return_type: Box::new(CoreType::Bool),
    };
    let signature = |domain: &str, result| CoreType::Apply {
        constructor: "std.js.Callable.VariadicFunction".into(),
        args: vec![CoreType::Named(format!("std.js.Callable.{domain}")), result],
    };
    let mut substitution = HashMap::new();
    let generic = signature("NeverArguments", CoreType::Named("Result".into()));
    unify(&generic, &factory, &["Result".into()], &mut substitution).unwrap();
    assert_eq!(substitution["Result"], CoreType::Bool);
    substitution.clear();
    unify(
        &CoreType::Union(vec![generic, CoreType::String]),
        &CoreType::Union(vec![CoreType::String, factory.clone()]),
        &["Result".into()],
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["Result"], CoreType::Bool);
    assert!(unify(
        &signature("AnyArguments", CoreType::Int),
        &factory,
        &[],
        &mut substitution
    )
    .is_err());
    assert!(unify(
        &signature("UnknownArguments", CoreType::Bool),
        &factory,
        &[],
        &mut substitution
    )
    .is_err());
}

#[test]
fn generic_js_callable_slot_preserves_its_declared_union() {
    let parameter = CoreType::Named("Field".into());
    let parameters = ["Field".into()];
    let signature = CoreType::Union(vec![
        CoreType::String,
        CoreType::Apply {
            constructor: "std.js.Callable.VariadicFunction".into(),
            args: vec![
                CoreType::Named("std.js.Callable.AnyArguments".into()),
                CoreType::Bool,
            ],
        },
    ]);
    let function = |result| CoreType::Arrow {
        params: vec![CoreType::String],
        return_type: Box::new(result),
    };
    let mut substitution = HashMap::from([("Field".into(), signature.clone())]);
    unify(
        &parameter,
        &function(CoreType::Bool),
        &parameters,
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["Field"], signature);
    assert!(unify(
        &parameter,
        &function(CoreType::Int),
        &parameters,
        &mut substitution
    )
    .is_err());
}

#[test]
fn repeated_generic_witness_accepts_recursive_nominal_and_struct_views() {
    let name = "app.Node".to_string();
    let nominal = CoreType::Named(name.clone());
    let structural = CoreType::Struct {
        name,
        fields: std::sync::Arc::from([CoreStructTypeField {
            name: "children".to_string(),
            ty: CoreType::List(Box::new(nominal.clone())),
            is_private: false,
        }]),
    };
    let mut substitution = HashMap::new();
    unify(
        &CoreType::Named("T".to_string()),
        &nominal,
        &["T".to_string()],
        &mut substitution,
    )
    .unwrap();
    unify(
        &CoreType::Named("T".to_string()),
        &structural,
        &["T".to_string()],
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["T"], nominal);
}

#[test]
fn repeated_generic_witness_accepts_public_default_nominal_path() {
    let nominal = CoreType::Named("app.Message".to_string());
    let structural = CoreType::Struct {
        name: "app.Message.Message".to_string(),
        fields: std::sync::Arc::from([CoreStructTypeField {
            name: "value".to_string(),
            ty: CoreType::Int,
            is_private: false,
        }]),
    };
    let mut substitution = HashMap::new();
    unify(
        &CoreType::Named("T".to_string()),
        &nominal,
        &["T".to_string()],
        &mut substitution,
    )
    .unwrap();
    unify(
        &CoreType::Named("T".to_string()),
        &structural,
        &["T".to_string()],
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["T"], nominal);
}

#[test]
fn repeated_generic_witness_refines_an_empty_list() {
    let parameter = CoreType::Named("T".to_string());
    let parameters = ["T".to_string()];
    let empty = CoreType::List(Box::new(CoreType::Never));
    let integers = CoreType::List(Box::new(CoreType::Int));
    let nominal_empty = CoreType::Apply {
        constructor: "std.collections.List.List".to_string(),
        args: vec![CoreType::Never],
    };
    let nominal_integers = CoreType::Apply {
        constructor: "std.collections.List.List".to_string(),
        args: vec![CoreType::Int],
    };

    let mut substitution = HashMap::new();
    unify(&parameter, &empty, &parameters, &mut substitution).unwrap();
    unify(
        &parameter,
        &nominal_integers,
        &parameters,
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["T"], nominal_integers);

    substitution.clear();
    unify(&parameter, &integers, &parameters, &mut substitution).unwrap();
    unify(&parameter, &nominal_empty, &parameters, &mut substitution).unwrap();
    assert_eq!(substitution["T"], integers);

    let custom = CoreType::Apply {
        constructor: "customer.List".into(),
        args: vec![CoreType::Int],
    };
    substitution.clear();
    unify(&parameter, &empty, &parameters, &mut substitution).unwrap();
    assert!(unify(&parameter, &custom, &parameters, &mut substitution).is_err());
}

#[test]
fn repeated_generic_witness_joins_a_narrowed_tuple_field() {
    let parameter = CoreType::Named("T".to_string());
    let parameters = ["T".to_string()];
    let command = |kind| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("command".to_string())),
            CoreTupleTypeElem::Field {
                name: "kind".to_string(),
                ty: kind,
            },
        ])
    };
    let broad = command(CoreType::Union(vec![
        CoreType::AtomLiteral("run".to_string()),
        CoreType::AtomLiteral("stop".to_string()),
    ]));
    let narrow = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("command".to_string())),
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("run".to_string())),
    ]);

    let mut substitution = HashMap::new();
    unify(&parameter, &broad, &parameters, &mut substitution).unwrap();
    unify(&parameter, &narrow, &parameters, &mut substitution).unwrap();
    assert_eq!(substitution["T"], broad);

    substitution.clear();
    unify(&parameter, &narrow, &parameters, &mut substitution).unwrap();
    unify(&parameter, &broad, &parameters, &mut substitution).unwrap();
    assert_eq!(substitution["T"], broad);
}

#[test]
fn unit_setup_has_one_generic_witness_in_both_argument_orders() {
    let parameter = CoreType::Named("Setup".into());
    let parameters = ["Setup".into()];
    let atom = CoreType::AtomLiteral("unit".into());
    let unit = CoreType::Named("Unit".into());
    for inputs in [[&atom, &unit], [&unit, &atom]] {
        let mut substitution = HashMap::new();
        for input in inputs {
            unify(&parameter, input, &parameters, &mut substitution).unwrap();
        }
        assert_eq!(substitution["Setup"], CoreType::unit());
        for other in [
            CoreType::Named("app.Unit".into()),
            CoreType::AtomLiteral("other".into()),
        ] {
            assert!(unify(&parameter, &other, &parameters, &mut substitution).is_err());
        }
    }
}

#[test]
fn intrinsic_bytes_preserve_the_declared_witness_without_matching_user_types() {
    let owner = CoreType::Named("std.vm.Bytes.Bytes".into());
    let parameters = ["T".to_owned()];
    let slot = CoreType::Named("T".into());
    let mut substitution = HashMap::from([("T".to_owned(), owner.clone())]);
    unify(
        &slot,
        &CoreType::Named("Bytes".into()),
        &parameters,
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["T"], owner);
    assert!(unify(
        &slot,
        &CoreType::Named("app.Bytes".into()),
        &parameters,
        &mut substitution
    )
    .is_err());
}

#[test]
fn atom_parameter_accepts_singletons_and_only_all_atom_unions() {
    let pending = CoreType::AtomLiteral("pending".into());
    let accepted = CoreType::AtomLiteral("accepted".into());
    let state = CoreType::Union(vec![pending.clone(), accepted.clone()]);
    let complete = CoreType::Union(vec![
        accepted.clone(),
        CoreType::AtomLiteral("expired".into()),
        pending.clone(),
    ]);
    let mixed = CoreType::Union(vec![pending.clone(), CoreType::Int]);
    let mut substitution = HashMap::new();
    let parameters = ["T".to_string()];
    for actual in [&pending, &state] {
        unify(&CoreType::Atom, actual, &parameters, &mut substitution).unwrap();
    }
    unify(&complete, &state, &parameters, &mut substitution).unwrap();
    for (expected, actual) in [
        (&state, &complete),
        (&complete, &mixed),
        (&CoreType::Atom, &mixed),
        (&CoreType::Atom, &CoreType::Int),
        (&accepted, &pending),
        (&accepted, &CoreType::Atom),
    ] {
        assert!(unify(expected, actual, &parameters, &mut substitution).is_err());
    }
    assert!(substitution.is_empty());
    unify(
        &CoreType::Named("T".into()),
        &pending,
        &parameters,
        &mut substitution,
    )
    .unwrap();
    assert_eq!(substitution["T"], pending);
}

#[test]
fn nested_option_aliases_keep_payload_inference_directional() {
    let node = |value| {
        CoreType::Map(vec![CoreMapTypeField {
            key: "related".into(),
            operator: ":".into(),
            readonly: false,
            value,
        }])
    };
    let option = |owner: &str, value| CoreType::Apply {
        constructor: owner.into(),
        args: vec![value],
    };
    let expanded = |tag: &str, ty| {
        CoreType::Union(vec![
            CoreType::AtomLiteral("none".into()),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.into())),
                CoreTupleTypeElem::Field {
                    name: "value".into(),
                    ty,
                },
            ]),
        ])
    };
    let parameter = CoreType::Named("Output".into());
    let params = ["Output".into()];
    for (left, right) in [
        (
            option("Option", parameter.clone()),
            expanded("some", CoreType::Int),
        ),
        (
            expanded("some", parameter.clone()),
            option("std.core.Option.Option", CoreType::Int),
        ),
    ] {
        let mut values = HashMap::new();
        unify(&node(left.clone()), &node(right), &params, &mut values).unwrap();
        assert_eq!(values["Output"], CoreType::Int);
        assert!(unify(
            &node(left),
            &node(expanded("some", CoreType::Bool)),
            &params,
            &mut values
        )
        .is_err());
        assert_eq!(values["Output"], CoreType::Int);
    }
    for (left, right) in [
        (
            option("foreign.Option", CoreType::Int),
            expanded("some", CoreType::Int),
        ),
        (
            option("Option", CoreType::Int),
            expanded("other", CoreType::Int),
        ),
        (
            option("Option", CoreType::Int),
            expanded("some", CoreType::String),
        ),
    ] {
        assert!(unify(&left, &right, &[], &mut HashMap::new()).is_err());
        assert!(unify(&right, &left, &[], &mut HashMap::new()).is_err());
    }
}

#[test]
fn option_argument_checks_variant_payload_and_owner() {
    let apply = |name: &str, value| CoreType::Apply {
        constructor: name.into(),
        args: vec![value],
    };
    let tuple = |name: &str, value| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral(name.into())),
            CoreTupleTypeElem::Type(value),
        ])
    };
    let option = apply("std.core.Option", CoreType::Int);
    let accepts = |expected: &CoreType, actual: CoreType| {
        unify(expected, &actual, &[], &mut HashMap::new()).is_ok()
    };
    assert!(accepts(&option, apply("Some", CoreType::Int)));
    assert!(accepts(&option, tuple("some", CoreType::Int)));
    assert!(accepts(&option, CoreType::AtomLiteral("none".into())));
    assert!(!accepts(&option, tuple("some", CoreType::String)));
    assert!(!accepts(&option, tuple("wrong", CoreType::Int)));
    assert!(!accepts(&option, apply("foreign.Some", CoreType::Int)));
    assert!(!accepts(
        &apply("foreign.Option", CoreType::Int),
        tuple("some", CoreType::Int)
    ));
    assert!(!accepts(&apply("Some", CoreType::Int), option.clone()));
}

#[test]
fn default_export_paths_preserve_the_trait_output_witness() {
    let bound = |name: &str, error| CoreType::Apply {
        constructor: "api.Read".into(),
        args: vec![CoreType::Named(name.into()), error],
    };
    let required = bound("input.Event", CoreType::Named("Failure".into()));
    let params = vec!["Failure".into()];
    let mut values = HashMap::new();
    assert!(unify(
        &required,
        &bound("other.Event.Event", CoreType::Int),
        &params,
        &mut values
    )
    .is_err());
    assert!(values.is_empty());
    unify(
        &required,
        &bound("input.Event.Event", CoreType::Int),
        &params,
        &mut values,
    )
    .unwrap();
    assert_eq!(values.get("Failure"), Some(&CoreType::Int));

    let record = |name: &str| CoreType::Struct {
        name: name.into(),
        fields: std::sync::Arc::from([]),
    };
    assert!(equivalent_resolved_types(
        &record("input.Event.Event"),
        &record("input.Event")
    ));
    assert!(!equivalent_resolved_types(
        &record("input.Event.Event"),
        &record("other.Event")
    ));
}

#[test]
fn applied_parameter_substitutes_constructor_and_payload_only_when_bound() {
    let applied = CoreType::Apply {
        constructor: "F".into(),
        args: vec![CoreType::Named("Value".into())],
    };
    let bindings = HashMap::from([
        ("F".into(), CoreType::Named("example.Box".into())),
        ("Value".into(), CoreType::Int),
    ]);
    assert!(contains_generic_parameter(&applied, &["F".into()]));
    assert_eq!(
        substitute(&applied, &["F".into(), "Value".into()], &bindings),
        CoreType::Apply {
            constructor: "example.Box".into(),
            args: vec![CoreType::Int],
        }
    );
    assert_eq!(
        substitute(&applied, &["Value".into()], &bindings),
        CoreType::Apply {
            constructor: "F".into(),
            args: vec![CoreType::Int],
        }
    );
}

#[test]
fn record_unification_binds_by_key_across_declaration_orders() {
    let field = |key: &str, value| CoreMapTypeField {
        key: key.into(),
        operator: ":".into(),
        readonly: false,
        value,
    };
    let machine = |fields| CoreType::Apply {
        constructor: "api.Machine".into(),
        args: vec![CoreType::Map(fields)],
    };
    let expected = machine(vec![
        field("data", CoreType::Named("Data".into())),
        field("state", CoreType::Named("State".into())),
    ]);
    let params = ["Data".into(), "State".into()];
    let data = field("data", CoreType::Int);
    let state = field("state", CoreType::String);
    let mut bindings = HashMap::new();
    for fields in [
        vec![state.clone(), data.clone()],
        vec![data.clone(), state.clone()],
    ] {
        unify(&expected, &machine(fields), &params, &mut bindings).unwrap();
        assert_eq!(bindings["Data"], CoreType::Int);
        assert_eq!(bindings["State"], CoreType::String);
    }

    let mut optional = data.clone();
    optional.operator = "?:".into();
    for fields in [
        vec![state.clone(), field("other", CoreType::Int)],
        vec![state.clone(), optional],
        vec![state.clone(), field("data", CoreType::Bool)],
        vec![state.clone(), state],
    ] {
        assert!(unify(&expected, &machine(fields), &params, &mut bindings.clone()).is_err());
    }
}

#[test]
fn inferred_constructor_retains_owner_and_fixed_prefix() {
    let application = |name: &str, args| CoreType::Apply {
        constructor: name.into(),
        args,
    };
    let expected = application("F", vec![CoreType::Named("T".into())]);
    let params = ["F".into(), "T".into()];
    let pair = |name, key| application(name, vec![key, CoreType::Int]);
    let actual = pair("left.Pair", CoreType::String);
    let mut bindings = HashMap::new();
    unify(&expected, &actual, &params, &mut bindings).unwrap();
    assert_eq!(substitute(&expected, &params, &bindings), actual);
    let original = bindings.clone();
    for invalid in [
        pair("right.Pair", CoreType::String),
        pair("left.Pair", CoreType::Bool),
        application("left.Pair", vec![CoreType::String, CoreType::Bool]),
        application("left.Pair", vec![]),
    ] {
        assert!(unify(&expected, &invalid, &params, &mut bindings).is_err());
        assert_eq!(bindings, original);
    }
    unify(
        &expected,
        &pair("left.Pair.Pair", CoreType::String),
        &params,
        &mut bindings,
    )
    .unwrap();
}

#[test]
fn union_search_stops_only_after_a_winning_arm() {
    let parameters = ["T".to_string(), "U".to_string()];
    let t = CoreType::Named("T".into());
    let u = CoreType::Named("U".into());
    for payload in signature_payloads() {
        let value = CoreType::Apply {
            constructor: "app.Box".into(),
            args: vec![payload],
        };
        let alias = CoreType::Named("app.Later".into());
        let choices = CoreType::Union(vec![t.clone(), value.clone(), alias.clone()]);
        let mut bindings = HashMap::new();
        let resolve = |ty: &CoreType| {
            assert_ne!(ty, &alias, "expanded a lower-priority arm");
            None
        };
        unify_with_aliases(&choices, &value, &parameters, &mut bindings, &resolve, 2).unwrap();
        assert!(bindings.is_empty(), "a generic arm displaced an exact arm");
        let tie = CoreType::Union(vec![t.clone(), u.clone()]);
        unify(&tie, &value, &parameters, &mut bindings).unwrap();
        assert_eq!(bindings, HashMap::from([("T".to_owned(), value.clone())]));
        bindings.insert("T".into(), CoreType::Never);
        unify_with_aliases(&choices, &value, &parameters, &mut bindings, &resolve, 2).unwrap();
        assert_eq!(bindings.get("T"), Some(&value));
        // A deferred sibling invalidates the input even if the first arm wins.
        let pending = CoreType::Union(vec![value.clone(), CoreType::Deferred]);
        assert!(unify(&pending, &value, &parameters, &mut bindings).is_err());
    }
}

#[test]
fn storage_retry_preserves_the_original_bindings_across_payloads() {
    use crate::compiler::native_ir::generic_specialization::templates::unify_with_storage;
    let parameters = ["T".to_string(), "U".to_string(), "F".to_string()];
    let pair = |a, b| CoreType::Tuple(vec![CoreTupleTypeElem::Type(a), CoreTupleTypeElem::Type(b)]);
    let template = pair(CoreType::Named("T".into()), CoreType::Bool);
    let storage = pair(CoreType::Named("U".into()), CoreType::String);
    let bindings = HashMap::from([("Outer".to_owned(), CoreType::Float)]);
    for payload in signature_payloads() {
        let value = CoreType::List(Box::new(payload));
        let actual = pair(value.clone(), CoreType::String);
        let found = unify_with_storage(&template, &actual, &parameters, &bindings, || {
            storage.clone()
        })
        .unwrap();
        assert_eq!(
            found,
            HashMap::from([
                ("Outer".into(), CoreType::Float),
                ("U".into(), value.clone())
            ])
        );
        assert!(
            unify_with_storage(&template, &actual, &parameters, &bindings, || template
                .clone())
            .is_err()
        );
        let applied = CoreType::Apply {
            constructor: "F".into(),
            args: vec![CoreType::Named("T".into())],
        };
        let result = unify_with_storage(&applied, &value, &parameters, &bindings, || {
            panic!("expanded a complete signature")
        })
        .unwrap();
        assert!(result.contains_key("T") && result.contains_key("F"));
        let partial =
            unify_with_storage(&applied, &CoreType::Never, &parameters, &bindings, || {
                CoreType::Named("U".into())
            })
            .unwrap();
        assert_eq!(partial.get("U"), Some(&CoreType::Never));
    }
}
