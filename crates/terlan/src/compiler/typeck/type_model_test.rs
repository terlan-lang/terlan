use std::collections::{HashMap, HashSet};

use super::test_support::{check_syntax_output, check_syntax_output_with_std_interfaces};
use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output, syntax_module_output_to_interface, ImportedItem, ModuleInterface,
    ResolvedModule, StructFieldSignature, TypeVisibility,
};
use crate::terlan_syntax::{parse_module_as_syntax_output, Span};

#[test]
fn unit_in_a_variant_is_independent_of_the_union_parameter() {
    let source = r#"
module example.Choice.
pub type Stopped = {Atom["stopped"], marker: Unit}.
pub type Ready[T] = {Atom["ready"], value: T}.
pub type Choice[T] = Ready[T] | Stopped.
pub stop[T](): Choice[T] -> Stopped(Unit).
"#;
    let errors = check_syntax_output(source);
    assert!(errors.is_empty(), "{errors:#?}");
    let invalid = source.replace("Stopped(Unit)", "Stopped(42)");
    assert!(!check_syntax_output(&invalid).is_empty());
}

#[test]
fn bare_builtin_struct_conflict_is_reported_once_at_the_declaration() {
    for name in ["Term", "Int"] {
        let source = format!(
            "module tests.Collision. struct {name} {{ amount: Int }}. pub value(t: {name}): Int -> t.amount + t.amount."
        );
        let module = parse_module_as_syntax_output(&source).expect("parse struct");
        let diagnostics = check_syntax_output(&source);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        let error = &diagnostics[0];
        assert!(matches!(error.severity, DiagSeverity::Error));
        assert!(error
            .message
            .contains(&format!("conflicts with the built-in type `{name}`")));
        assert_eq!(error.span, Span::from(module.declarations[0].span));
    }
    let diagnostics = check_syntax_output(
        "module tests.Valid. struct Payment { amount: Int }. pub value(t: Payment): Int -> t.amount.",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn javascript_strings_do_not_export_identity_conversions() {
    for expression in [
        "String.from_core(value)",
        "String.to_core(value)",
        "String.to_string(value)",
        "value.to_core()",
    ] {
        let diagnostics = check_syntax_output_with_std_interfaces(
            &format!(
                "module tests.StringApi. import std.js.String. pub read(value: String): String -> {expression}."
            ),
            "std/js/String.terl",
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| matches!(diagnostic.severity, DiagSeverity::Error)),
            "removed string operation compiled: {expression}"
        );
    }
}

#[test]
fn local_struct_field_generic_ids_follow_declared_order() {
    let module = parse_module_as_syntax_output(
        r#"
module tests.LocalGenericFields.

pub struct Transition[State, Observation] {
    observation: Observation,
    state: State,
}.
"#,
    )
    .expect("parse local generic struct");
    let visible = HashSet::from(["State".into(), "Observation".into()]);
    let empty_names = HashMap::new();
    let empty_aliases = HashMap::new();
    let fields = collect_syntax_struct_fields(
        &module,
        TypeResolutionEnvironment {
            alias_names: &visible,
            imported_type_names: &empty_names,
            imported_type_aliases: &empty_aliases,
            local_aliases: &empty_aliases,
        },
    );

    assert_eq!(fields["Transition"]["observation"], Type::Var(1));
    assert_eq!(fields["Transition"]["state"], Type::Var(0));
}

#[test]
fn imported_struct_field_generic_ids_follow_declared_order() {
    let mut provider = ModuleInterface {
        module: "provider.Transition".into(),
        ..Default::default()
    };
    provider.type_params.insert(
        "Transition".into(),
        vec!["State".into(), "Observation".into()],
    );
    provider.struct_fields.insert(
        "Transition".into(),
        vec![
            StructFieldSignature {
                name: "observation".into(),
                annotation: "Observation".into(),
                is_private: false,
            },
            StructFieldSignature {
                name: "state".into(),
                annotation: "State".into(),
                is_private: false,
            },
        ],
    );
    let resolved = ResolvedModule {
        name: "consumer.Main".into(),
        function_symbols: HashMap::new(),
        local_type_names: HashMap::new(),
        imported_types: HashMap::from([(
            "Transition".into(),
            ImportedItem {
                local_name: "Transition".into(),
                source_module: "provider.Transition".into(),
                source_name: "Transition".into(),
                visibility: TypeVisibility::Public,
                span: Span::new(0, 0),
            },
        )]),
        imported_traits: HashMap::new(),
        imported_constants: HashMap::new(),
        interface_map: HashMap::from([("provider.Transition".into(), provider)]).into(),
        interface: ModuleInterface {
            module: "consumer.Main".into(),
            ..Default::default()
        },
        invalid_trait_headers: Vec::new(),
        diagnostics: Vec::new(),
    };
    let visible = HashSet::from(["State".into(), "Observation".into()]);
    let aliases = imported_type_aliases(&resolved, None);
    let fields = collect_imported_struct_fields(&resolved, &visible, &aliases);
    let schemes = collect_imported_struct_schemes(&resolved, &visible, &aliases);

    assert_eq!(fields["Transition"]["observation"], Type::Var(1));
    assert_eq!(fields["Transition"]["state"], Type::Var(0));
    assert_eq!(
        schemes["Transition"].fields,
        vec![
            ("observation".into(), Type::Var(1)),
            ("state".into(), Type::Var(0)),
        ]
    );

    let mut malformed = resolved;
    std::sync::Arc::make_mut(&mut malformed.interface_map)
        .get_mut("provider.Transition")
        .expect("provider interface")
        .struct_fields
        .get_mut("Transition")
        .expect("provider fields")[1]
        .annotation = "List[Int, String]".into();

    let aliases = imported_type_aliases(&malformed, None);
    assert!(
        !collect_imported_struct_fields(&malformed, &visible, &aliases).contains_key("Transition")
    );
    assert!(
        !collect_imported_struct_schemes(&malformed, &visible, &aliases).contains_key("Transition")
    );
}

/// The built-in array name preserves its size, including nested empty arrays.
#[test]
fn type_parser_recognizes_builtin_array() {
    let ty = parse_type_expr(
        "Array[3, Array[0, Int]]",
        &HashSet::new(),
        &mut HashMap::new(),
        &mut 0,
    )
    .expect("parse built-in array");
    assert!(matches!(
        &ty,
        Type::Array {
            size: types::ArraySize::Known(3),
            ..
        }
    ));
    assert_eq!(pretty_type(&ty), "Array[3, Array[0, Int]]");

    for invalid in ["Array[Int]", "Array[-1, Int]", "Array[2, Int, Bool]"] {
        assert!(
            parse_type_expr(invalid, &HashSet::new(), &mut HashMap::new(), &mut 0).is_none(),
            "accepted invalid built-in array {invalid}"
        );
    }
}

/// Explicit Array declarations and constructor variables shadow the built-in.
#[test]
fn type_parser_preserves_explicit_array_names() {
    let ty = parse_type_expr(
        "Array[Int]",
        &HashSet::from(["Array".into()]),
        &mut HashMap::new(),
        &mut 0,
    )
    .expect("parse declared Array type");
    assert!(matches!(&ty, Type::Named { name, .. } if name == "Array"));

    let ty = parse_type_expr(
        "Array[Int]",
        &HashSet::new(),
        &mut HashMap::from([("Array".into(), 0)]),
        &mut 1,
    )
    .expect("parse Array constructor variable");
    assert!(matches!(ty, Type::Apply { constructor: 0, .. }));

    let ty = parse_type_expr(
        "std.js.Array.Array[Int]",
        &HashSet::new(),
        &mut HashMap::new(),
        &mut 0,
    )
    .expect("parse qualified JavaScript array");
    assert_eq!(pretty_type(&ty), "std.js.Array[Int]");
}

/// Renaming the type keeps constant bounds checks and size identity intact.
#[test]
fn builtin_array_checks_bounds_and_rejects_unknown_types() {
    let valid =
        check_syntax_output("module arrays. pub last(): Int -> let values = #[10, 20]; values[1].");
    assert!(valid.is_empty(), "{valid:?}");

    let invalid = check_syntax_output(
        "module arrays. pub invalid(): Int -> let values = #[10, 20]; values[2].",
    );
    assert!(
        invalid.iter().any(|diagnostic| diagnostic
            .message
            .contains("out of bounds for Array[2, Int]")),
        "{invalid:?}"
    );

    let unknown =
        check_syntax_output("module arrays. pub unknown(): UnknownArray[2, Int] -> #[10, 20].");
    assert!(
        !unknown.is_empty(),
        "unknown array type names must be rejected"
    );
}

/// The shipped JavaScript wrapper can use its short name alongside qualified
/// references without being parsed as the built-in fixed-size array.
#[test]
fn imported_javascript_array_keeps_its_own_arity() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module js_arrays.
import std.js.Array.{Array, ToArray, to_list}.
pub make(): Array[Int] -> [1, 2].to_array().
pub portable(values: Array[Int]): List[Int] -> to_list(values).
pub qualified(values: std.js.Array.Array[Int]): Array[Int] -> values.
"#,
        "std/js/Array.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Import aliases allow both array families to be used in one module.
#[test]
fn builtin_array_coexists_with_aliased_javascript_array() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module mixed_arrays.
import std.js.Array.{Array as JsArray}.
pub fixed(): Array[2, Int] -> #[1, 2].
pub javascript(values: JsArray[Int]): std.js.Array.Array[Int] -> values.
"#,
        "std/js/Array.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Qualified array applications keep their provider's arity inside other types.
#[test]
fn qualified_javascript_array_checks_arity() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module invalid_qualified_array.
import std.js.Array.{Array as JsArray}.
pub invalid(values: List[std.js.Array.Array[Int, Int]]): Int -> 0.
"#,
        "std/js/Array.terl",
    );
    assert!(
        diagnostics.iter().any(
            |diagnostic| diagnostic.message.contains("std.js.Array.Array")
                && diagnostic.message.contains("expects 1")
        ),
        "{diagnostics:?}"
    );
}

