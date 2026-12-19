use super::*;
use crate::terlan_hir::ParamSignature;
use crate::terlan_syntax::span::Span;

#[test]
fn provider_local_aliases_keep_precedence_with_ambiguous_dependency_names() {
    let alias = |body| TypeAlias {
        params: Vec::new(),
        param_variance: Vec::new(),
        bounds: Vec::new(),
        body,
        constructor_param_names: Vec::new(),
        is_opaque: false,
    };
    let aliases = HashMap::from([
        (
            "provider.Wrapper".into(),
            alias(Type::Named {
                module: None,
                name: "Payload".into(),
                args: Vec::new(),
            }),
        ),
        ("provider.Payload".into(), alias(Type::Bool)),
        ("other.Payload".into(), alias(Type::Int)),
    ]);
    let ty = Type::Named {
        module: Some("provider".into()),
        name: "Wrapper".into(),
        args: Vec::new(),
    };
    assert_eq!(expand_interface_global_aliases(&ty, &aliases), Type::Bool);
}

#[test]
fn provider_local_opaque_identity_survives_ambiguous_dependency_names() {
    let alias = |body, is_opaque| TypeAlias {
        params: Vec::new(),
        param_variance: Vec::new(),
        bounds: Vec::new(),
        body,
        constructor_param_names: Vec::new(),
        is_opaque,
    };
    let stage = Type::Named {
        module: Some("provider.StageFailure".into()),
        name: "Stage".into(),
        args: Vec::new(),
    };
    let aliases = HashMap::from([
        (
            "provider.StageFailure.Failure".into(),
            alias(
                Type::Tuple(vec![
                    Type::LiteralAtom("stage_failure".into()),
                    Type::Named {
                        module: None,
                        name: "Stage".into(),
                        args: Vec::new(),
                    },
                ]),
                false,
            ),
        ),
        (
            "provider.StageFailure.Stage".into(),
            alias(stage.clone(), true),
        ),
        (
            "other.Stage.Stage".into(),
            alias(
                Type::Named {
                    module: Some("other.Stage".into()),
                    name: "Stage".into(),
                    args: Vec::new(),
                },
                true,
            ),
        ),
    ]);
    let failure = Type::Named {
        module: Some("provider.StageFailure".into()),
        name: "Failure".into(),
        args: Vec::new(),
    };

    assert_eq!(
        expand_interface_global_aliases(&failure, &aliases),
        Type::Tuple(vec![Type::LiteralAtom("stage_failure".into()), stage])
    );
}

#[test]
fn signature_expansion_preserves_generic_ids_and_dependency_environments() {
    let interface = ModuleInterface {
        module: "consumer".into(),
        ..Default::default()
    };
    let signature = FunctionSignature {
        name: "read".into(),
        generic_params: vec!["T".into()],
        params: Vec::new(),
        return_type: "provider.Wrapper[T]".into(),
        generic_bounds: Vec::new(),
        receiver_method: false,
        receiver_mutable: false,
        public: true,
        pure: true,
        docs: Vec::new(),
    };
    let aliases = HashMap::from([(
        "provider.Wrapper".into(),
        TypeAlias {
            params: vec![0],
            param_variance: Vec::new(),
            bounds: Vec::new(),
            constructor_param_names: Vec::new(),
            body: Type::List(Box::new(Type::Var(0))),
            is_opaque: false,
        },
    )]);
    let context = InterfaceSignatureContext::new(&interface, &aliases);
    assert_eq!(
        context.parse(&signature).unwrap().ret,
        Type::List(Box::new(Type::Var(0)))
    );
    let mut shifted = signature.clone();
    shifted.generic_params.insert(0, "Other".into());
    assert_eq!(
        context.parse(&shifted).unwrap().ret,
        Type::List(Box::new(Type::Var(1)))
    );
    assert_eq!(
        context.parse(&signature).unwrap().ret,
        Type::List(Box::new(Type::Var(0)))
    );
    let other_aliases = HashMap::from([(
        "provider.Wrapper".into(),
        TypeAlias {
            params: vec![0],
            param_variance: Vec::new(),
            bounds: Vec::new(),
            constructor_param_names: Vec::new(),
            body: Type::Bool,
            is_opaque: false,
        },
    )]);
    let other = InterfaceSignatureContext::new(&interface, &other_aliases);
    assert_eq!(other.parse(&signature).unwrap().ret, Type::Bool);
}

#[test]
fn constructor_generic_binder_shadows_global_alias() {
    let interface = ModuleInterface {
        module: "provider.GenericValue".into(),
        ..Default::default()
    };
    let signature = ConstructorSignature {
        parameter_bounds: Vec::new(),
        name: "GenericValue".into(),
        type_params: vec!["State".into()],
        params: vec![ParamSignature {
            name: "value".into(),
            annotation: "State".into(),
            is_mutable: false,
            default: None,
            default_text: None,
        }],
        vararg: None,
        return_type: "State".into(),
        body: "value".into(),
        min_arity: 1,
        varargs: false,
        public: true,
        docs: Vec::new(),
    };
    let aliases = HashMap::from([(
        "std.vm.Fault.State".into(),
        TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            constructor_param_names: Vec::new(),
            body: Type::LiteralAtom("fault_state".into()),
            is_opaque: false,
        },
    )]);

    let schemes = parse_interface_constructor_schemes(Some(&[signature]), &interface, &aliases)
        .expect("public constructor scheme");

    assert_eq!(schemes[0].fixed_params, vec![Type::Var(0)]);
    assert_eq!(schemes[0].ret, Type::Var(0));
}

