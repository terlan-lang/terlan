use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{
    lower_syntax_module_output_to_core, type_check_syntax_module_output, CoreImport,
    CoreImportKind, CoreModule, CoreType,
};

use super::qualify_application_nominal_types;

#[test]
fn type_parameters_shadow_imported_nominals_only_within_their_declaration() {
    let mut caller = checked_core(
        "module app.Consumer.
         pub type Window[Classification] = {next: Classification}.
         pub keep[Classification](value: Classification): Classification -> value.",
    );
    let mut ordinary = consumer(&["package.Source"]);
    caller.imports.append(&mut ordinary.imports);
    caller.functions.append(&mut ordinary.functions);
    let mut cores = [provider("package.Source"), caller];
    qualify_application_nominal_types(&mut cores);
    let caller = &cores[1];
    let parameter = CoreType::Named("Classification".to_string());
    let function = &caller.functions[0];
    assert_eq!(function.params[0].core_ty.as_ref(), Some(&parameter));
    assert_eq!(function.core_return_type.as_ref(), Some(&parameter));
    let Some(CoreType::Map(fields)) = &caller.types[0].core_body else {
        panic!("expected a keyed Window alias");
    };
    assert_eq!(fields[0].value, parameter);
    assert_eq!(
        caller.functions[1].core_return_type,
        Some(CoreType::List(Box::new(CoreType::Named(
            "package.Source.Classification".into()
        ))))
    );
}

#[test]
fn nested_record_pattern_identity_follows_the_same_import_rules_as_its_type() {
    use crate::terlan_typeck::{CoreCaseClause, CoreExpr, CorePattern};
    for (imports, expected) in [
        (vec!["package.Left"], "package.Left.Classification"),
        (vec!["package.Left", "package.Right"], "Classification"),
    ] {
        let mut caller = consumer(&imports);
        caller.functions[0].clauses[0].body.core_expr = Some(CoreExpr::Case {
            scrutinee: Box::new(CoreExpr::List(vec![])),
            clauses: vec![CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::List(vec![CorePattern::Record {
                    name: "Classification".into(),
                    fields: vec![],
                }]),
                guard: None,
                body: CoreExpr::Int(1),
            }],
        });
        let mut cores = vec![provider("package.Left"), provider("package.Right"), caller];
        qualify_application_nominal_types(&mut cores);
        let Some(CoreExpr::Case { clauses, .. }) = &cores[2].functions[0].clauses[0].body.core_expr
        else {
            panic!("case expression");
        };
        assert_eq!(
            clauses[0].pattern,
            CorePattern::List(vec![CorePattern::Record {
                name: expected.into(),
                fields: vec![],
            }])
        );
    }
}