/// Native signature validation recognizes the built-in's two parameters.
#[test]
fn builtin_array_native_signatures_check_arity() {
    let diagnostics = check_syntax_output(
        "module arrays. @compiler.native {fixture.arrays} pub pass(values: Array[2, Int]): Array[2, Int].",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let diagnostics = check_syntax_output(
        "module arrays. @compiler.native {fixture.arrays} pub pass(values: Array[Int]): Int.",
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("Array")
                && diagnostic.message.contains("expects 2")),
        "{diagnostics:?}"
    );
}

/// A nominal Array constructor must preserve its declared representation.
#[test]
fn declared_opaque_array_is_not_a_builtin_array_constructor() {
    let diagnostics = check_syntax_output(
        r#"
module nominal_arrays.
pub opaque type Array[T] = {T, T}.
pub pair(): Array[Int] -> Array({1, 2}).
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies multi-segment module type references keep their full module path.
///
/// Inputs:
/// - A type expression with a lowercase package segment, uppercase module
///   segment, and uppercase type name.
///
/// Output:
/// - Parsed and rendered type text preserving `people.Provider` as the
///   module path and `ExternalUser` as the type name.
///
/// Transformation:
/// - Exercises qualified type-name splitting so imported interface
///   conformance metadata can match consumer-side imported value types.
#[test]
fn type_parser_preserves_multi_segment_module_type_references() {
    let mut vars = HashMap::new();
    let mut next_var = 0usize;
    let ty = parse_type_expr(
        "people.Provider.ExternalUser",
        &HashSet::new(),
        &mut vars,
        &mut next_var,
    )
    .expect("parse qualified type");

    assert_eq!(pretty_type(&ty), "people.Provider.ExternalUser");
}

/// Verifies local and imported aliases retain structural implication evidence.
#[test]
fn type_aliases_preserve_structural_implication_bounds() {
    let module = parse_module_as_syntax_output(
        r#"
module alias_implication_metadata.

pub type Named[T => {name: String}] = T.
"#,
    )
    .expect("parse implication-constrained alias");

    let local = collect_syntax_type_aliases(&module);
    assert_alias_structural_implication(&local["Named"]);

    let interface = syntax_module_output_to_interface(&module);
    let imported = interface_type_aliases(&interface);
    assert_alias_structural_implication(&imported["Named"]);
}

fn assert_alias_structural_implication(alias: &TypeAlias) {
    assert_eq!(alias.params, vec![0]);
    assert_eq!(alias.bounds.len(), 1);
    assert_eq!(alias.bounds[0].trait_name, STRUCTURAL_IMPLICATION_BOUND);
    assert!(matches!(
        alias.bounds[0].trait_args.as_slice(),
        [Type::Var(0), Type::Map(_)]
    ));
}

/// Verifies legacy atom spellings cannot become singleton types downstream.
#[test]
fn type_parser_rejects_legacy_atom_payloads() {
    for source in [":ready", ":'it\\'s-ready'", "Atom['it\\'s-ready']"] {
        assert_eq!(atom_type_literal_payload(source), None, "accepted {source}");
        let ty = parse_type_expr(source, &HashSet::new(), &mut HashMap::new(), &mut 0);
        assert!(
            !matches!(ty, Some(Type::LiteralAtom(_))),
            "lowered {source}"
        );
    }
}

/// A union of atom singletons must not be consumed as one quoted atom payload.
#[test]
fn type_parser_preserves_atom_singleton_unions() {
    let source = r#"Atom["request"] | Atom["not_request"]"#;
    assert_eq!(atom_type_literal_payload(source), None);
    let ty = parse_type_expr(source, &HashSet::new(), &mut HashMap::new(), &mut 0);
    let Some(Type::Union(items)) = ty else {
        panic!("expected an atom union, got {ty:?}");
    };
    assert_eq!(items.len(), 2);
    assert!(items.contains(&Type::LiteralAtom("request".into())));
    assert!(items.contains(&Type::LiteralAtom("not_request".into())));
}

/// Verifies singleton atom types decode canonical string-literal escapes.
///
/// Inputs:
/// - A type expression using `Atom["..."]` with quote, backslash, newline,
///   carriage return, and tab escapes.
///
/// Output:
/// - Internal literal atom type containing the decoded payload.
///
/// Transformation:
/// - Exercises the canonical atom type parser path independently from CoreIR
///   lowering and expression parsing.
#[test]
fn type_parser_decodes_canonical_atom_string_literal_escapes() {
    let mut vars = HashMap::new();
    let mut next_var = 0usize;
    let ty = parse_type_expr(
        r#"Atom["quote \" slash \\ newline \n carriage \r tab \t"]"#,
        &HashSet::new(),
        &mut vars,
        &mut next_var,
    )
    .expect("parse escaped canonical singleton atom type");

    assert_eq!(
        ty,
        Type::LiteralAtom("quote \" slash \\ newline \n carriage \r tab \t".to_string())
    );
}

/// Verifies `_` parses as a type placeholder in higher-kinded slots.
///
/// Inputs:
/// - A bare placeholder type expression.
///
/// Output:
/// - Internal `Type::Placeholder`.
///
/// Transformation:
/// - Exercises the formal HKT slot marker without allocating an inference
///   variable or resolving a named type.
#[test]
fn type_parser_recognizes_higher_kind_placeholder() {
    let mut vars = HashMap::new();
    let mut next_var = 0usize;
    let ty = parse_type_expr("_", &HashSet::new(), &mut vars, &mut next_var)
        .expect("parse placeholder type");

    assert_eq!(ty, Type::Placeholder);
    assert_eq!(pretty_type(&ty), "_");
}

/// Verifies applying an in-scope type-constructor variable creates `Type::Apply`.
///
/// Inputs:
/// - A unary type-constructor variable `F` and application `F[T]`.
///
/// Output:
/// - Internal `Type::Apply` with `F` as the constructor and `T` as the
///   argument variable.
///
/// Transformation:
/// - Distinguishes higher-kinded type-variable application from ordinary named
///   type application such as `Option[T]`.
#[test]
fn type_parser_recognizes_higher_kind_type_application() {
    let mut vars = HashMap::from([("F".to_string(), 0usize), ("T".to_string(), 1usize)]);
    let mut next_var = 2usize;
    let ty = parse_type_expr("F[T]", &HashSet::new(), &mut vars, &mut next_var)
        .expect("parse higher-kinded type application");

    assert_eq!(
        ty,
        Type::Apply {
            constructor: 0,
            args: vec![Type::Var(1)],
        }
    );
    assert_eq!(pretty_type(&ty), "T0[T1]");
}

/// Verifies ordinary named generic applications stay named.
///
/// Inputs:
/// - A visible concrete alias name `Option` and generic argument `T`.
///
/// Output:
/// - Internal `Type::Named`, not `Type::Apply`.
///
/// Transformation:
/// - Protects the split between concrete generic types and HKT constructor
///   variables.
#[test]
fn type_parser_keeps_named_generic_application_concrete() {
    let mut vars = HashMap::from([("T".to_string(), 0usize)]);
    let mut next_var = 1usize;
    let aliases = HashSet::from(["Option".to_string()]);
    let ty = parse_type_expr("Option[T]", &aliases, &mut vars, &mut next_var)
        .expect("parse named generic application");

    assert_eq!(
        ty,
        Type::Named {
            module: None,
            name: "Option".to_string(),
            args: vec![Type::Var(0)],
        }
    );
    assert_eq!(pretty_type(&ty), "Option[T0]");
}

/// Verifies explicit substitution rewrites higher-kinded applications.
///
/// Inputs:
/// - Internal type `F[A]`.
/// - Explicit substitution `F = Option`.
///
/// Output:
/// - Concrete named type `Option[A]`.
///
/// Transformation:
/// - Exercises trait-specialization substitution for higher-kinded
///   constructor variables.
#[test]
fn substitute_type_vars_applies_higher_kind_constructor_mapping() {
    let ty = Type::Apply {
        constructor: 0,
        args: vec![Type::Var(1)],
    };
    let mapping = HashMap::from([(
        0usize,
        Type::Named {
            module: None,
            name: "Option".to_string(),
            args: Vec::new(),
        },
    )]);

    assert_eq!(
        substitute_type_vars(&ty, &mapping),
        Type::Named {
            module: None,
            name: "Option".to_string(),
            args: vec![Type::Var(1)],
        }
    );
}

/// Verifies transparent recursive aliases terminate during expansion.
#[test]
fn expand_type_aliases_preserves_recursive_cycle_reference() {
    let recursive_reference = Type::Named {
        module: None,
        name: "Node".to_string(),
        args: Vec::new(),
    };
    let aliases = HashMap::from([(
        "Node".to_string(),
        TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: Type::Union(vec![
                Type::LiteralAtom("end".to_string()),
                recursive_reference,
            ]),
            constructor_param_names: Vec::new(),
            is_opaque: false,
        },
    )]);

    assert_eq!(
        expand_type_aliases(
            &Type::Named {
                module: None,
                name: "Node".to_string(),
                args: Vec::new(),
            },
            &aliases,
        ),
        Type::Union(vec![
            Type::LiteralAtom("end".to_string()),
            Type::Named {
                module: None,
                name: "Node".to_string(),
                args: Vec::new(),
            },
        ])
    );
}

/// Verifies global interface expansion preserves recursive collection aliases.
#[test]
fn expand_interface_global_aliases_preserves_recursive_cycle_reference() {
    let aliases = HashMap::from([(
        "demo.Recursive.Block".to_string(),
        TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: Type::Union(vec![
                Type::Named {
                    module: None,
                    name: "Array".to_string(),
                    args: Vec::new(),
                },
                Type::List(Box::new(Type::Named {
                    module: None,
                    name: "Block".to_string(),
                    args: Vec::new(),
                })),
            ]),
            constructor_param_names: Vec::new(),
            is_opaque: false,
        },
    )]);

    assert_eq!(
        expand_interface_global_aliases(
            &Type::Named {
                module: None,
                name: "Block".to_string(),
                args: Vec::new(),
            },
            &aliases,
        ),
        Type::Union(vec![
            Type::Named {
                module: None,
                name: "Array".to_string(),
                args: Vec::new(),
            },
            Type::List(Box::new(Type::Named {
                module: None,
                name: "Block".to_string(),
                args: Vec::new(),
            })),
        ])
    );
}

