use super::*;
use crate::terlan_typeck::{CoreMapTypeField, CoreStructTypeField, CoreTupleTypeElem};

fn field(name: &str, ty: CoreType) -> CoreStructTypeField {
    CoreStructTypeField {
        name: name.into(),
        ty,
        is_private: false,
    }
}

#[test]
fn nominal_field_projection_substitutes_generic_arguments() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Batch".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Batch".into(),
            params: vec!["State".into()],
            body: CoreType::Struct {
                name: "app.Batch".into(),
                fields: vec![field(
                    "state",
                    CoreType::Apply {
                        constructor: "app.State".into(),
                        args: vec![CoreType::Named("State".into())],
                    },
                )],
            },
        },
    );
    assert_eq!(
        templates.field_type(
            &CoreType::Apply {
                constructor: "Batch".into(),
                args: vec![CoreType::Int],
            },
            "state",
            "app",
        ),
        Some(CoreType::Apply {
            constructor: "app.State".into(),
            args: vec![CoreType::Int],
        })
    );
}

#[test]
fn structural_type_substitutes_generic_alias_arguments() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Envelope".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Envelope".into(),
            params: vec!["Message".into()],
            body: CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("envelope".into())),
                CoreTupleTypeElem::Type(CoreType::Named("Message".into())),
            ]),
        },
    );
    assert_eq!(
        templates.structural_type(
            &CoreType::Apply {
                constructor: "Envelope".into(),
                args: vec![CoreType::Int],
            },
            "app",
        ),
        Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("envelope".into())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]))
    );
}

#[test]
fn structural_constructor_preserves_declared_union_width() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Kind".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Kind".into(),
            params: vec![],
            body: CoreType::Union(vec![
                CoreType::AtomLiteral("read".into()),
                CoreType::AtomLiteral("write".into()),
            ]),
        },
    );
    templates.nominal_types.insert(
        "app.Reply".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Reply".into(),
            params: vec!["Value".into()],
            body: CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("reply".into())),
                CoreTupleTypeElem::Type(CoreType::Named("Value".into())),
            ]),
        },
    );
    templates.nominal_types.insert(
        "app.Command".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Command".into(),
            params: vec!["Value".into()],
            body: CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("command".into())),
                CoreTupleTypeElem::Field {
                    name: "kind".into(),
                    ty: CoreType::Named("Kind".into()),
                },
                CoreTupleTypeElem::Field {
                    name: "value".into(),
                    ty: CoreType::Named("Value".into()),
                },
                CoreTupleTypeElem::Field {
                    name: "reply".into(),
                    ty: CoreType::Apply {
                        constructor: "Reply".into(),
                        args: vec![CoreType::Named("Value".into())],
                    },
                },
            ]),
        },
    );
    assert_eq!(
        templates.structural_constructor_type(
            "Command",
            &[
                CoreType::AtomLiteral("read".into()),
                CoreType::Int,
                CoreType::Tuple(vec![
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral("reply".into())),
                    CoreTupleTypeElem::Type(CoreType::Int),
                ]),
            ],
            "consumer",
        ),
        Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("command".into())),
            CoreTupleTypeElem::Field {
                name: "kind".into(),
                ty: CoreType::Union(vec![
                    CoreType::AtomLiteral("read".into()),
                    CoreType::AtomLiteral("write".into()),
                ]),
            },
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: CoreType::Int,
            },
            CoreTupleTypeElem::Field {
                name: "reply".into(),
                ty: CoreType::Tuple(vec![
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral("reply".into())),
                    CoreTupleTypeElem::Type(CoreType::Int),
                ]),
            },
        ]))
    );
}

#[test]
fn nominal_field_projection_handles_concrete_and_invalid_types() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Execution".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Execution".into(),
            params: vec![],
            body: CoreType::Struct {
                name: "app.Execution".into(),
                fields: vec![field("sequence", CoreType::Int)],
            },
        },
    );
    templates.nominal_types.insert(
        "app.Cycle".into(),
        NominalTypeTemplate {
            owner: "app".into(),
            identity: "app.Cycle".into(),
            params: vec![],
            body: CoreType::Named("Cycle".into()),
        },
    );
    assert_eq!(
        templates.field_type(&CoreType::Named("app.Execution".into()), "sequence", "app"),
        Some(CoreType::Int)
    );
    for ty in [
        CoreType::Int,
        CoreType::Named("Missing".into()),
        CoreType::Named("Cycle".into()),
        CoreType::Apply {
            constructor: "app.Execution".into(),
            args: vec![CoreType::Int],
        },
    ] {
        assert_eq!(templates.field_type(&ty, "sequence", "app"), None);
    }
}

#[test]
fn structural_field_projection_covers_records_products_and_maps() {
    let templates = CallableTemplates::default();
    let product = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::String),
        CoreTupleTypeElem::Field {
            name: "count".into(),
            ty: CoreType::Int,
        },
    ]);
    let record = CoreType::Struct {
        name: "app.Record".into(),
        fields: vec![field("enabled", CoreType::Bool)],
    };
    let map = CoreType::Map(vec![CoreMapTypeField {
        key: "label".into(),
        operator: ":".into(),
        value: CoreType::String,
    }]);
    for (ty, name, expected) in [
        (product, "count", Some(CoreType::Int)),
        (record, "enabled", Some(CoreType::Bool)),
        (map, "label", Some(CoreType::String)),
    ] {
        assert_eq!(templates.field_type(&ty, name, "app"), expected);
        assert_eq!(templates.field_type(&ty, "missing", "app"), None);
    }
}

#[test]
fn generic_bound_refinement_uses_known_provider_arguments() {
    let mut templates = CallableTemplates::default();
    templates.conformances.insert(
        "Lookup".into(),
        vec![nominal_parameters::GenericConformance {
            instance: CoreType::Apply {
                constructor: "Lookup".into(),
                args: vec![
                    CoreType::Apply {
                        constructor: "Provider".into(),
                        args: vec![CoreType::Named("Item".into())],
                    },
                    CoreType::Named("Item".into()),
                    CoreType::Int,
                ],
            },
            generic_params: vec!["Item".into()],
        }],
    );
    let function = crate::terlan_typeck::CoreFunction {
        name: "resolve".into(),
        receiver_method: false,
        receiver_mutable: false,
        receiver_command: false,
        source: None,
        trait_method: None,
        arity: 1,
        public: true,
        generic_params: vec!["Owner".into(), "Value".into(), "Failure".into()],
        generic_bounds: vec![CoreType::Apply {
            constructor: "Lookup".into(),
            args: vec![
                CoreType::Named("Owner".into()),
                CoreType::Named("Value".into()),
                CoreType::Named("Failure".into()),
            ],
        }],
        native_operation: None,
        params: Vec::new(),
        return_type: "Result[Value, Failure]".into(),
        core_return_type: None,
        clauses: Vec::new(),
    };
    let mut substitution = HashMap::from([(
        "Owner".into(),
        CoreType::Apply {
            constructor: "Provider".into(),
            args: vec![CoreType::String],
        },
    )]);

    templates.refine_generic_bounds(&function, &mut substitution);

    assert_eq!(substitution.get("Value"), Some(&CoreType::String));
    assert_eq!(substitution.get("Failure"), Some(&CoreType::Int));
}
