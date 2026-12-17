//! Adjacent behavioral tests; module identity and assertions are preserved.

use super::super::compile::compile_vm_module;
use super::*;
use crate::support::test_fs;
use std::fs;

#[test]
fn imported_source_closure_skips_already_compiled_project_modules() {
    let root = test_fs::temp_dir("std_source", "present_project_modules");
    let source_root = root.join("src");
    let module_root = source_root.join("app");
    let cache = root.join("cache");
    let provider_path = module_root.join("Provider.terl");
    let consumer_path = module_root.join("Consumer.terl");
    fs::create_dir_all(&module_root).expect("create project module root");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n",
    )
    .expect("write project manifest");
    fs::write(
        &provider_path,
        "module app.Provider.\n\npub value(): Int -> 42.\n",
    )
    .expect("write provider");
    fs::write(
        &consumer_path,
        "module app.Consumer.\n\nimport app.Provider.{value}.\n\npub answer(): Int -> value().\n",
    )
    .expect("write consumer");
    let state = CliState {
        incremental: true,
        cache_dir: Some(cache),
        out_dir: root.join("build"),
        ..CliState::default()
    };
    crate::commands::build::prepare_source_interfaces(
        &source_root,
        &state,
        vec![provider_path.clone(), consumer_path.clone()],
    )
    .expect("prepare project interfaces");
    let provider =
        compile_vm_module(&provider_path.to_string_lossy(), &state).expect("compile provider once");
    let consumer =
        compile_vm_module(&consumer_path.to_string_lossy(), &state).expect("compile consumer once");

    let imported = compile_imported_std_source_modules(
        &[&consumer.compiled.core, &provider.compiled.core],
        &consumer_path,
        &state,
    )
    .expect("compile only missing providers");
    fs::remove_dir_all(&root).expect("remove project fixture");

    assert!(
        imported
            .iter()
            .all(|module| module.compiled.core.module != "app.Provider"),
        "an implementation already in the application must not be compiled twice"
    );
}

#[test]
fn type_only_error_provider_retains_its_canonical_layout() {
    let state = CliState::default();
    let root = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "task_type_closure.terl",
        "module task_type_closure. import std.core.Task. \
         import std.core.{Error, Result, Task}. \
         pub observe(task: Task[Int]): Result[Int, Error] -> task.result().",
        state.diagnostic_format,
        None,
        state.native_policy,
        crate::validation::target_profile::TargetProfile::Vm,
    )
    .expect("compile typed Task observer")
    .core;
    let modules =
        compile_imported_std_source_modules(&[&root], Path::new("task_type_closure.terl"), &state)
            .expect("load value and type dependency closure");
    let error = modules
        .iter()
        .find(|module| module.compiled.core.module == "std.core.Error")
        .expect("type-only Error provider is required for managed identity");
    assert!(error.compiled.core.types.iter().any(|ty| {
        ty.name == "Error"
            && matches!(&ty.core_body,
            Some(crate::terlan_typeck::CoreType::Struct { fields, .. }) if fields.len() == 2)
    }));
    let cores = std::iter::once(&root)
        .chain(modules.iter().map(|module| &module.compiled.core))
        .collect::<Vec<_>>();
    crate::compiler::native_ir::NativeModule::lower_application(&cores)
        .expect("admit the declared Task Result with its canonical Error schema");
}

#[test]
fn qualified_option_payload_keeps_buffer_receivers_in_source_closure() {
    let state = CliState::default();
    let root = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "qualified_option_bytes.terl",
        r#"module qualified_option_bytes.
import std.core.Option.{Some, None}.
import std.vm.Bytes.
import std.vm.BitString.
make(): std.core.Option.Option[std.vm.Bytes.Bytes] -> Some(Bytes.from_list([1, 2])).
bits(): std.core.Option.Option[std.vm.BitString.BitString] -> Some(BitString.from_int_be(3, 5)).
pub check(): Bool -> (case make() { Some(value) -> value.length() == 2; None -> false })
and (case bits() { Some(value) -> value.bit_length() == 5; None -> false }).
"#,
        state.diagnostic_format,
        None,
        state.native_policy,
        crate::validation::target_profile::TargetProfile::Vm,
    )
    .expect("compile qualified Option consumer")
    .core;
    let modules = compile_imported_std_source_modules(
        &[&root],
        Path::new("qualified_option_bytes.terl"),
        &state,
    )
    .expect("load production source closure");
    let mut cores = vec![root];
    cores.extend(modules.into_iter().map(|module| module.compiled.core));
    crate::compiler::native_ir::prune_application_to_function_roots(
        &mut cores,
        &[("qualified_option_bytes".into(), "check".into(), 0)],
    )
    .expect("retain check closure");
    crate::compiler::native_ir::NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("lower qualified managed-buffer receivers through the production closure");
}

#[test]
fn selected_standard_receiver_import_keeps_its_implementation() {
    let state = CliState::default();
    let root = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "selected_standard_receiver.terl",
        r#"module selected_standard_receiver.
import std.core.Int.{checked_add}.
import std.core.Option.{Option}.
pub increment(value: Int): Option[Int] -> value.checked_add(1).
"#,
        state.diagnostic_format,
        None,
        state.native_policy,
        crate::validation::target_profile::TargetProfile::Vm,
    )
    .expect("compile selected standard receiver")
    .core;
    let modules = compile_imported_std_source_modules(
        &[&root],
        Path::new("selected_standard_receiver.terl"),
        &state,
    )
    .expect("load selected standard receiver implementation");
    let int = modules
        .iter()
        .find(|module| module.compiled.core.module == "std.core.Int")
        .expect("selected Int provider is required by the native closure");
    assert!(int
        .compiled
        .core
        .functions
        .iter()
        .any(|function| function.name == "checked_add" && function.arity == 2));

    let cores = std::iter::once(&root)
        .chain(modules.iter().map(|module| &module.compiled.core))
        .collect::<Vec<_>>();
    crate::compiler::native_ir::NativeModule::lower_application(&cores)
        .expect("lower selected standard receiver through the production closure");
}

#[test]
fn intrinsic_only_std_modules_keep_their_type_declarations() {
    let state = CliState::default();
    let root = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "alias_closure.terl",
        "module alias_closure. import std.core.Object. pub value(): Int -> 7.",
        state.diagnostic_format,
        None,
        state.native_policy,
        crate::validation::target_profile::TargetProfile::Vm,
    )
    .expect("compile alias consumer")
    .core;
    let modules =
        compile_imported_std_source_modules(&[&root], Path::new("alias_closure.terl"), &state)
            .expect("load std implementation closure");
    let object = &modules
        .iter()
        .find(|module| module.compiled.core.module == "std.core.Object")
        .expect("intrinsic-only provider remains part of the typed closure")
        .compiled
        .core;
    assert!(
        !object.constructors.is_empty()
            && object.constructors.iter().all(|constructor| {
                constructor
                    .implementation
                    .as_ref()
                    .is_some_and(|implementation| {
                        object
                            .functions
                            .iter()
                            .any(|function| function.name == implementation.function)
                    })
            }),
        "source constructor bodies must survive while intrinsic placeholders remain filtered"
    );
    assert!(object
        .types
        .iter()
        .any(|ty| ty.name == "Object" && ty.core_body.is_some()));
    assert!(object
        .constructors
        .iter()
        .any(|constructor| constructor.name == "Object"));
}
