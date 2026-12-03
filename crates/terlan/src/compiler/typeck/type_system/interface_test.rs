use super::*;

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
