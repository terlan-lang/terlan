use std::collections::HashMap;

use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
    FunctionSignature, ParamSignature,
};
use crate::terlan_syntax::{
    parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
};

#[test]
fn private_provider_helpers_are_not_callable_through_imports() {
    let provider = "module probe.Tools.
        helper(value: Int): Int -> value.
        pub read(value: Int): Int -> helper(value).";
    for (import, call) in [
        ("import probe.Tools.{helper}.", "helper(2)"),
        ("import probe.Tools.{helper as local}.", "local(2)"),
        ("import probe.Tools.", "Tools.helper(2)"),
    ] {
        let source = format!("module probe.Main. {import} pub run(): Int -> {call}.");
        let errors = crate::terlan_typeck::test_support::check_syntax_output_with_interface(
            &source, provider,
        );
        assert!(
            errors
                .iter()
                .any(|d| d.message.contains("probe.Tools.helper/1` is private")),
            "{errors:?}"
        );
    }
}

#[test]
fn private_overload_cannot_mask_or_extend_a_public_signature() {
    let provider = "module probe.Tools.
        read(value: Bool): Bool -> value.
        pub read(value: Int): Int -> value.";
    for (value, ty, valid) in [("2", "Int", true), ("true", "Bool", false)] {
        let source = format!(
            "module probe.Main. import probe.Tools. pub run(): {ty} -> Tools.read({value})."
        );
        let errors = crate::terlan_typeck::test_support::check_syntax_output_with_interface(
            &source, provider,
        );
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
    }
}

/// Verifies imported public struct type identity does not allow raw
/// construction outside the defining module.
///
/// Inputs:
/// - A provider interface declaring public struct `Point`.
/// - A consumer module importing that type and attempting `#Point { ... }`.
///
/// Output:
/// - Test passes when typechecking rejects the raw imported struct literal
///   before CoreIR/backend emission.
///
/// Transformation:
/// - Resolves a consumer against an explicit interface map and checks that
///   record construction visibility is enforced semantically, independent
///   of syntax acceptance.
#[test]
fn syntax_output_rejects_raw_imported_struct_construction_without_constructor() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.\n\
\n\
pub struct Point {\n\
    x: Int\n\
}.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module raw_imported_struct_construction_boundary.\n\
\n\
import provider.Point.\n\
\n\
pub make(): Dynamic ->\n\
    Point { x: 1 }.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("cannot raw-construct imported struct provider.Point")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported private struct fields cannot be read outside the provider.
///
/// Inputs:
/// - A provider interface declaring public struct `User` with private field
///   `#email`.
/// - A consumer importing `User` and attempting `user.#email`.
///
/// Output:
/// - Test passes when typechecking rejects cross-module private field access.
///
/// Transformation:
/// - Resolves the consumer against explicit interface metadata and checks that
///   preserved struct field visibility is enforced during expression
///   inference.
#[test]
fn syntax_output_rejects_imported_private_struct_field_access() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module private_import_boundary.\n\
\n\
import provider.User.\n\
\n\
pub email(user: User): String ->\n\
    user.#email.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("private field email on imported struct provider.User cannot be accessed outside defining module")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported private struct fields cannot be updated outside provider.