/// Imported aliases nested below higher-kinded and existential wrappers must
/// normalize exactly as they do below ordinary named generic types.
#[test]
fn expand_interface_global_aliases_descends_into_applied_and_existential_types() {
    let reply = Type::Named {
        module: Some("fixture.Reply".to_string()),
        name: "Reply".to_string(),
        args: Vec::new(),
    };
    let reply_body = Type::Union(vec![
        Type::LiteralAtom("available".to_string()),
        Type::LiteralAtom("unavailable".to_string()),
    ]);
    let aliases = HashMap::from([(
        "fixture.Reply.Reply".to_string(),
        TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: reply_body.clone(),
            constructor_param_names: Vec::new(),
            is_opaque: false,
        },
    )]);
    let wrapped = Type::Existential {
        params: vec![7],
        body: Box::new(Type::Apply {
            constructor: 7,
            args: vec![reply],
        }),
    };

    assert_eq!(
        expand_interface_global_aliases(&wrapped, &aliases),
        Type::Existential {
            params: vec![7],
            body: Box::new(Type::Apply {
                constructor: 7,
                args: vec![reply_body],
            }),
        }
    );
}

#[test]
fn interface_alias_expansion_preserves_scope_in_arguments_to_opaque_types() {
    let option = Type::Named {
        module: Some("std.core".to_string()),
        name: "Option".to_string(),
        args: vec![Type::Bool],
    };
    let contract = Type::Named {
        module: Some("fixture".to_string()),
        name: "Contract".to_string(),
        args: Vec::new(),
    };
    let alias = |params, body| TypeAlias {
        params,
        param_variance: Vec::new(),
        bounds: Vec::new(),
        body,
        constructor_param_names: Vec::new(),
        is_opaque: false,
    };
    let aliases = HashMap::from([
        (
            "fixture.Contract.Contract".to_string(),
            alias(vec![], option),
        ),
        (
            "std.core.Option.Option".to_string(),
            alias(
                vec![0],
                Type::Named {
                    module: None,
                    name: "Present".to_string(),
                    args: vec![Type::Var(0)],
                },
            ),
        ),
        (
            "std.core.Option.Present".to_string(),
            alias(
                vec![0],
                Type::Tuple(vec![Type::LiteralAtom("some".to_string()), Type::Var(0)]),
            ),
        ),
        (
            "fixture.Other.Present".to_string(),
            alias(vec![0], Type::Var(0)),
        ),
    ]);

    for module in [None, Some("fixture".to_string())] {
        let receiver = |argument| Type::Named {
            module: module.clone(),
            name: "Receiver".to_string(),
            args: vec![argument],
        };
        assert_eq!(
            expand_interface_global_aliases(&receiver(contract.clone()), &aliases),
            receiver(Type::Tuple(vec![
                Type::LiteralAtom("some".to_string()),
                Type::Bool
            ])),
        );
    }
}

