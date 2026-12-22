use crate::compiler::hir::{FunctionSignature, ModuleInterface, ParamSignature, ResolvedModule};
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::{
    parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
    SyntaxDeclarationPayload,
};
use crate::terlan_typeck::{lower_syntax_module_output_to_core, CoreExpr};

use super::*;

fn parameter(name: &str, default: Option<&str>) -> ParamSignature {
    ParamSignature {
        name: name.to_string(),
        annotation: "Int".to_string(),
        is_mutable: false,
        default: default.map(|source| {
            crate::terlan_syntax::parse_expr_as_syntax_output(source)
                .expect("valid test default expression")
        }),
        default_text: default.map(str::to_string),
    }
}

fn resolved_with_import() -> ResolvedModule {
    let mut provider = ModuleInterface {
        module: "sample.Options".to_string(),
        ..ModuleInterface::default()
    };
    provider.functions.insert(
        ("configure".to_string(), 3),
        FunctionSignature {
            name: "configure".to_string(),
            generic_params: Vec::new(),
            params: vec![
                parameter("first", Some("1")),
                parameter("second", Some("2")),
                parameter("third", Some("3")),
            ],
            return_type: "Int".to_string(),
            generic_bounds: Vec::new(),
            receiver_method: false,
            receiver_mutable: false,
            public: true,
            pure: false,
            docs: Vec::new(),
        },
    );
    ResolvedModule {
        name: "sample.Caller".to_string(),
        interface_map: HashMap::from([("sample.Options".to_string(), provider)]).into(),
        ..empty_resolved("sample.Caller")
    }
}

fn empty_resolved(name: &str) -> ResolvedModule {
    ResolvedModule {
        name: name.to_string(),
        function_symbols: HashMap::new(),
        local_type_names: HashMap::new(),
        imported_types: HashMap::new(),
        imported_traits: HashMap::new(),
        imported_constants: HashMap::new(),
        interface_map: HashMap::new().into(),
        interface: ModuleInterface {
            module: name.to_string(),
            ..ModuleInterface::default()
        },
        invalid_trait_headers: Vec::new(),
        diagnostics: Vec::new(),
    }
}

#[test]
fn imported_named_defaults_materialize_in_declaration_order() {
    let mut module = parse_module_as_syntax_output(
        "module sample.Caller.\n\
         pub run(): Int -> sample.Options.configure(third = 9).",
    )
    .expect("parse caller");
    materialize_default_call_arguments(&mut module, &resolved_with_import(), &[]);
    let SyntaxDeclarationPayload::Function { clauses, .. } = &module.declarations[0].payload else {
        panic!("function declaration");
    };
    let call = &clauses[0].body;
    assert_eq!(call.arity, 3);
    assert_eq!(call.arg_names, vec![None, None, None]);
    assert_eq!(call.children[1].text.as_deref(), Some("1"));
    assert_eq!(call.children[2].text.as_deref(), Some("2"));
    assert_eq!(call.children[3].text.as_deref(), Some("9"));
}

#[test]
fn imported_named_defaults_materialize_inside_trait_implementation_methods() {
    let mut module = parse_module_as_syntax_output(
        "module sample.Caller.
         pub type Builder.
         pub trait Build[T] { (value: T) build(): Int. }
         . impl Build[Builder] for Builder {
             (value: Builder) build(): Int -> sample.Options.configure(third = 9).
         }.",
    )
    .expect("parse implementation");
    materialize_default_call_arguments(&mut module, &resolved_with_import(), &[]);
    let SyntaxDeclarationPayload::TraitImpl { methods, .. } = &module.declarations[2].payload
    else {
        panic!("trait implementation");
    };
    let call = &methods[0].clauses[0].body;
    assert_eq!(call.arity, 3);
    assert_eq!(call.arg_names, vec![None, None, None]);
    assert_eq!(call.children[1].text.as_deref(), Some("1"));
    assert_eq!(call.children[2].text.as_deref(), Some("2"));
    assert_eq!(call.children[3].text.as_deref(), Some("9"));
}

#[test]
fn local_defaults_materialize_without_touching_unknown_calls() {
    let mut module = parse_module_as_syntax_output(
        "module sample.Local.\n\
         pub configure(first: Int = 1, second: Int = 2): Int -> first + second.\n\
         pub run(): Int -> configure(second = 7).",
    )
    .expect("parse local functions");
    let resolved = empty_resolved("sample.Local");
    materialize_default_call_arguments(&mut module, &resolved, &[]);
    let SyntaxDeclarationPayload::Function { clauses, .. } = &module.declarations[1].payload else {
        panic!("function declaration");
    };
    assert_eq!(clauses[0].body.arity, 2);
    assert_eq!(clauses[0].body.children[1].text.as_deref(), Some("1"));
    assert_eq!(clauses[0].body.children[2].text.as_deref(), Some("7"));
}