#[test]
fn symbol_generic_ids_follow_declared_order() {
    let parameter = |name: &str, annotation: &str| ParamSignature {
        name: name.into(),
        annotation: annotation.into(),
        is_mutable: false,
        default: None,
        default_text: None,
    };
    let symbol = FunctionSymbol {
        name: "transition".into(),
        arity: 2,
        generic_params: vec!["State".into(), "Observation".into()],
        params: vec![
            parameter("observation", "Observation"),
            parameter("state", "State"),
        ],
        return_type: "State".into(),
        generic_bounds: Vec::new(),
        receiver_method: false,
        receiver_mutable: false,
        public: true,
        exported: true,
        pure: true,
        docs: Vec::new(),
        span: Span::new(0, 0),
    };

    let scheme = parse_symbol_scheme(&symbol).expect("generic symbol scheme");

    assert_eq!(scheme.params, vec![Type::Var(1), Type::Var(0)]);
    assert_eq!(scheme.ret, Type::Var(0));
}

/// A malformed parameter invalidates the complete imported callable. Dropping
/// only that parameter would silently change its arity and shift type identity.
#[test]
fn malformed_parameter_rejects_complete_function_scheme() {
    let parameter = |name: &str, annotation: &str| ParamSignature {
        name: name.into(),
        annotation: annotation.into(),
        is_mutable: false,
        default: None,
        default_text: None,
    };
    let symbol = FunctionSymbol {
        name: "broken".into(),
        arity: 2,
        generic_params: Vec::new(),
        params: vec![
            parameter("valid", "Int"),
            parameter("broken", "List[Int, String]"),
        ],
        return_type: "Int".into(),
        generic_bounds: Vec::new(),
        receiver_method: false,
        receiver_mutable: false,
        public: true,
        exported: true,
        pure: true,
        docs: Vec::new(),
        span: Span::new(0, 0),
    };
    assert!(parse_symbol_scheme(&symbol).is_none());

    let signature = FunctionSignature {
        name: symbol.name,
        generic_params: symbol.generic_params,
        params: symbol.params,
        return_type: symbol.return_type,
        generic_bounds: symbol.generic_bounds,
        receiver_method: false,
        receiver_mutable: false,
        public: true,
        pure: true,
        docs: Vec::new(),
    };
    let interface = ModuleInterface {
        module: "broken.Provider".into(),
        ..Default::default()
    };
    assert!(parse_interface_signature(&signature, &interface, &HashMap::new()).is_none());
}

/// Imported constructors must not replace malformed annotations with Dynamic.
#[test]
fn malformed_constructor_annotation_rejects_complete_scheme_list() {
    let signature = ConstructorSignature {
        parameter_bounds: Vec::new(),
        name: "Broken".into(),
        type_params: Vec::new(),
        params: vec![ParamSignature {
            name: "value".into(),
            annotation: "List[Int, String]".into(),
            is_mutable: false,
            default: None,
            default_text: None,
        }],
        vararg: None,
        return_type: "Int".into(),
        body: "value".into(),
        min_arity: 1,
        varargs: false,
        public: true,
        docs: Vec::new(),
    };
    let interface = ModuleInterface {
        module: "broken.Constructor".into(),
        ..Default::default()
    };

    assert!(
        parse_interface_constructor_schemes(Some(&[signature]), &interface, &HashMap::new(),)
            .is_none()
    );
}

/// Dropping one malformed alternative would silently narrow the imported union.
#[test]
fn malformed_union_variant_rejects_complete_alias() {
    let interface = ModuleInterface {
        module: "broken.Union".into(),
        public_types: ["Outcome".into()].into_iter().collect(),
        type_bodies: HashMap::from([(
            "Outcome".into(),
            vec!["Int".into(), "List[Int, String]".into()],
        )]),
        ..Default::default()
    };

    assert!(!interface_type_aliases(&interface).contains_key("Outcome"));
}

#[test]
fn provider_body_and_caller_argument_keep_distinct_payload_owners() {
    let payload = Type::Named {
        module: None,
        name: "Payload".into(),
        args: vec![],
    };
    let alias = |params, body| TypeAlias {
        params,
        body,
        param_variance: vec![],
        bounds: vec![],
        constructor_param_names: vec![],
        is_opaque: false,
    };
    let aliases = HashMap::from([
        (
            "provider.Pair".into(),
            alias(vec![0], Type::Tuple(vec![payload.clone(), Type::Var(0)])),
        ),
        ("provider.Payload".into(), alias(vec![], Type::Bool)),
    ]);
    let pair = |arg| Type::Named {
        module: Some("provider".into()),
        name: "Pair".into(),
        args: vec![arg],
    };
    let inner = Type::Tuple(vec![Type::Bool, payload.clone()]);
    assert_eq!(
        expand_resolved_aliases(&pair(pair(payload)), &aliases),
        Type::Tuple(vec![Type::Bool, inner])
    );
}
