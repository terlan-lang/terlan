use super::*;

#[test]
fn list_owner_preserves_elements_across_generic_constructor_calls() {
    let source = r#"module std.collections.List.
pub opaque type List[T].
pub constructor List[T] {
    (...items: T): List[T] -> items
}.
choose[T](left: List[T], right: List[T]): List[T] -> left.
pub (values: List[T]) copy(): List[T] -> choose(values, List[T]()).
pub (values: List[T]) empty(): List[T] -> choose(List(), values).
"#;
    let diagnostics = check_syntax_output(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let invalid = source.replace("choose(values, List[T]())", "choose(List(1), List(false))");
    assert!(check_syntax_output(&invalid)
        .iter()
        .any(|d| matches!(d.severity, DiagSeverity::Error)));
}

#[test]
fn zero_argument_constructor_keeps_owner_type_in_callback_list() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"module names.Events.
import std.collections.List.
import std.core.{Error, Result, Unit}.
pub struct Dispatcher[T] { #entries: List[(T) -> Result[Unit, Error]] }.
pub constructor Dispatcher[T] {
    (): Dispatcher[T] -> Dispatcher { #entries: List[(T) -> Result[Unit, Error]]() }
}.
"#,
        "std/collections/List.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn callback_annotation_cannot_specialize_an_implicit_receiver_parameter() {
    let diagnostics = check_syntax_output(
        r#"module names.Decoder.
trait Decode[Codec, Value] {
    (codec: Codec) decode(): Value.
}.
struct Decoder[T] { value: T }.
impl Decode[Int] for Decoder[T] {
    (codec: Decoder[T]) decode(): Int -> 1.
}.
process[Codec, Value](codec: Decode[Codec, Value], action: (Value) -> String): String ->
    action(codec.decode()).
struct Endpoint[Input] { decoder: Decoder[Input] }.
pub (endpoint: Endpoint[Input]) handle(action: (Input) -> String): String ->
    process(endpoint.decoder, (value: Input) -> action(value)).
"#,
    );
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.severity, DiagSeverity::Error)
                && diagnostic.message.contains("expected trait bound")
                && diagnostic.message.contains("Decode")
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn signatures_reject_unknown_and_unimported_types() {
    for (name, source) in [
        ("Nope", "pub f(value: Nope): Int -> value + 1."),
        ("Reslut", "pub f(value: Reslut[Int, String]): Int -> 1."),
        ("JsonError", "pub f(value: JsonError): Int -> 1."),
    ] {
        let diagnostics = check_syntax_output(&format!("module names.Unknown.\n{source}\n"));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                matches!(diagnostic.severity, DiagSeverity::Error)
                    && diagnostic.message.contains("unknown type")
                    && diagnostic.message.contains(name)
            }),
            "{name}: {diagnostics:?}"
        );
    }
}

#[test]
fn selected_constructors_retain_the_provider_owner_type_in_signatures() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module names.MissingSelection.\nimport std.core.Result.{Err, Ok}.\npub f(value: Result[Int, String]): Result[Int, String] -> value.\n",
        "std/core/Result.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn ordinary_imports_bind_types_and_constructors_together() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module names.Mixed.\nimport std.core.Result.{Err, Ok, Result}.\npub f(value: Result[Int, String]): Result[Int, String] -> value.\npub success(value: Ok[Int]): Result[Int, String] -> value.\n",
        "std/core/Result.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn ordinary_parent_imports_bind_default_type_exports() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module names.Http.\nimport std.http.{Request, Response}.\npub request(value: Request): Request -> value.\npub response(value: Response): Response -> value.\n",
        "std/http/Request.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn declared_generics_local_types_and_receiver_binders_remain_valid() {
    let diagnostics = check_syntax_output(
        "module names.Declared.\npub type Customer.\npub type Box[T] = {Atom[\"box\"], value: T}.\npub identity[Element](value: Element): Element -> value.\npub local(value: Customer): Customer -> value.\npub (input: Box[Item]) value(): Item -> case input { Box(value) -> value }.\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn shipped_signatures_resolve_declared_type_names() {
    use crate::terlan_hir::{
        resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
    };
    use crate::terlan_syntax::{
        parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
    };
    use std::{fs, path::Path};

    fn collect(directory: &Path, paths: &mut Vec<std::path::PathBuf>) {
        for entry in fs::read_dir(directory).expect("read shipped source directory") {
            let path = entry.expect("read shipped source entry").path();
            if path.is_dir() {
                if !matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("target" | ".terlan" | "node_modules" | "disabled")
                ) {
                    collect(&path, paths);
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext == "terl" || ext == "terli")
            {
                paths.push(path);
            }
        }
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths = Vec::new();
    collect(&root.join("std"), &mut paths);
    collect(&root.join("compiler/self_host/src"), &mut paths);
    paths.sort();
    let modules = paths
        .into_iter()
        .map(|path| {
            let source = fs::read_to_string(&path).expect("read shipped source");
            let parsed = if path.extension().is_some_and(|ext| ext == "terli") {
                parse_interface_module_as_syntax_output(&source)
            } else {
                parse_module_as_syntax_output(&source)
            };
            let module = parsed.unwrap_or_else(|error| panic!("{}: {error:?}", path.display()));
            (path, module)
        })
        .collect::<Vec<_>>();
    let mut interfaces = HashMap::new();
    for (_, module) in &modules {
        interfaces.insert(
            module.module_name.clone(),
            syntax_module_output_to_interface(module),
        );
    }
    let mut failures = Vec::new();
    for (path, module) in &modules {
        let own = syntax_module_output_to_interface(module);
        let mut pending = own.dependency_modules.into_iter().collect::<Vec<_>>();
        let mut selected = HashMap::new();
        while let Some(name) = pending.pop() {
            if selected.contains_key(&name) {
                continue;
            }
            if let Some(interface) = interfaces.get(&name) {
                pending.extend(interface.dependency_modules.iter().cloned());
                selected.insert(name, interface.clone());
            }
        }
        let resolved = resolve_syntax_module_output_with_interfaces(module, &selected).module;
        let normalized = crate::terlan_hir::normalize_trait_parameters(module, &selected);
        let (prepared, _) =
            super::super::prepare_syntax_constants_with_interfaces(&normalized, &selected);
        for diagnostic in
            super::super::interface_contract::check_interface_annotations(&prepared, &resolved)
        {
            failures.push(format!(
                "{}:{}: {}",
                path.display(),
                diagnostic.span.start,
                diagnostic.message
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "unresolved shipped type names:\n{}",
        failures.join("\n")
    );
}