/// Nested uses of an opaque generic may use an abbreviated module spelling in
/// an imported alias body. Both levels must resolve to the provider's exported
/// nominal identity without the recursion guard suppressing the inner one.
#[test]
fn expand_interface_global_aliases_canonicalizes_nested_opaque_generics() {
    let process = |module: &str, argument| Type::Named {
        module: Some(module.to_string()),
        name: "Process".to_string(),
        args: vec![argument],
    };
    let aliases = HashMap::from([(
        "std.vm.Process.Process".to_string(),
        TypeAlias {
            params: vec![0],
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: process("std.vm.Process", Type::Var(0)),
            constructor_param_names: Vec::new(),
            is_opaque: true,
        },
    )]);

    assert_eq!(
        expand_interface_global_aliases(
            &process("std.vm.Process", process("std.vm", Type::Bool)),
            &aliases,
        ),
        process("std.vm.Process", process("std.vm.Process", Type::Bool)),
    );
}

/// Short opaque aliases retain their provider identity and nested type arguments.
#[test]
fn expand_interface_global_aliases_canonicalizes_short_opaque_generics() {
    let array = |module: Option<&str>, argument| Type::Named {
        module: module.map(str::to_string),
        name: "Array".to_string(),
        args: vec![argument],
    };
    let mut aliases = HashMap::from([(
        "std.js.Array.Array".to_string(),
        TypeAlias {
            params: vec![0],
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: array(None, Type::Var(0)),
            constructor_param_names: Vec::new(),
            is_opaque: true,
        },
    )]);
    let input = array(None, array(None, Type::Binary));
    assert_eq!(
        expand_interface_global_aliases(&input, &aliases),
        array(
            Some("std.js.Array"),
            array(Some("std.js.Array"), Type::Binary)
        ),
    );

    let other = aliases["std.js.Array.Array"].clone();
    aliases.insert("fixture.Other.Array".to_string(), other);
    assert_eq!(expand_interface_global_aliases(&input, &aliases), input);
}

/// Both public spellings of the standard list preserve checked element identity.
#[test]
fn standard_list_spellings_unify_without_erasing_user_nominal_identity() {
    let list = Type::List(Box::new(Type::Binary));
    let named = |module: &str, args| Type::Named {
        module: Some(module.to_string()),
        name: "List".to_string(),
        args,
    };
    for module in ["std.collections", "std.collections.List"] {
        assert!(unify(
            &list,
            &named(module, vec![Type::Binary]),
            &mut HashMap::new()
        )
        .is_ok());
        assert!(unify(&list, &named(module, vec![Type::Int]), &mut HashMap::new()).is_err());
        assert!(unify(
            &list,
            &named(module, vec![Type::Binary, Type::Binary]),
            &mut HashMap::new()
        )
        .is_err());
    }
    assert!(unify(
        &list,
        &named("fixture", vec![Type::Binary]),
        &mut HashMap::new()
    )
    .is_err());
}