#[test]
fn script_request_constructor_materializes_imported_defaults() {
    let mut module = crate::terlan_syntax::parse_script_as_syntax_output(
        "import std.http.{Request, Response}.\nlet request = Request(headers = [{\"X-Test\", \"value\"}]); request.",
        "scripts.RequestDefaults",
    ).expect("parse request script");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&module);
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let original = module.clone();
    materialize_default_call_arguments(&mut module, &resolved, &[]);
    let clauses = module
        .declarations
        .iter()
        .find_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Function { name, clauses, .. } if name == "main" => {
                Some(clauses)
            }
            _ => None,
        })
        .expect("script main");
    let call = &clauses[0].body.children[0];
    assert_eq!(call.arity, 6, "{call:#?}");
    assert_eq!(call.children[1].text.as_deref(), Some("\"GET\""));
    assert_eq!(
        call.children[3].kind,
        crate::terlan_syntax::SyntaxExprKind::List
    );
    let core = lower_syntax_module_output_to_core(&original, &resolved);
    let main = core
        .functions
        .iter()
        .find(|function| function.name == "main")
        .unwrap();
    let CoreExpr::Let { bindings, .. } = main.clauses[0].body.core_expr.as_ref().unwrap() else {
        panic!("expected let expression");
    };
    let CoreExpr::ConstructorCall { args, .. } = &bindings[0].value else {
        panic!("expected request constructor");
    };
    assert_eq!(args.len(), 6, "{args:#?}");
}

/// Verifies imported valued-union defaults become represented Core values.
///
/// Inputs:
/// - A provider exporting an integer-represented valued union and a function
///   whose trailing parameter defaults to one of its arms.
/// - A consumer selected-importing the function and omitting that parameter.
///
/// Output:
/// - The imported call carries the represented integer as its second CoreIR
///   argument instead of retaining a type-name field access.
///
/// Transformation:
/// - Materializes the provider default, reruns imported constant
///   substitution, and lowers the completed call to backend-neutral CoreIR.
#[test]
fn imported_valued_union_defaults_retain_the_qualified_owner() {
    let provider = parse_interface_module_as_syntax_output(
        "module sample.Layout.\n\
         pub type MemoryOrder: Int = C = 0 | FORTRAN = 1.\n\
         pub eye(size: Int, order: MemoryOrder = MemoryOrder.C): Int.",
    )
    .expect("parse valued-union provider");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    let consumer = parse_module_as_syntax_output(
        "module sample.Caller.\n\
         import sample.Layout.{MemoryOrder, eye}.\n\
         pub run(): Int -> eye(3).",
    )
    .expect("parse valued-union default consumer");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;

    let core = lower_syntax_module_output_to_core(&consumer, &resolved);
    let run = core
        .functions
        .iter()
        .find(|function| function.name == "run")
        .expect("run function");

    assert_eq!(
        run.clauses[0].body.core_expr,
        Some(CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "sample.Layout".to_string(),
            function: "eye".to_string(),
            args: vec![
                CoreExpr::Int(3),
                CoreExpr::Cast {
                    expr: Box::new(CoreExpr::Int(0)),
                    target_type: crate::terlan_typeck::CoreType::Named(
                        "sample.Layout.MemoryOrder".into()
                    ),
                }
            ],
        })
    );
}

#[test]
fn selected_generic_struct_fields_follow_the_provider_layout() {
    let provider = parse_module_as_syntax_output(
        "module sample.Layout. pub struct Pair[T] { first: T, second: String }.",
    )
    .unwrap();
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    let mut caller = parse_module_as_syntax_output(
        r#"module sample.Caller.
           import sample.Layout.{Pair}.
           pub make(): Pair[Int] -> Pair[Int](second = "two", first = 1)."#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output_with_interfaces(&caller, &interfaces).module;
    materialize_default_call_arguments(&mut caller, &resolved, &[]);
    let SyntaxDeclarationPayload::Function { clauses, .. } =
        &caller.declarations.last().unwrap().payload
    else {
        panic!("expected caller function");
    };
    let call = &clauses[0].body;
    assert_eq!(call.arg_names, vec![None, None]);
    assert_eq!(call.children[1].text.as_deref(), Some("1"));
    assert_eq!(call.children[2].text.as_deref(), Some("\"two\""));
}

#[test]
fn local_struct_fields_materialize_in_declaration_order() {
    let mut module = parse_module_as_syntax_output(
        "module sample.StructFields.\n\
         struct Entry { name: String, body: String, code: String, operation: String }.\n\
         pub make(): Entry -> Entry(operation = \"op\", code = \"code\", name = \"name\", body = \"body\").",
    )
    .expect("parse local struct constructor");
    let resolved = empty_resolved("sample.StructFields");

    materialize_default_call_arguments(&mut module, &resolved, &[]);

    let SyntaxDeclarationPayload::Function { clauses, .. } = &module.declarations[1].payload else {
        panic!("function declaration");
    };
    let call = &clauses[0].body;
    assert_eq!(call.arg_names, vec![None, None, None, None]);
    assert_eq!(call.children[1].text.as_deref(), Some("\"name\""));
    assert_eq!(call.children[2].text.as_deref(), Some("\"body\""));
    assert_eq!(call.children[3].text.as_deref(), Some("\"code\""));
    assert_eq!(call.children[4].text.as_deref(), Some("\"op\""));
}