///
/// Inputs:
/// - A provider interface declaring public struct `User` with private field
///   `#email`.
/// - A consumer importing `User` and attempting `User { #email = ... }`.
///
/// Output:
/// - Test passes when typechecking rejects cross-module private field update.
///
/// Transformation:
/// - Checks construction visibility against imported interface metadata.
#[test]
fn syntax_output_rejects_imported_private_struct_field_update() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module private_import_update_boundary.\n\
\n\
import provider.User.\n\
\n\
pub update(user: User): User ->\n\
    User { #email: \"next@example.com\" }.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("private field email on imported struct provider.User cannot be accessed outside defining module")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported private struct fields cannot be pattern matched.
///
/// Inputs:
/// - A provider interface declaring public struct `User` with private field
///   `#email`.
/// - A consumer importing `User` and matching `User { #email = email }`.
///
/// Output:
/// - Test passes when typechecking rejects cross-module private field pattern.
///
/// Transformation:
/// - Checks record-pattern visibility against imported interface metadata.
#[test]
fn syntax_output_rejects_imported_private_struct_field_pattern() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module private_import_pattern_boundary.\n\
\n\
import provider.User.\n\
\n\
pub read(user: User): String ->\n\
    case user {\n\
      User { #email: email } -> email\n\
    }.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("private field email on imported struct provider.User cannot be accessed outside defining module")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported public struct fields remain readable.
///
/// Inputs:
/// - A provider interface declaring public struct `User` with public field
///   `name`.
/// - A consumer importing `User` and reading `user.name`.
///
/// Output:
/// - Test passes when imported public field lookup typechecks without
///   diagnostics.
///
/// Transformation:
/// - Confirms imported struct field metadata is merged into expression
///   inference while preserving privacy checks for private fields.
#[test]
fn syntax_output_accepts_imported_public_struct_field_access() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module public_import_boundary.\n\
\n\
import provider.User.\n\
\n\
pub name(user: User): String ->\n\
    user.name.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies missing imported module members produce member diagnostics.
///
/// Inputs:
/// - A provider interface for `provider.Users` with one public function.
/// - A consumer importing `provider.Users` and passing `Users.missing` as a
///   function value.
///
/// Output:
/// - Test passes when typechecking reports that the imported module has no
///   exported `missing` function.
///
/// Transformation:
/// - Resolves the consumer against the provider interface and exercises the
///   module-member function value path before ordinary struct field access can
///   produce a misleading fallback diagnostic.
#[test]
fn syntax_output_rejects_missing_imported_module_member_function_value() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module provider.Users.\n\
\n\
pub index(value: Int): Int ->\n\
    value.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse provider interface fixture: {:?}", err));
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let module = parse_module_as_syntax_output(
        "\
module consumer.\n\
\n\
import provider.Users.\n\
\n\
pub run(f: (Int) -> Int): Int ->\n\
    f(1).\n\
\n\
pub value(): Int ->\n\
    run(Users.missing).\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("module `provider.Users` has no exported function `missing`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

type FixtureSignature<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a str);

/// Builds a minimal imported module interface with public function signatures.
///
/// Inputs:
/// - `module`: fully qualified provider module name.
/// - `functions`: function names, parameter names/types, and return types.
///
/// Output:
/// - `ModuleInterface` suitable for import-resolution/typecheck unit tests.
///
/// Transformation:
/// - Populates both compatibility function lookup and overload lookup so tests
///   exercise the same interface shape produced by generated summaries.
fn public_function_interface(module: &str, functions: &[FixtureSignature<'_>]) -> ModuleInterface {
    let mut interface = ModuleInterface {
        dependency_modules: Default::default(),
        module: module.to_string(),
        docs: Vec::new(),
        public_types: HashSet::new(),
        private_types: HashSet::new(),
        opaque_types: HashSet::new(),
        type_params: HashMap::new(),
        type_bodies: HashMap::new(),
        type_variant_docs: HashMap::new(),
        struct_fields: HashMap::new(),
        type_docs: HashMap::new(),
        shapes: HashMap::new(),
        traits: HashMap::new(),
        trait_conformances: Vec::new(),
        constructors: HashMap::new(),
        functions: HashMap::new(),
        function_overloads: HashMap::new(),
        constants: HashMap::new(),
        const_functions: HashMap::new(),
        expression_macros: HashMap::new(),
        valued_unions: HashMap::new(),
        associated_constants: HashMap::new(),
    };

    for (name, params, return_type) in functions {
        let signature = FunctionSignature {
            name: (*name).to_string(),
            generic_params: Vec::new(),
            params: params
                .iter()
                .map(|(param_name, annotation)| ParamSignature {
                    name: (*param_name).to_string(),
                    annotation: (*annotation).to_string(),
                    is_mutable: false,
                    default: None,
                    default_text: None,
                })
                .collect::<Vec<_>>(),
            return_type: (*return_type).to_string(),
            generic_bounds: Vec::new(),
            receiver_method: false,
            receiver_mutable: false,
            public: true,
            pure: false,
            docs: Vec::new(),
        };
        let key = ((*name).to_string(), signature.params.len());
        interface.functions.insert(key.clone(), signature.clone());
        interface
            .function_overloads
            .entry(key)
            .or_default()
            .push(signature);
    }

    interface
}

/// Verifies ambiguous imported module-member function values resolve by call context.
///
/// Inputs:
/// - A provider interface for `provider.Users` with two public `index`
///   overloads.
/// - A consumer importing `provider.Users` and passing `Users.index` as a
///   function value.
///
/// Output:
/// - Test passes when typechecking uses `run`'s expected `(Int) -> Int`
///   parameter type to select the unary overload.
///
/// Transformation:
/// - Exercises the 0.0.5 contextual rule: module-member function values may be
///   overloaded when the surrounding call supplies an expected function type.
#[test]
fn syntax_output_resolves_ambiguous_imported_module_member_function_value_from_call_context() {
    let mut interfaces = HashMap::new();
    interfaces.insert(
        "provider.Users".to_string(),
        public_function_interface(
            "provider.Users",
            &[
                ("index", vec![("value", "Int")], "Int"),
                ("index", vec![("value", "Int"), ("step", "Int")], "Int"),
            ],
        ),
    );
    let module = parse_module_as_syntax_output(
        "\
module consumer.\n\
\n\
import provider.Users.\n\
\n\
pub run(f: (Int) -> Int): Int ->\n\
    f(1).\n\
\n\
pub value(): Int ->\n\
    run(Users.index).\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies ambiguous imported module-member function values resolve by return type.
///
/// Inputs:
/// - A provider interface for `provider.Users` with two public `index`
///   overloads.
/// - A consumer returning `Users.index` from a function with a function type
///   alias return.
///
/// Output:
/// - Test passes when typechecking uses the declared return type to select the
///   unary overload.
///
/// Transformation:
/// - Exercises the return-position contextual rule for module-member function
///   values without requiring a wrapper lambda.
#[test]
fn syntax_output_resolves_ambiguous_imported_module_member_function_value_from_return_context() {
    let mut interfaces = HashMap::new();
    interfaces.insert(
        "provider.Users".to_string(),
        public_function_interface(
            "provider.Users",
            &[
                ("index", vec![("value", "Int")], "Int"),
                ("index", vec![("value", "Int"), ("step", "Int")], "Int"),
            ],
        ),
    );
    let module = parse_module_as_syntax_output(
        "\
module consumer.\n\
\n\
import provider.Users.\n\
\n\
pub type Indexer = (Int) -> Int.\n\
\n\
pub value(): Indexer ->\n\
    Users.index.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies ambiguous imported module-member function values still need context.
///
/// Inputs:
/// - A provider interface for `provider.Users` with two public `index`
///   overloads.
/// - A consumer returning `Users.index` from a function whose return type does
///   not provide a function shape.
///
/// Output:
/// - Test passes when typechecking reports ambiguity because no function-valued
///   expected type is available.
///
/// Transformation:
/// - Protects ordinary field-access inference from guessing an overload when
///   the surrounding context is not a concrete function type.
#[test]
fn syntax_output_rejects_ambiguous_imported_module_member_function_value_without_function_context()
{
    let mut interfaces = HashMap::new();
    interfaces.insert(
        "provider.Users".to_string(),
        public_function_interface(
            "provider.Users",
            &[
                ("index", vec![("value", "Int")], "Int"),
                ("index", vec![("value", "Int"), ("step", "Int")], "Int"),
            ],
        ),
    );
    let module = parse_module_as_syntax_output(
        "\
module consumer.\n\
\n\
import provider.Users.\n\
\n\
pub value(): Dynamic ->\n\
    Users.index.\n",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer syntax output fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("module-member function value `Users.index` is ambiguous")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[cfg(test)]
#[path = "module_member_context_test.rs"]
mod module_member_context;
#[cfg(test)]
#[path = "transparent_union_alias_test.rs"]
mod transparent_union_alias;

#[test]
fn receiver_argument_resolves_imported_overload_using_callback_contract() {
    let interfaces = HashMap::from([(
        "provider.Users".to_string(),
        public_function_interface(
            "provider.Users",
            &[
                ("index", vec![("value", "Int")], "Int"),
                ("index", vec![("value", "Int"), ("step", "Int")], "Int"),
            ],
        ),
    )]);
    for (signature, accepted, arity) in [
        ("(Int) -> Int", true, 1),
        ("(Int, Int) -> Int", true, 2),
        ("(Int) -> Bool", false, 0),
    ] {
        let module = parse_module_as_syntax_output(&format!(
            r#"
module consumer.
import provider.Users.
type Handler = {signature}.
struct Site {{ path: String }}.
(site: Site) register(path: String, callback: Handler): Site -> site.
pub configure(site: Site): Site -> site.register("/", Users.index).
"#
        ))
        .unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
        let (diagnostics, calls) = crate::terlan_typeck::checked_receiver_calls::capture(|| {
            type_check_syntax_module_output(&module, &resolved)
        });
        assert_eq!(
            diagnostics.is_empty(),
            accepted,
            "{signature}: {diagnostics:?}"
        );
        if accepted {
            let core = calls.lower(|| {
                crate::terlan_typeck::lower_syntax_module_output_to_core(&module, &resolved)
            });
            let fun = core
                .functions
                .iter()
                .find(|fun| fun.name == "configure")
                .unwrap();
            let mut body = fun.clauses[0].body.core_expr.clone().unwrap();
            let mut selected = Vec::new();
            crate::terlan_typeck::visit_core_expr_mut(&mut body, &mut |expr| {
                if let crate::terlan_typeck::CoreExpr::RemoteFunRef {
                    module,
                    function,
                    arity,
                } = expr
                {
                    selected.push((module.clone(), function.clone(), *arity));
                }
            });
            assert_eq!(
                selected,
                vec![("provider.Users".to_owned(), "index".to_owned(), arity)],
                "{body:?}"
            );
        } else {
            assert!(
                format!("{diagnostics:?}").contains("does not match expected"),
                "{diagnostics:?}"
            );
        }
    }
}