/// Trait conversions retain the JavaScript array identity expected by bindings.
#[test]
fn javascript_array_conversion_preserves_provider_identity() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module converted_arrays.
import std.js.Array.{ToArray}.
accept(values: std.js.Array.Array[String]): Unit -> Unit.
pub convert(values: List[String]): Unit -> accept(values.to_array()).
"#,
        "std/js/Array.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Canonicalization must still reject an array with the wrong element type.
#[test]
fn javascript_array_conversion_rejects_wrong_element_type() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module invalid_converted_arrays.
import std.js.Array.{ToArray}.
accept(values: std.js.Array.Array[String]): Unit -> Unit.
pub invalid(values: List[Int]): Unit -> accept(values.to_array()).
"#,
        "std/js/Array.terl",
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("expected")
                && diagnostic.message.contains("Binary")
                && diagnostic.message.contains("Int")),
        "{diagnostics:?}"
    );
}

/// Qualified opaque aliases reveal their representation only inside their owner.
#[test]
fn reveal_qualified_opaque_aliases_respects_module_ownership() {
    let syntax =
        parse_module_as_syntax_output("module alias_scope.Owner. pub opaque type Html = String.")
            .unwrap();
    let aliases = collect_syntax_type_aliases(&syntax);
    let html = Type::Named {
        module: Some("alias_scope.Owner".into()),
        name: "Html".into(),
        args: vec![],
    };
    assert_eq!(
        reveal_opaque_aliases(&html, &aliases, "alias_scope.Owner"),
        Type::Binary
    );
    assert_eq!(
        reveal_opaque_aliases(&html, &aliases, "alias_scope.Consumer"),
        html
    );
    let nested = Type::List(Box::new(html));
    assert_eq!(
        reveal_opaque_aliases(&nested, &aliases, "alias_scope.Owner"),
        Type::List(Box::new(Type::Binary))
    );
    assert_eq!(
        reveal_opaque_aliases(&nested, &aliases, "alias_scope.Consumer"),
        nested
    );
}

#[test]
fn reveal_recursive_opaque_aliases_keeps_a_nominal_cycle_boundary() {
    let syntax = parse_module_as_syntax_output(
        "module opaque_cycle.Owner. pub opaque type Chain = List[Chain].",
    )
    .unwrap();
    let aliases = collect_syntax_type_aliases(&syntax);
    let chain = Type::Named {
        module: None,
        name: "Chain".into(),
        args: vec![],
    };
    assert_eq!(
        reveal_opaque_aliases(&chain, &aliases, "opaque_cycle.Owner"),
        Type::List(Box::new(chain))
    );
}

#[test]
fn reveal_opaque_aliases_expands_nested_generic_arguments() {
    let syntax = parse_module_as_syntax_output(
        "module opaque_nested.Owner. pub opaque type Wrapper[T] = T.",
    )
    .unwrap();
    let aliases = collect_syntax_type_aliases(&syntax);
    let wrapped = |value| Type::Named {
        module: None,
        name: "Wrapper".into(),
        args: vec![value],
    };
    assert_eq!(
        reveal_opaque_aliases(
            &wrapped(wrapped(Type::Float)),
            &aliases,
            "opaque_nested.Owner"
        ),
        Type::Float
    );
}

/// Verifies recursive aliases remain assignable through list containers.
#[test]
fn alias_aware_subtyping_compares_recursive_list_elements_structurally() {
    let block_reference = Type::Named {
        module: None,
        name: "Block".to_string(),
        args: Vec::new(),
    };
    let block_body = Type::Union(vec![
        Type::Named {
            module: None,
            name: "Array".to_string(),
            args: Vec::new(),
        },
        Type::List(Box::new(block_reference.clone())),
    ]);
    let aliases = HashMap::from([(
        "Block".to_string(),
        TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body: block_body.clone(),
            constructor_param_names: Vec::new(),
            is_opaque: false,
        },
    )]);

    assert!(is_subtype_with_aliases(
        &Type::List(Box::new(block_body)),
        &Type::List(Box::new(block_reference)),
        &aliases,
    ));
}

/// Nested applications are not recursive alias definitions, qualified or local.
#[test]
fn expand_type_aliases_expands_nested_generic_arguments_before_cycle_guard() {
    for module in [None, Some("fixture")] {
        let named = |argument| Type::Named {
            module: module.map(str::to_owned),
            name: "Wrap".to_owned(),
            args: vec![argument],
        };
        let key = module.map_or_else(|| "Wrap".to_owned(), |module| format!("{module}.Wrap"));
        let mut alias = TypeAlias {
            params: vec![0],
            param_variance: vec![],
            bounds: vec![],
            body: Type::Tuple(vec![Type::LiteralAtom("wrap".to_owned()), Type::Var(0)]),
            constructor_param_names: vec![],
            is_opaque: false,
        };
        let aliases = HashMap::from([(key.clone(), alias.clone())]);
        assert_eq!(
            expand_type_aliases(&named(named(Type::Bool)), &aliases),
            Type::Tuple(vec![
                Type::LiteralAtom("wrap".to_owned()),
                Type::Tuple(vec![Type::LiteralAtom("wrap".to_owned()), Type::Bool])
            ])
        );
        // A definition that grows its own argument must still stop at the body cycle.
        alias.body = named(Type::List(Box::new(Type::Var(0))));
        let recursive = HashMap::from([(key, alias)]);
        assert_eq!(
            expand_type_aliases(&named(Type::Bool), &recursive),
            named(Type::List(Box::new(Type::Bool)))
        );
    }
}

/// Verifies inference substitution rewrites higher-kinded applications.
///
/// Inputs:
/// - Internal type `F[A]`.
/// - Inference substitution `F = Result[E]`.
///
/// Output:
/// - Concrete named type `Result[E, A]`.
///
/// Transformation:
/// - Exercises unification-time substitution for partially applied concrete
///   constructors with existing constructor arguments.
#[test]
fn apply_subst_applies_higher_kind_constructor_mapping() {
    let ty = Type::Apply {
        constructor: 0,
        args: vec![Type::Var(2)],
    };
    let subst = HashMap::from([(
        0usize,
        Type::Named {
            module: None,
            name: "Result".to_string(),
            args: vec![Type::Var(1)],
        },
    )]);

    assert_eq!(
        apply_subst(&ty, &subst),
        Type::Named {
            module: None,
            name: "Result".to_string(),
            args: vec![Type::Var(1), Type::Var(2)],
        }
    );
}