#[test]
fn local_record_patterns_lower_with_canonical_receiver_identity() {
    let core = checked_core(
        "module app.Records.
         pub struct Item { name: String }.
         pub read(items: List[Item]): String ->
             case items { [Item {name: value}] -> value; _ -> \"none\" }.",
    );
    super::super::NativeModule::lower_application(&[&core])
        .expect("nested record pattern identifies the same managed record as its input");
}

#[test]
fn compiler_collection_qualification_keeps_one_nested_abi_identity() {
    for (name, expected) in [
        ("std.collections.Map.Map", "Map"),
        ("std.collections.Set.Set", "Set"),
        ("package.Custom.Map", "package.Custom.Map"),
        ("package.Custom.Set", "package.Custom.Set"),
    ] {
        let mut core = checked_core("module app.Collection. pub values(): List[Int] -> [].");
        let args = if name.ends_with(".Map") {
            vec![CoreType::String, CoreType::Int]
        } else {
            vec![CoreType::Int]
        };
        core.functions[0].core_return_type = Some(CoreType::List(Box::new(CoreType::Apply {
            constructor: name.to_string(),
            args: args.clone(),
        })));
        qualify_application_nominal_types(std::slice::from_mut(&mut core));
        assert_eq!(
            core.functions[0].core_return_type,
            Some(CoreType::List(Box::new(CoreType::Apply {
                constructor: expected.to_string(),
                args,
            })))
        );
    }
}

#[test]
fn record_union_patterns_and_construction_share_the_discriminated_layout() {
    let core = checked_core(
        "module app.RecordUnion.
         pub type Empty.
         pub struct Item { value: Int }.
         pub type Outcome = Empty | Item.
         pub read(item: Outcome): Int -> case item { Item {value: value} -> value; _ -> 0 }.
         pub produce(): Outcome -> Item {value: 42}.
         pub answer(): Int -> read(produce()).",
    );
    super::super::NativeModule::lower_application(&[&core])
        .expect("named record variants must lower through the closed union layout");
}

#[test]
fn record_patterns_use_boxed_union_physical_discriminants() {
    let core = checked_core(
        "module app.MixedRecordUnion.
         pub type Accepted.
         pub type Duplicate.
         pub struct OutOfOrder { expected: Int }.
         pub type Outcome = Accepted | Duplicate | OutOfOrder.
         pub read(outcome: Outcome): Int ->
             case outcome { OutOfOrder {expected: value} -> value; _ -> 0 }.",
    );
    super::super::NativeModule::lower_application(&[&core])
        .expect("record patterns must project through boxed mixed-union payloads");
}

#[test]
fn record_union_pattern_rejects_a_foreign_nominal_identity() {
    use crate::terlan_typeck::{CoreExpr, CorePattern};
    let mut core = checked_core(
        "module app.RecordUnion.
         pub type Empty.
         pub struct Item { value: Int }.
         pub type Outcome = Empty | Item.
         pub read(item: Outcome): Int -> case item { Item {value: value} -> value; _ -> 0 }.",
    );
    let Some(CoreExpr::Case { clauses, .. }) = &mut core.functions[0].clauses[0].body.core_expr
    else {
        panic!("case")
    };
    let CorePattern::Record { name, .. } = &mut clauses[0].pattern else {
        panic!("record")
    };
    *name = "foreign.Item".into();
    let error = super::super::NativeModule::lower_application(&[&core]).unwrap_err();
    assert!(
        error.to_string().contains("native_ir.record_identity"),
        "{error}"
    );
}

fn checked_core(source: &str) -> CoreModule {
    let syntax = parse_module_as_syntax_output(source).expect("parse module");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

fn provider(module: &str) -> CoreModule {
    checked_core(&format!(
        "module {module}.\n\npub struct Classification {{ name: String }}.\n"
    ))
}

fn consumer(imports: &[&str]) -> CoreModule {
    let mut core = checked_core("module app.Consumer.\n\npub values(): List[String] -> [].\n");
    core.imports.extend(imports.iter().map(|module| CoreImport {
        module: (*module).to_string(),
        kind: CoreImportKind::TypeModule,
    }));
    core.functions[0].core_return_type = Some(CoreType::List(Box::new(CoreType::Named(
        "Classification".to_string(),
    ))));
    core
}

#[test]
fn uniquely_imported_nominal_inside_list_gets_application_identity() {
    let mut cores = vec![provider("package.Types"), consumer(&["package.Types"])];
    qualify_application_nominal_types(&mut cores);

    assert_eq!(
        cores[1].functions[0].core_return_type,
        Some(CoreType::List(Box::new(CoreType::Named(
            "package.Types.Classification".to_string()
        ))))
    );
}

#[test]
fn one_import_can_select_a_declaration_and_a_module() {
    let mut cores = [
        provider("package.Types"),
        provider("package.Types.Classification"),
        consumer(&["package.Types.Classification"]),
        consumer(&["package.Types", "package.Types"]),
    ];
    qualify_application_nominal_types(&mut cores);
    for (core, expected) in [
        (&cores[2], "Classification"),
        (&cores[3], "package.Types.Classification"),
    ] {
        assert_eq!(
            core.functions[0].core_return_type,
            Some(CoreType::List(Box::new(CoreType::Named(
                expected.to_owned()
            ))))
        );
    }
}

#[test]
fn collapsed_module_default_nominals_get_one_application_identity() {
    let provider = checked_core("module package.Item.\n\npub struct Item { value: Int }.\n");
    let mut local = provider.clone();
    local.functions = checked_core("module package.Item.\n\npub value(): Int -> 1.\n").functions;
    local.functions[0].core_return_type = Some(CoreType::Named("package.Item".to_string()));

    qualify_application_nominal_types(std::slice::from_mut(&mut local));
    assert_eq!(
        local.functions[0].core_return_type,
        Some(CoreType::Named("package.Item.Item".to_string()))
    );

    let mut imported = consumer(&["package.Item"]);
    imported.functions[0].core_return_type = Some(CoreType::List(Box::new(CoreType::Named(
        "package.Item".to_string(),
    ))));
    let mut cores = vec![provider, imported];
    qualify_application_nominal_types(&mut cores);
    assert_eq!(
        cores[1].functions[0].core_return_type,
        Some(CoreType::List(Box::new(CoreType::Named(
            "package.Item.Item".to_string()
        ))))
    );
}

#[test]
fn ambiguous_imported_nominal_remains_unqualified() {
    let mut cores = vec![
        provider("package.Left"),
        provider("package.Right"),
        consumer(&["package.Left", "package.Right"]),
    ];
    qualify_application_nominal_types(&mut cores);

    assert_eq!(
        cores[2].functions[0].core_return_type,
        Some(CoreType::List(Box::new(CoreType::Named(
            "Classification".to_string()
        ))))
    );
}

#[test]
fn module_qualified_nominals_resolve_only_through_unambiguous_imports() {
    for (imports, name, expected) in [
        (
            vec!["package.Types"],
            "Types.Classification",
            "package.Types.Classification",
        ),
        (
            vec!["package.Types.Classification"],
            "Types.Classification",
            "package.Types.Classification",
        ),
        (
            vec!["package.Types", "other.Types"],
            "Types.Classification",
            "Types.Classification",
        ),
        (
            vec!["package.Types"],
            "foreign.Types.Classification",
            "foreign.Types.Classification",
        ),
        (vec![], "Types.Classification", "Types.Classification"),
    ] {
        let mut caller = consumer(&imports);
        caller.functions[0].core_return_type =
            Some(CoreType::List(Box::new(CoreType::Named(name.into()))));
        let mut cores = vec![provider("package.Types"), provider("other.Types"), caller];
        qualify_application_nominal_types(&mut cores);
        assert_eq!(
            cores[2].functions[0].core_return_type,
            Some(CoreType::List(Box::new(CoreType::Named(expected.into())))),
            "{imports:?}/{name}"
        );
        let once = cores[2].functions[0].core_return_type.clone();
        qualify_application_nominal_types(&mut cores);
        assert_eq!(cores[2].functions[0].core_return_type, once);
    }
}

#[test]
fn fully_qualified_default_nominal_needs_no_import() {
    let provider = checked_core("module package.Item. pub opaque type Item.");
    let mut caller = consumer(&[]);
    caller.functions[0].core_return_type = Some(CoreType::Named("package.Item".into()));
    let mut cores = vec![provider, caller];
    qualify_application_nominal_types(&mut cores);
    assert_eq!(
        cores[1].functions[0].core_return_type,
        Some(CoreType::Named("package.Item.Item".into()))
    );
}

#[test]
fn default_nominal_does_not_replace_an_exact_parent_declaration() {
    let parent = checked_core("module package. pub opaque type Item.");
    let child = checked_core("module package.Item. pub opaque type Item.");
    let mut caller = consumer(&[]);
    caller.functions[0].core_return_type = Some(CoreType::Named("package.Item".into()));
    let mut cores = vec![parent, child, caller];
    qualify_application_nominal_types(&mut cores);
    assert_eq!(
        cores[2].functions[0].core_return_type,
        Some(CoreType::Named("package.Item".into()))
    );
}

#[test]
fn local_alias_shadows_an_implicitly_imported_opaque_type() {
    let provider = checked_core("module std.vm.Process. pub opaque type Entry[T].");
    let mut caller = checked_core(
        r#"module app.Consumer.
        type Empty = Atom["empty_probe"].
        type Entry[T] = {Atom["entry_probe"], value: T, offset: Int}.
        type Input[T] = Empty | Entry[T].
        pub get(value: String): Input[String] -> Entry(value, 1)."#,
    );
    let before = caller
        .types
        .iter()
        .find(|ty| ty.name == "Input")
        .unwrap()
        .core_body
        .clone();
    assert!(matches!(before, Some(CoreType::Union(_))));
    caller.imports.push(CoreImport {
        module: "std.vm.Process".into(),
        kind: CoreImportKind::TypeModule,
    });
    let mut ordinary = consumer(&["std.vm.Process"]);
    ordinary.functions[0].core_return_type = Some(CoreType::Apply {
        constructor: "Entry".into(),
        args: vec![CoreType::String],
    });
    let mut cores = [provider, caller, ordinary];
    qualify_application_nominal_types(&mut cores);
    assert_eq!(
        cores[1]
            .types
            .iter()
            .find(|ty| ty.name == "Input")
            .unwrap()
            .core_body,
        before
    );
    assert_eq!(
        cores[2].functions[0].core_return_type,
        Some(CoreType::Apply {
            constructor: "std.vm.Process.Entry".into(),
            args: vec![CoreType::String],
        })
    );
}