/// Verifies existential package types parse into scoped type variables.
///
/// Inputs:
/// - Type text `exists T. Box[T]`.
/// - Visible concrete alias name `Box`.
///
/// Output:
/// - Internal existential type whose body uses the bound variable.
///
/// Transformation:
/// - Allocates the existential binder in a nested type-variable scope and
///   parses the body without treating `Box` as a higher-kinded variable.
#[test]
fn type_parser_recognizes_existential_package_type() {
    let mut vars = HashMap::new();
    let mut next_var = 0usize;
    let aliases = HashSet::from(["Box".to_string()]);
    let ty = parse_type_expr("exists T. Box[T]", &aliases, &mut vars, &mut next_var)
        .expect("parse existential type");

    assert_eq!(
        ty,
        Type::Existential {
            params: vec![0],
            body: Box::new(Type::Named {
                module: None,
                name: "Box".to_string(),
                args: vec![Type::Var(0)],
            }),
        }
    );
    assert_eq!(pretty_type(&ty), "exists T0. Box[T0]");
}

/// Verifies substitutions do not rewrite existentially bound variables.
///
/// Inputs:
/// - Existential type `exists T0. T0`.
/// - Outer substitution `T0 = Int`.
///
/// Output:
/// - Unchanged existential type.
///
/// Transformation:
/// - Confirms bound existential variables shadow outer substitution maps.
#[test]
fn substitute_type_vars_preserves_existential_bound_variables() {
    let ty = Type::Existential {
        params: vec![0],
        body: Box::new(Type::Var(0)),
    };
    let mapping = HashMap::from([(0usize, Type::Int)]);

    assert_eq!(substitute_type_vars(&ty, &mapping), ty);
}

/// Verifies existential package comparison allows alpha-renamed binders.
///
/// Inputs:
/// - Two existential package types with different internal binder ids.
///
/// Output:
/// - Alias-aware subtype relation accepts them as equivalent shapes.
///
/// Transformation:
/// - Exercises alpha-equivalence so binder identity remains scoped instead of
///   leaking numeric ids into assignability.
#[test]
fn existential_subtyping_accepts_alpha_equivalent_packages() {
    let lhs = Type::Existential {
        params: vec![0],
        body: Box::new(named_one("Box", Type::Var(0))),
    };
    let rhs = Type::Existential {
        params: vec![7],
        body: Box::new(named_one("Box", Type::Var(7))),
    };

    assert!(is_subtype(&lhs, &rhs));
}

/// Builds an opaque generic alias used only for subtype model tests.
///
/// Inputs:
/// - `name`: alias/type-constructor name.
/// - `variance`: variance for the single generic parameter.
///
/// Output:
/// - `TypeAlias` with one parameter and self-named opaque body.
///
/// Transformation:
/// - Creates enough alias metadata for named-type variance checks without
///   expanding into an unrelated structural body.
fn single_param_opaque_alias(name: &str, variance: Variance) -> TypeAlias {
    TypeAlias {
        params: vec![0],
        param_variance: vec![variance],
        bounds: Vec::new(),
        body: Type::Named {
            module: None,
            name: name.to_string(),
            args: vec![Type::Var(0)],
        },
        constructor_param_names: Vec::new(),
        is_opaque: true,
    }
}

/// Builds a local single-argument named type for subtype model tests.
///
/// Inputs:
/// - `name`: named type constructor.
/// - `arg`: generic argument.
///
/// Output:
/// - `Type::Named` with no module qualifier.
///
/// Transformation:
/// - Keeps variance tests compact while still exercising the real named type
///   representation.
fn named_one(name: &str, arg: Type) -> Type {
    Type::Named {
        module: None,
        name: name.to_string(),
        args: vec![arg],
    }
}

/// Verifies covariant generic aliases preserve subtype direction.
///
/// Inputs:
/// - Alias metadata for `Box[+T]`.
/// - Candidate `Box[Int]` and expected `Box[Number]`.
///
/// Output:
/// - Candidate is accepted because `Int <: Number`.
///
/// Transformation:
/// - Exercises declared covariance without expanding the opaque alias body.
#[test]
fn alias_aware_subtyping_accepts_covariant_named_args() {
    let aliases = HashMap::from([(
        "Box".to_string(),
        single_param_opaque_alias("Box", Variance::Covariant),
    )]);

    assert!(is_subtype_with_aliases(
        &named_one("Box", Type::Int),
        &named_one("Box", Type::Number),
        &aliases
    ));
    assert!(!is_subtype_with_aliases(
        &named_one("Box", Type::Number),
        &named_one("Box", Type::Int),
        &aliases
    ));
}

/// Verifies contravariant generic aliases reverse subtype direction.
///
/// Inputs:
/// - Alias metadata for `Consumer[-T]`.
/// - Candidate `Consumer[Number]` and expected `Consumer[Int]`.
///
/// Output:
/// - Candidate is accepted because a `Number` consumer can consume `Int`.
///
/// Transformation:
/// - Exercises declared contravariance in named generic assignability.
#[test]
fn alias_aware_subtyping_accepts_contravariant_named_args() {
    let aliases = HashMap::from([(
        "Consumer".to_string(),
        single_param_opaque_alias("Consumer", Variance::Contravariant),
    )]);

    assert!(is_subtype_with_aliases(
        &named_one("Consumer", Type::Number),
        &named_one("Consumer", Type::Int),
        &aliases
    ));
    assert!(!is_subtype_with_aliases(
        &named_one("Consumer", Type::Int),
        &named_one("Consumer", Type::Number),
        &aliases
    ));
}

/// Verifies invariant generic aliases reject one-way subtype widening.
///
/// Inputs:
/// - Alias metadata for `Cell[T]`.
/// - Candidate `Cell[Int]` and expected `Cell[Number]`.
///
/// Output:
/// - Candidate is rejected because invariant parameters require equivalence.
///
/// Transformation:
/// - Preserves the default conservative assignability rule for mutable or
///   otherwise unmarked generic containers.
#[test]
fn alias_aware_subtyping_rejects_invariant_named_arg_widening() {
    let aliases = HashMap::from([(
        "Cell".to_string(),
        single_param_opaque_alias("Cell", Variance::Invariant),
    )]);

    assert!(!is_subtype_with_aliases(
        &named_one("Cell", Type::Int),
        &named_one("Cell", Type::Number),
        &aliases
    ));
    assert!(is_subtype_with_aliases(
        &named_one("Cell", Type::Int),
        &named_one("Cell", Type::Int),
        &aliases
    ));
}

/// Verifies phantom state parameters can encode valid transitions.
///
/// Inputs:
/// - Opaque `Form[State]` handles indexed by `Draft` and `Validated` atom
///   states.
/// - A validator function parameter converting `Form[Draft]` into
///   `Form[Validated]`.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Typechecks the transition through a function-value parameter, proving
///   phantom state markers participate in ordinary function application and
///   can gate downstream consumers.
#[test]
fn syntax_output_accepts_phantom_state_transition() {
    let diagnostics = check_syntax_output(
        "\
module phantom_state_ok.\n\
pub type Draft = Atom[\"draft\"].\n\
pub type Validated = Atom[\"validated\"].\n\
pub opaque type Form[State].\n\
\n\
pub submit(form: Form[Validated]): Unit ->\n\
    Unit.\n\
\n\
pub demo(form: Form[Draft], validate: (Form[Draft]) -> Form[Validated]): Unit ->\n\
    submit(validate(form)).\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies recursive aliases survive list construction and case refinement.
///
/// Inputs:
/// - A recursive `Block` alias containing either an integer or nested blocks.
/// - Functions returning `List[Block]` and matching empty, non-empty, and leaf
///   shapes.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Confirms return checking compares recursive aliases structurally and a
///   final case binding receives only the scalar variant after both list
///   shapes have been consumed.
#[test]
fn syntax_output_accepts_recursive_alias_returns_and_case_residuals() {
    let diagnostics = check_syntax_output(
        "\
module recursive_block_ok.\n\
pub type Block = Int | List[Block].\n\
\n\
pub singleton(value: Block): List[Block] ->\n\
    [value].\n\
\n\
pub prepend(value: Block, values: List[Block]): List[Block] ->\n\
    [value | values].\n\
\n\
pub leaf(value: Block): Int ->\n\
    case value {\n\
        [] -> 0;\n\
        [first | rest] -> 1;\n\
        integer -> integer\n\
    }.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies Boolean literals retain their type in generic case-clause bodies.
///
/// Inputs:
/// - A generic iterator of table rows and a callback producing expected values.
/// - Nested option and Boolean case clauses that return a generic report.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Exercises lowercase Boolean literals emitted through variable-shaped
///   clause syntax and imported recursive generic container contracts.
#[test]
fn syntax_output_types_boolean_literals_in_generic_case_reports() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module generic_case_report_ok.\n\
import std.collections.Iterator.{next}.\n\
import std.core.Option.{None, Option, Some}.\n\
import std.collections.{Iterator}.\n\
\n\
pub type Row[T, E] = {Binary, T, E}.\n\
pub type Failure[E] = {Int, Binary, E, E}.\n\
pub type Report[E] = {Bool, Option[Failure[E]]}.\n\
\n\
pub run[T, E](\n\
    iterator: Iterator[Row[T, E]],\n\
    index: Int,\n\
    actual: (T) -> E,\n\
): Report[E] ->\n\
    case next(iterator) {\n\
        None -> {true, None};\n\
        Some({value: {name, input, expected}, next: rest}) ->\n\
            let observed = actual(input);\n\
            case expected == observed {\n\
                true -> run(rest, index + 1, actual);\n\
                false -> {false, Some({index, name, expected, observed})}\n\
            }\n\
    }.\n\
",
        "std/collections/Iterator.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies phantom state parameters reject invalid transitions.
///
/// Inputs:
/// - Opaque `Form[Draft]` passed directly to a consumer requiring
///   `Form[Validated]`.
///
/// Output:
/// - A type mismatch diagnostic.
///
/// Transformation:
/// - Confirms phantom state parameters are not erased by the typechecker, so a
///   handle in one state cannot satisfy a function requiring another state.
#[test]
fn syntax_output_rejects_wrong_phantom_state_transition() {
    let diagnostics = check_syntax_output(
        "\
module phantom_state_bad.\n\
pub type Draft = Atom[\"draft\"].\n\
pub type Validated = Atom[\"validated\"].\n\
pub opaque type Form[State].\n\
\n\
pub submit(form: Form[Validated]): Unit ->\n\
    Unit.\n\
\n\
pub demo(form: Form[Draft]): Unit ->\n\
    submit(form).\n\
",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("expected validated found draft")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies opaque capability handles can encode open-resource access.
///
/// Inputs:
/// - Opaque `Handle[State]` indexed by `Open` and `Closed` capability states.
/// - A function that reads only `Handle[Open]`.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Treats runtime resources as opaque values whose permitted operations are
///   carried by phantom type state instead of by structural fields.
#[test]
fn syntax_output_accepts_open_capability_handle_use() {
    let diagnostics = check_syntax_output(
        "\
module capability_handle_ok.\n\
pub type Open = Atom[\"open\"].\n\
pub type Closed = Atom[\"closed\"].\n\
pub opaque type Handle[State].\n\
\n\
pub read(handle: Handle[Open]): String ->\n\
    \"ok\".\n\
\n\
pub demo(handle: Handle[Open]): String ->\n\
    read(handle).\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies opaque capability handles reject closed-resource access.
///
/// Inputs:
/// - Opaque `Handle[Closed]` passed to `read`, which requires `Handle[Open]`.
///
/// Output:
/// - A type mismatch diagnostic.
///
/// Transformation:
/// - Confirms native/runtime resource capabilities can be modeled as phantom
///   states that forbid operations after a state transition such as close.
#[test]
fn syntax_output_rejects_closed_capability_handle_read() {
    let diagnostics = check_syntax_output(
        "\
module capability_handle_bad.\n\
pub type Open = Atom[\"open\"].\n\
pub type Closed = Atom[\"closed\"].\n\
pub opaque type Handle[State].\n\
\n\
pub read(handle: Handle[Open]): String ->\n\
    \"ok\".\n\
\n\
pub demo(handle: Handle[Closed]): String ->\n\
    read(handle).\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("expected open found closed")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies existential aliases can be passed without unpacking their witness.
///
/// Inputs:
/// - Opaque `Box[T]` package constructor.
/// - Existential `AnyBox = exists T. Box[T]`.
/// - A function accepting and forwarding `AnyBox`.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Confirms existential package aliases are stable first-class types when no
///   concrete witness type is demanded by the caller.
#[test]
fn syntax_output_accepts_existential_package_alias_forwarding() {
    let diagnostics = check_syntax_output(
        "\
module existential_package_ok.\n\
pub opaque type Box[T].\n\
pub type AnyBox = exists T. Box[T].\n\
\n\
pub accept(value: AnyBox): Unit ->\n\
    Unit.\n\
\n\
pub demo(value: AnyBox): Unit ->\n\
    accept(value).\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies existential packages do not coerce to concrete instantiations.
///
/// Inputs:
/// - Existential `AnyBox = exists T. Box[T]`.
/// - Consumer requiring concrete `Box[Int]`.
///
/// Output:
/// - A type mismatch diagnostic.
///
/// Transformation:
/// - Keeps existential packaging opaque so callers cannot recover a hidden
///   witness type by passing the package to a concrete generic consumer.
#[test]
fn syntax_output_rejects_existential_package_as_concrete_generic() {
    let diagnostics = check_syntax_output(
        "\
module existential_package_bad.\n\
pub opaque type Box[T].\n\
pub type AnyBox = exists T. Box[T].\n\
\n\
pub accept(value: Box[Int]): Unit ->\n\
    Unit.\n\
\n\
pub demo(value: AnyBox): Unit ->\n\
    accept(value).\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("exists T0. Box[T0]")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_collects_type_aliases_on_formal_path() {
    let module = parse_module_as_syntax_output(
        r#"
module aliases.

pub type Status = Atom["active"] | Atom["disabled"].
pub type Boxed[T] = List[T].

pub struct User {
    id: Int,
    tags: Boxed[Binary]
}.

pub trait Named[T] {
    name(value: T): Binary.
}.

pub trait Show[T] extends Named[T] {
    show(value: T): Binary.
}.

template Profile from "./profile.terl.html" {
    title: Binary,
    user: User
}.

pub constructor Boxed[T] {
    (items: List[T]): Boxed[T] ->
        items;
    (...items: T): Boxed[T] ->
        items
}.

pub ok(): Status ->
    Atom["active"].

pub tag_count(tags: Boxed[Binary]): Int ->
    0.
"#,
    )
    .expect("parse syntax output type alias fixture");

    let aliases = collect_syntax_type_aliases(&module);
    let imported_aliases = HashMap::new();
    let imported_names = HashMap::new();
    let alias_names = collect_syntax_type_names(&module);
    let function_signatures = collect_syntax_function_signatures(
        &module,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &aliases,
    );
    let constructor_signatures = collect_syntax_constructor_signatures(
        &module,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &aliases,
    );
    let struct_fields = collect_syntax_struct_fields(
        &module,
        TypeResolutionEnvironment {
            alias_names: &alias_names,
            imported_type_names: &imported_names,
            imported_type_aliases: &imported_aliases,
            local_aliases: &aliases,
        },
    );
    let template_schemes = collect_syntax_template_schemes(&module, &alias_names);
    let resolved = resolve_syntax_module_output(&module).module;
    let trait_signatures = collect_syntax_trait_signatures(&module, &resolved);

    let status = aliases.get("Status").expect("Status alias");
    assert!(matches!(
        &status.body,
        Type::Union(types)
            if types.contains(&Type::LiteralAtom("active".to_string()))
                && types.contains(&Type::LiteralAtom("disabled".to_string()))
    ));
    assert_eq!(aliases.get("Boxed").expect("Boxed alias").params.len(), 1);
    assert!(alias_names.contains("User"));
    let ok_signature = function_signatures
        .get(&("ok".to_string(), 0))
        .and_then(|signatures| signatures.first())
        .expect("ok function signature");
    assert_eq!(
        ok_signature.ret,
        Type::Named {
            module: None,
            name: "Status".to_string(),
            args: Vec::new(),
        }
    );
    let tag_count_signature = function_signatures
        .get(&("tag_count".to_string(), 1))
        .and_then(|signatures| signatures.first())
        .expect("tag_count function signature");
    assert_eq!(
        tag_count_signature.params,
        vec![Type::Named {
            module: None,
            name: "Boxed".to_string(),
            args: vec![Type::Binary],
        }]
    );
    assert_eq!(tag_count_signature.ret, Type::Int);
    let boxed_constructors = constructor_signatures
        .get("Boxed")
        .expect("Boxed constructor signatures");
    assert_eq!(boxed_constructors.len(), 2);
    assert_eq!(
        boxed_constructors[0].fixed_params,
        vec![Type::List(Box::new(Type::Var(0)))]
    );
    assert_eq!(boxed_constructors[0].min_arity, 1);
    assert_eq!(boxed_constructors[0].vararg, None);
    assert_eq!(
        boxed_constructors[0].ret,
        Type::List(Box::new(Type::Var(0)))
    );
    assert_eq!(boxed_constructors[1].fixed_params, Vec::<Type>::new());
    assert_eq!(boxed_constructors[1].min_arity, 0);
    assert_eq!(boxed_constructors[1].vararg, Some(Type::Var(0)));
    assert_eq!(
        boxed_constructors[1].ret,
        Type::List(Box::new(Type::Var(0)))
    );
    assert_eq!(
        struct_fields
            .get("User")
            .and_then(|fields| fields.get("id")),
        Some(&Type::Int)
    );
    assert_eq!(
        struct_fields
            .get("User")
            .and_then(|fields| fields.get("tags")),
        Some(&Type::Named {
            module: None,
            name: "Boxed".to_string(),
            args: vec![Type::Binary],
        })
    );
    assert_eq!(
        template_schemes
            .get("Profile")
            .and_then(|scheme| scheme.props.get("title"))
            .map(|prop| &prop.ty),
        Some(&Type::Binary)
    );
    assert_eq!(
        template_schemes
            .get("Profile")
            .and_then(|scheme| scheme.props.get("user"))
            .map(|prop| &prop.ty),
        Some(&Type::Named {
            module: None,
            name: "User".to_string(),
            args: Vec::new(),
        })
    );
    let show_trait = trait_signatures.get("Show").expect("Show trait signature");
    assert_eq!(show_trait.type_params, vec!["T".to_string()]);
    assert_eq!(show_trait.super_traits, vec!["Named[T]".to_string()]);
    let show_method = show_trait.methods.get("show").expect("show method");
    assert_eq!(
        show_method
            .params
            .iter()
            .map(|param| param.ty.as_str())
            .collect::<Vec<_>>(),
        vec!["T"]
    );
    assert_eq!(show_method.return_type, "Binary");
}
