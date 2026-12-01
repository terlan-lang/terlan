use super::*;
use serde_json::Value;

fn fixture(sources: &[(&str, &str)]) -> (tempfile::TempDir, Options, Value) {
    let root = tempfile::tempdir().unwrap();
    for (name, text) in sources {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let options = Options {
        input: "Root.d.ts".into(),
        namespace: Some("fixture.sdk".into()),
        output: root.path().join("generated"),
    };
    generate(root.path(), &options).unwrap();
    let bindings = serde_json::from_str(
        &std::fs::read_to_string(options.output.join("std/js/manifests/std_js_bindings.json"))
            .unwrap(),
    )
    .unwrap();
    (root, options, bindings)
}

fn module<'a>(bindings: &'a Value, name: &str) -> &'a Value {
    bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["module"] == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[test]
fn declaration_paths_are_readable_and_distinguish_normalized_siblings() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            export { Decorated } from "./@types/cache-entry";
            export { Plain } from "./@types/cache_entry";
            "#,
        ),
        (
            "@types/cache-entry.d.ts",
            "export interface Decorated { value: string }",
        ),
        (
            "@types/cache_entry.d.ts",
            "export interface Plain { flag: boolean }",
        ),
    ]);
    module(
        &bindings,
        "fixture.sdk.declarations.types.cache_entry.Plain",
    );
    let outputs = bindings["outputs"].as_array().unwrap();
    assert!(outputs
        .iter()
        .any(|entry| entry["module"].as_str().is_some_and(|path| {
            path.starts_with("fixture.sdk.declarations.types.cache_entry_")
                && path.ends_with(".Decorated")
        })));
    assert!(outputs
        .iter()
        .all(|entry| !entry["module"].as_str().unwrap().contains("file__40")));
}

#[test]
fn dependent_indexes_keep_declared_key_constraints_across_aliases() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Catalog {
            readonly docs: {
                readonly read: { readonly args: { id: string }; readonly result: string };
                readonly "copy-link": { readonly args: { id: string }; readonly result: string };
            };
            readonly queue: {
                readonly read: { readonly args: { index: number }; readonly result: boolean };
            };
        }
        export type Category = keyof Catalog;
        export type Action<C extends Category> = keyof Catalog[C];
        export type Entry<C extends Category, A extends Action<C>> = Catalog[C][A];
        export type Outcome<C extends Category, A extends Action<C>> =
            Entry<C, A> extends { readonly result: infer R } ? R : never;
        "#,
    )]);
    for (name, projection) in [
        ("Action", "KeyOf["),
        ("Entry", "Index["),
        ("Outcome", "InferRequired["),
    ] {
        let binding = module(&bindings, &format!("fixture.sdk.{name}"));
        let path = options.output.join(binding["source"].as_str().unwrap());
        let source = std::fs::read_to_string(path).unwrap();
        assert!(source.contains("C => std.js.StringKeys["), "{source}");
        assert!(source.contains(projection), "{source}");
        if name != "Action" {
            assert!(source.contains("A => std.js.StringKeys["), "{source}");
        }
    }
}

#[test]
fn constructor_conditionals_retain_open_factory_types_and_signatures() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Tagged<T> = { readonly value: T };
        export type Constructor<T> = new (name: string) => T;
        export type AnyConstructor<T> = new (...args: any[]) => T;
        export type Annotated<T> = [...string[], T];
        export type Factory<T> = T extends abstract new (...args: any[]) => unknown
            ? (...args: ConstructorParameters<T>) => InstanceType<T> : T;
        export type Entry<T extends ((...args: never[]) => unknown) | (abstract new (...args: never[]) => unknown)> =
            Tagged<Factory<T>> |
            (T extends abstract new (...args: any[]) => unknown ? Tagged<InstanceType<T>> : never) |
            T;
        export type Recipe<T extends ((...args: never[]) => unknown) | (abstract new (...args: never[]) => unknown)> =
            Annotated<Factory<T>> |
            (T extends abstract new (...args: any[]) => unknown ? AnyConstructor<InstanceType<T>> : never) |
            T;
        "#,
    )]);
    let fixed = &module(&bindings, "fixture.sdk.Constructor")["typescript_constructor_signature"];
    assert_eq!(fixed["parameters"], serde_json::json!(["T"]));
    assert_eq!(fixed["instance"], "T");
    assert_eq!(fixed["factory"], "(std.js.String.JsString) -> T");
    let variadic =
        &module(&bindings, "fixture.sdk.AnyConstructor")["typescript_constructor_signature"];
    assert_eq!(
        variadic["factory"],
        "std.js.Callable.VariadicFunction[std.js.Callable.AnyArguments, T]"
    );
    let entry = module(&bindings, "fixture.sdk.Entry");
    let path = options.output.join(entry["source"].as_str().unwrap());
    let source = std::fs::read_to_string(path).unwrap();
    for expected in [
        "FunctionOrConstructor",
        "MapConstructorInstance",
        "Factory[T]",
    ] {
        assert!(source.contains(expected), "{source}");
    }
    assert!(!entry["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "new"));
    let constructor = member(module(&bindings, "fixture.sdk.Recipe"), "new");
    assert_eq!(constructor["kind"], "class_construct");
    assert_eq!(
        constructor["return_type"],
        "std.core.Option[std.js.Callable.ConstructorResult[T]]"
    );
    assert_eq!(
        constructor["parameters"][0]["type"],
        "std.js.Callable.ConstructorArguments[T]"
    );
    assert_eq!(constructor["parameters"][0]["rest"], true);
    assert_eq!(constructor["partial"], true);
}

#[test]
fn open_partial_parameters_keep_the_receiver_shape_and_exact_result() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Task { title: string; done?: boolean; }
        export interface Repository<T, ID> {
            update(id: ID, patch: Partial<T>): Promise<T | null>;
        }
        "#,
    )]);
    let update = member(module(&bindings, "fixture.sdk.Repository"), "update");
    assert_eq!(update["type_parameters"], serde_json::json!(["TPatch"]));
    assert_eq!(
        update["type_constraints"],
        serde_json::json!(["std.js.Record.Partial[T]"]),
    );
    assert_eq!(update["parameters"][0]["type"], "ID");
    assert_eq!(update["parameters"][1]["type"], "TPatch");
    assert_eq!(update["return_type"], "std.js.Promise[T | std.js.Null]");
    assert!(update["partial"].is_null());
    assert_eq!(
        module(&bindings, "fixture.sdk.Task")["typescript_record_shape"][1]["required"],
        false
    );
}

#[test]
fn iterable_defaults_and_branded_callback_projections_preserve_host_types() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            export type { LocalSource } from './local';
            declare const brand: unique symbol;
            export declare const visible: unique symbol;
            export type Reader<T> = () => T;
            export type BrandedReader = Reader<string> & { readonly [brand]: true };
            export type PublicSymbolReader = Reader<string> & { readonly [visible]: true };
            export interface Source {
                read<T>(values: () => Iterable<T> | null | undefined): BrandedReader;
                explicit(values: Iterable<string, boolean, number>): void;
            }
            "#,
        ),
        (
            "local.d.ts",
            "interface Iterable<T> { first(): T; }
             export interface LocalSource { read(): Iterable<string>; }",
        ),
    ]);
    let source = module(&bindings, "fixture.sdk.Source");
    let read = member(source, "read");
    assert_eq!(
        read["parameters"][0]["type"],
        "() -> (std.js.Iterable[T, std.js.Unknown, std.js.Unknown] | std.js.Null | std.js.Undefined)"
    );
    assert_eq!(read["return_type"], "fixture.sdk.BrandedReader");
    assert_eq!(
        member(source, "explicit")["parameters"][0]["type"],
        "std.js.Iterable[std.js.String.JsString, Bool, std.js.Number.JsNumber]"
    );
    let projection = member(
        module(&bindings, "fixture.sdk.BrandedReader"),
        "as_callback",
    );
    assert_eq!(projection["kind"], "identity");
    assert_eq!(projection["return_type"], "() -> std.js.String.JsString");
    assert!(bindings["outputs"].as_array().unwrap().iter().all(|entry| {
        entry["module"] != "fixture.sdk.PublicSymbolReader"
            || entry["members"]
                .as_array()
                .unwrap()
                .iter()
                .all(|member| member["name"] != "as_callback")
    }));
    let local_source = module(&bindings, "fixture.sdk.declarations.local.LocalSource");
    assert_eq!(
        member(local_source, "read")["return_type"],
        "fixture.sdk.declarations.local.Iterable[std.js.String.JsString]",
    );
}

#[test]
fn partial_callback_results_keep_the_bound_target_and_optional_record() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export declare function persist<T extends Record<PropertyKey, unknown>>(
            target: T,
            options?: { encode?: (value: T) => string; decode?: (value: string) => Partial<T>; }
        ): T;
        export type Store = typeof persist;
        "#,
    )]);
    let storage = module(&bindings, "fixture.sdk.Store");
    let call = member(storage, "call");
    assert_eq!(call["parameters"][0]["type"], "T");
    assert_eq!(call["parameters"][1]["optional"], true);
    assert_eq!(call["return_type"], "T");
    let abbreviated_call = member(storage, "call_without_options");
    assert_eq!(abbreviated_call["receiver_alias_of"], "call");
    assert_eq!(abbreviated_call["arity"], 2);
    let options = call["parameters"][1]["type"]
        .as_str()
        .unwrap()
        .strip_suffix("[T]")
        .unwrap();
    let constructor = member(module(&bindings, options), "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["encode", "decode"])
    );
    assert_eq!(constructor["parameters"][1]["optional"], true);
    assert_eq!(
        constructor["parameters"][1]["type"],
        "(std.js.String.JsString) -> std.js.Record.Partial[T]"
    );
}

#[test]
fn readonly_rest_arguments_keep_raw_union_elements() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Child { text: string; }
        export interface Renderer {
            render(name: string, ...values: readonly (string | Child | null)[]): number;
        }
        "#,
    )]);
    let render = member(module(&bindings, "fixture.sdk.Renderer"), "render");
    let rest = &render["parameters"][1];
    assert_eq!(render["kind"], "method");
    assert_eq!(rest["rest"], true);
    assert_eq!(
        rest["type"],
        "std.js.ReadonlyArray[fixture.sdk.Child | std.js.Null | std.js.String.JsString]"
    );
}

#[test]
fn indexed_result_keeps_a_tail_independent_of_the_key() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Results { text: string; total: number; }
        export interface Reader {
            read<Key extends keyof Results>(key: Key, ...flags: readonly boolean[]): Results[Key];
            read(key: string, ...flags: readonly boolean[]): string | number;
            echo<Key extends keyof Results>(key: Key, value: Results[Key]): Results[Key];
            fallbackFirst(key: string, ...flags: readonly boolean[]): string | number;
            fallbackFirst<Key extends keyof Results>(key: Key, ...flags: readonly boolean[]): Results[Key];
        }
        "#,
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    let total = member(reader, "read_total");
    assert_eq!(total["fixed_key"], "total");
    assert_eq!(total["arity"], 2);
    assert_eq!(total["return_type"], "std.js.Number.JsNumber");
    assert_eq!(total["parameters"][0]["rest"], true);
    assert_eq!(total["parameters"][0]["type"], "std.js.ReadonlyArray[Bool]");
    assert!(!reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| matches!(
            entry["name"].as_str(),
            Some("echo_total" | "fallback_first_total")
        )));
}

#[test]
fn indexed_results_distinguish_literal_prefixes() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface First { item: string; }
        interface Second { item: number; }
        export interface Reader {
            read<K extends keyof First>(uri: "https://example.test/first", key: K, ...flags: readonly boolean[]): First[K];
            read<K extends keyof Second>(uri: "https://example.test/second", key: K, ...flags: readonly boolean[]): Second[K];
        }
        "#,
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (label, result) in [
        ("first", "std.js.String.JsString"),
        ("second", "std.js.Number.JsNumber"),
    ] {
        let operation = member(reader, &format!("read_{label}_item"));
        assert_eq!(operation["fixed_key"], "item");
        assert_eq!(
            operation["fixed_key_prefix"],
            serde_json::json!([format!("https://example.test/{label}")]),
        );
        assert_eq!(operation["return_type"], result);
        assert_eq!(operation["parameters"][0]["rest"], true);
    }
}

#[test]
fn finite_dependent_method_keys_preserve_parameters_and_results() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Input { enabled: boolean; }
        export interface Output { name: string; }
        export interface Options { enabled: boolean; }
        export type Choice = (Output & { kind: "named" }) | { kind: "number"; value: number };
        export type OpenChoice = { kind: "known"; active: boolean } | { kind: string };
        interface Catalog {
            label: {
                create: { input: Input; output: Output };
                choose: { input: undefined; output: Choice };
                inspect: { input: undefined; output: OpenChoice };
            };
            counter: { read: { input: undefined; output: number } };
            empty: Readonly<Record<never, never>>;
        }
        type Target = keyof Catalog;
        type Action<T extends Target> = keyof Catalog[T];
        type Request<T extends Target, A extends Action<T>> =
            Catalog[T][A] extends { input: infer Input } ? Input : never;
        type Reply<T extends Target, A extends Action<T>> =
            Catalog[T][A] extends { output: infer Output } ? Output : never;
        export interface Service {
            invoke<T extends Target, A extends Action<T>>(
                target: T, action: A, input?: Request<T, A>, options?: Options
            ): Promise<Reply<T, A>>;
            invoke<R = unknown>(
                target: string, action: string, input?: unknown, options?: Options
            ): Promise<R>;
            broadFirst(target: string, action: string): unknown;
            broadFirst<T extends Target, A extends Action<T>>(target: T, action: A): Reply<T, A>;
        }
        "#,
    )]);
    let service = module(&bindings, "fixture.sdk.Service");
    let create = member(service, "invoke_label_create");
    assert_eq!(create["fixed_key_prefix"], serde_json::json!(["label"]));
    assert_eq!(create["fixed_key"], "create");
    assert_eq!(create["js_name"], "invoke");
    assert_eq!(create["parameters"][0]["type"], "fixture.sdk.Input");
    assert_eq!(create["parameters"][0]["optional"], true);
    assert_eq!(create["return_type"], "std.js.Promise[fixture.sdk.Output]");
    let read = member(service, "invoke_counter_read");
    assert_eq!(
        read["return_type"],
        "std.js.Promise[std.js.Number.JsNumber]"
    );
    assert_eq!(read["parameters"][0]["type"], "std.js.Undefined");
    assert_eq!(read["parameters"][1]["type"], "fixture.sdk.Options");
    assert_eq!(
        member(service, "invoke_label_choose")["return_type"],
        "std.js.Promise[fixture.sdk.Choice]"
    );
    assert_eq!(
        member(service, "invoke_label_inspect")["return_type"],
        "std.js.Promise[fixture.sdk.OpenChoice]"
    );
    assert!(service["members"].as_array().unwrap().iter().all(|entry| {
        let name = entry["name"].as_str().unwrap();
        !name.starts_with("broad_first_")
            && !name.starts_with("invoke_empty_")
            && name != "invoke_label_read"
            && name != "invoke_counter_create"
    }));
}

#[test]
fn dependent_method_programs_preserve_union_key_constraints_and_payloads() {
    use super::super::ts_parser_adapter::MethodProgram;
    use super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface Signals {
            navigation: { change: string; settled: number };
            window: { change: boolean };
        }
        type Target = keyof Signals;
        type Event<T extends Target> = keyof Signals[T];
        type Payload<T extends Target, E extends Event<T>> = Signals[T][E];
        export interface Listener {
            on<T extends Target, E extends Event<T>>(
                target: T, event: E, handler: (payload: Payload<T, E>) => void
            ): () => void;
            on<T = unknown>(target: string, event: string, handler: (payload: T) => void): () => void;
        }
        "#,
    )]);
    let encoded = &bindings["typescript_method_programs"]["fixture.sdk.Listener.on"];
    let program: MethodProgram = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(program.key_arity(), 2);
    let receiver = TsTypeRef::Named("fixture.sdk.Listener".into());
    let key = |name: &str| TsTypeRef::StringLiteral(name.into());
    let target = TsTypeRef::Union(vec![key("navigation"), key("window")]);
    let signature = program
        .clone()
        .evaluate_keyed(receiver.clone(), vec![target.clone(), key("change")])
        .unwrap();
    let TsTypeRef::Tuple(signature) = signature else {
        panic!("expected a projected signature, got {signature:?}");
    };
    let TsTypeRef::Callback { params, .. } = &signature[1].ty else {
        panic!("expected a typed callback, got {:?}", signature[1].ty);
    };
    let [TsTypeRef::Union(payloads)] = params.as_slice() else {
        panic!("expected a payload union, got {params:?}");
    };
    assert_eq!(payloads.len(), 2);
    assert!(payloads.contains(&TsTypeRef::Primitive(TsPrimitiveType::String)));
    assert!(payloads.contains(&TsTypeRef::Primitive(TsPrimitiveType::Boolean)));
    assert!(program
        .clone()
        .evaluate_keyed(receiver.clone(), vec![target, key("settled")],)
        .is_none());
    assert!(program
        .evaluate_keyed(
            receiver,
            vec![
                key("navigation"),
                TsTypeRef::Union(vec![key("change"), key("settled")])
            ],
        )
        .is_some());
}

#[test]
fn readonly_arrays_of_inline_string_choices_keep_their_exact_elements() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Preference {
            order?: readonly ("newest" | "oldest")[];
            readonly defaults: readonly ("newest" | "oldest")[];
        }
        "#,
    )]);
    let preference = module(&bindings, "fixture.sdk.Preference");
    let choices = "fixture.sdk.literals.PreferenceOrder";
    let array = format!("std.js.ReadonlyArray[{choices}]");
    let order = format!("std.core.Option[{array}]");
    assert_eq!(member(preference, "order")["return_type"], order);
    assert_eq!(
        member(preference, "set_order")["parameters"][0]["type"],
        order
    );
    let parameter = &member(preference, "construct")["parameters"][0];
    assert_eq!(parameter["type"], array);
    assert_eq!(parameter["optional"], true);
    let literals = module(&bindings, choices);
    member(literals, "newest");
    member(literals, "oldest");
    assert!(preference["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "set_defaults"));
}

#[test]
fn public_receiver_exposes_same_file_method_records() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "export type { Service as Gateway, Shared } from './service';",
        ),
        (
            "service.d.ts",
            r#"
            import type { Remote } from "./remote";
            export interface Request { readonly title: string; }
            export interface Shared { readonly value: boolean; }
            export type Reply =
                | { readonly kind: "ok"; readonly value: string }
                | { readonly kind: "error"; readonly reason: string };
            export interface Service {
                run(request: Request): Promise<Reply | null>;
                inspect(request: Request): Reply;
                relay(shared: Shared, remote: Remote): boolean;
            }
            "#,
        ),
        (
            "remote.d.ts",
            "export interface Remote { readonly id: number; }",
        ),
    ]);
    let gateway = module(&bindings, "fixture.sdk.Gateway");
    assert_eq!(
        member(gateway, "run")["parameters"][0]["type"],
        "fixture.sdk.Gateway.Request"
    );
    assert_eq!(
        member(gateway, "run")["return_type"],
        "std.js.Promise[fixture.sdk.Gateway.Reply | std.js.Null]"
    );
    assert_eq!(
        member(gateway, "inspect")["return_type"],
        "fixture.sdk.Gateway.Reply"
    );
    let request = module(&bindings, "fixture.sdk.Gateway.Request");
    assert_eq!(
        member(request, "title")["return_type"],
        "std.js.String.JsString"
    );
    let reply = module(&bindings, "fixture.sdk.Gateway.Reply");
    assert_eq!(
        member(reply, "as_kind_error")["return_type"],
        "std.core.Option[fixture.sdk.Gateway.Reply.KindError]"
    );
    let error = module(&bindings, "fixture.sdk.Gateway.Reply.KindError");
    assert_eq!(
        member(error, "reason")["return_type"],
        "std.js.String.JsString"
    );
    let relay = member(gateway, "relay");
    assert_ne!(relay["parameters"][0]["type"], "fixture.sdk.Gateway.Shared");
    assert_ne!(relay["parameters"][1]["type"], "fixture.sdk.Gateway.Remote");
}

#[test]
fn browser_namespace_pick_exposes_checked_readonly_properties() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Guest {
            memory: Pick<WebAssembly.Memory, "buffer">;
            unsupported: Pick<WebAssembly.Memory, "grow">;
        }
        export type PublicGuest = Guest;
        "#,
    )]);
    let guest = module(&bindings, "fixture.sdk.PublicGuest");
    let memory = member(guest, "memory");
    assert_eq!(memory["return_type"], "fixture.sdk.PublicGuest.Memory");
    let selection = module(&bindings, memory["return_type"].as_str().unwrap());
    assert_eq!(
        member(selection, "buffer")["return_type"],
        "std.js.ArrayBuffer"
    );
    assert_eq!(
        member(selection, "construct")["js_names"],
        serde_json::json!(["buffer"])
    );
    assert!(selection["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| { !matches!(entry["name"].as_str(), Some("set_buffer" | "grow")) }));
    assert!(guest["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "unsupported"));
}

#[test]
fn closed_record_properties_keep_exact_keys_and_mutability() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Mode = "2d" | "webgl";
        export interface Support {
            readonly modes: Record<Mode, boolean>;
            frozen: Readonly<Record<Mode, boolean>>;
            dynamic: Record<string, boolean>;
        }
        export type PublicSupport = Support;
        "#,
    )]);
    let support = module(&bindings, "fixture.sdk.Support");
    let public = module(&bindings, "fixture.sdk.PublicSupport");
    assert_eq!(
        member(public, "modes")["return_type"],
        "fixture.sdk.PublicSupport.Modes"
    );
    let public_modes = module(&bindings, "fixture.sdk.PublicSupport.Modes");
    assert_eq!(member(public_modes, "set_webgl")["js_name"], "webgl");
    assert_eq!(
        member(support, "dynamic")["return_type"],
        "std.js.Record[Bool]"
    );
    for property in ["modes", "frozen"] {
        let path = member(support, property)["return_type"].as_str().unwrap();
        let record = module(&bindings, path);
        let constructor = member(record, "construct");
        assert_eq!(constructor["js_names"], serde_json::json!(["2d", "webgl"]));
        assert_eq!(constructor["parameters"][0]["type"], "Bool");
        assert_eq!(constructor["parameters"][1]["type"], "Bool");
        assert_eq!(member(record, "webgl")["return_type"], "Bool");
        assert_eq!(
            record["members"]
                .as_array()
                .unwrap()
                .iter()
                .any(|member| { member["name"] == "set_webgl" && member["js_name"] == "webgl" }),
            property == "modes",
        );
    }
}

#[test]
fn mixed_literal_unions_keep_only_the_declared_string_alternatives() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Settings { readonly threshold: number; }
        export type Behavior = boolean | "top" | "hash" | Settings;
        export interface Config {
            behavior?: Behavior;
            enabled: true | "auto";
        }
        "#,
    )]);
    let config = module(&bindings, "fixture.sdk.Config");
    let behavior = module(&bindings, "fixture.sdk.Behavior");
    assert_eq!(
        member(config, "behavior")["return_type"],
        "std.core.Option[fixture.sdk.Behavior]"
    );
    assert_eq!(
        member(config, "set_behavior")["parameters"][0]["type"],
        "std.core.Option[fixture.sdk.Behavior]"
    );
    let enabled = member(config, "enabled")["return_type"].as_str().unwrap();
    assert!(enabled.contains("fixture.sdk.literals.BooleanTrue"));
    assert!(enabled.contains("fixture.sdk.literals.ConfigEnabled"));
    let enabled_literals = module(&bindings, "fixture.sdk.literals.ConfigEnabled");
    member(enabled_literals, "auto");
    let behavior_literals = module(&bindings, "fixture.sdk.literals.BehaviorValue");
    member(behavior_literals, "top");
    member(behavior_literals, "hash");
    assert!(behavior["source"].is_string());
}

#[test]
fn typeof_imported_class_keeps_static_members_and_constructor_access() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import { AbstractBox as Base, ConcreteBox, HiddenBox } from './Reexports';
            export type PublicBase = typeof Base;
            export interface Registry {
                readonly base: typeof Base;
                readonly concrete: typeof ConcreteBox;
                readonly hidden: typeof HiddenBox;
                forward(values: readonly (typeof Base)[]): typeof Base;
            }
            "#,
        ),
        ("Reexports.d.ts", "export * from './Boxes';"),
        (
            "Boxes.d.ts",
            r#"
            export declare abstract class AbstractBox<T> {
                value: T;
                static get attributes(): string[];
                static create(): typeof AbstractBox;
                static #secret: string;
            }
            export declare class ConcreteBox {
                constructor(label: string);
                readonly label: string;
                static count: number;
            }
            export declare class HiddenBox {
                private constructor(label: string);
                static get label(): string;
            }
            "#,
        ),
    ]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let class = member(registry, "base")["return_type"].as_str().unwrap();
    assert_eq!(member(registry, "forward")["return_type"], class);
    assert_eq!(
        member(registry, "forward")["parameters"][0]["type"],
        format!("std.js.ReadonlyArray[{class}]"),
    );
    let base = module(&bindings, class);
    assert_eq!(member(base, "create")["return_type"], class);
    assert_eq!(
        member(base, "attributes")["return_type"],
        "std.js.Array[std.js.String.JsString]"
    );
    assert_eq!(base["members"].as_array().unwrap().len(), 2);
    let concrete = module(
        &bindings,
        member(registry, "concrete")["return_type"]
            .as_str()
            .unwrap(),
    );
    let constructor = member(concrete, "new");
    assert_eq!(constructor["kind"], "construct");
    assert!(constructor["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".ConcreteBox"));
    assert_eq!(
        constructor["parameters"][0]["type"],
        "std.js.String.JsString"
    );
    let hidden = module(
        &bindings,
        member(registry, "hidden")["return_type"].as_str().unwrap(),
    );
    assert_eq!(hidden["members"].as_array().unwrap().len(), 1);
    member(hidden, "label");
}

#[test]
fn esm_exports_follow_the_runtime_entry_points_reexports() {
    use super::super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TypeProgram};
    use crate::support::js_binding_registry::TypeScriptValueShape;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Root.d.ts"),
        r#"
        import { parse } from './types';
        /** Package export name. */
        export { parse as interpret };
        /** Compatibility name. */
        export declare const interpretAgain: typeof parse;
        export { current, define } from './types';
        export type { decode } from './types';
        "#,
    )
    .unwrap();
    std::fs::write(
        root.path().join("types.d.ts"),
        r#"
        /**
         * Parses a label.
         * @param label Optional input.
         */
        export declare function parse(label?: string): string;
        export declare function decode(): string;
        /** Captured label. */
        export interface Snapshot {
            /** Display text. */
            label: string;
        }
        export type SnapshotOptions = {
            /** Display label for the snapshot. */
            displayLabel: string;
        };
        /** The current snapshot. */
        export declare const current: Snapshot;
        type LabelOf<T> = T extends { label: infer Label } ? Label : never;
        export declare function define<const T extends Snapshot>(input: T): { selected: LabelOf<T> } & T;
        "#,
    )
    .unwrap();
    let mut manifest =
        declaration_manifest(root.path(), Path::new("Root.d.ts"), "fixture.sdk").unwrap();
    manifest
        .module_exports
        .push(super::super::ts_input_manifest::TsModuleExport {
            path: "Root.d.ts".into(),
            module: "fixture.sdk.Exports".into(),
            specifier: "fixture-package/runtime".into(),
        });
    let options = Options {
        input: "inputs.json".into(),
        namespace: None,
        output: root.path().join("generated"),
    };
    std::fs::write(
        root.path().join(&options.input),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();
    generate(root.path(), &options).unwrap();
    for path in [
        "fixture/sdk/Exports.terl",
        "fixture/sdk/Exports.terli",
        "std/summaries/fixture.sdk.Exports.typi",
    ] {
        let source = std::fs::read_to_string(options.output.join(path)).unwrap();
        assert!(
            source.contains(concat!(
                " * Package export name.\n *\n",
                " * Parses a label.\n * @param label Optional input.\n */\npub interpret("
            )),
            "{path}"
        );
        assert!(
            source.contains(concat!(
                " * Compatibility name.\n *\n",
                " * Parses a label.\n * @param label Optional input.\n */\npub interpret_again("
            )),
            "{path}"
        );
        assert!(
            source.contains(" * The current snapshot.\n */\npub current("),
            "{path}"
        );
    }
    let snapshot = std::fs::read_to_string(
        options
            .output
            .join("fixture/sdk/declarations/types/Snapshot.terl"),
    )
    .unwrap();
    assert!(snapshot.contains(" * Captured label.\n */\npub"));
    assert!(snapshot.contains(" * Display text.\n */\npub (receiver: Snapshot) label("));
    let options_source = std::fs::read_to_string(
        options
            .output
            .join("fixture/sdk/declarations/types/SnapshotOptions.terl"),
    )
    .unwrap();
    assert!(options_source.contains(concat!(
        " * @property display_label Display label for the snapshot.\n",
        " */\npub type SnapshotOptions = {display_label:"
    )));
    let bindings: Value = serde_json::from_str(
        &std::fs::read_to_string(options.output.join("std/js/manifests/std_js_bindings.json"))
            .unwrap(),
    )
    .unwrap();
    let exports = module(&bindings, "fixture.sdk.Exports");
    assert_eq!(exports["members"].as_array().unwrap().len(), 4);
    let function = member(exports, "interpret");
    assert_eq!(function["kind"], "module_function");
    assert_eq!(function["js_name"], "interpret");
    assert_eq!(function["js_module"], "fixture-package/runtime");
    assert_eq!(function["arity"], 1);
    assert_eq!(function["parameters"][0]["optional"], true);
    let alias = member(exports, "interpret_again");
    assert_eq!(alias["kind"], "module_function");
    assert_eq!(alias["js_name"], "interpretAgain");
    assert_eq!(alias["parameters"], function["parameters"]);
    let current = member(exports, "current");
    assert_eq!(current["kind"], "module_value");
    assert_eq!(current["arity"], 0);
    assert_eq!(
        current["return_type"],
        "fixture.sdk.declarations.types.Snapshot"
    );
    let define = member(exports, "define");
    assert_eq!(define["kind"], "module_function");
    assert_eq!(define["js_name"], "define");
    assert_eq!(define["js_module"], "fixture-package/runtime");
    assert!(define["return_type"]
        .as_str()
        .unwrap()
        .starts_with("std.js.TypeScript.Evaluate[Atom[\"fixture.sdk.Exports.CheckDefine1\"]"));
    let check = &module(&bindings, "fixture.sdk.Exports.CheckDefine1")["typescript_type_program"];
    assert_eq!(check["runtime_result"], true);
    let program: TypeProgram = serde_json::from_value(check.clone()).unwrap();
    let input = parse_ts_declaration_file(
        "export type Input = { label: 'ready'; execute: (context: { input: string }) => string };",
    )
    .unwrap();
    let TsDeclaration::TypeAlias(input) = &input.declarations[0] else {
        panic!("expected an argument type");
    };
    let result = program.evaluate(vec![input.ty.clone()]).unwrap();
    let shape = super::super::ts_dom_module_mapping::record_shapes::runtime_value(&result).unwrap();
    let TypeScriptValueShape::Application {
        constructor,
        arguments,
    } = shape
    else {
        panic!("expected an intersection");
    };
    assert_eq!(constructor, "std.js.Intersection.Intersection");
    let [TypeScriptValueShape::Record(selected), TypeScriptValueShape::Record(original)] =
        arguments.as_slice()
    else {
        panic!("expected both record views");
    };
    assert_eq!(selected[0].key, "selected");
    assert_eq!(
        selected[0].value,
        TypeScriptValueShape::Type("std.js.String.Literal[Atom[\"ready\"]]".into()),
    );
    assert!(original.iter().any(|field| field.key == "execute"
        && matches!(field.value, TypeScriptValueShape::Function { .. })));
    let source =
        std::fs::read_to_string(options.output.join(exports["source"].as_str().unwrap())).unwrap();
    assert!(!source.contains("opaque type Exports"), "{source}");
    assert!(
        source.contains("@source-module fixture-package/runtime"),
        "{source}"
    );
    let skipped: Value = serde_json::from_str(
        &std::fs::read_to_string(options.output.join("std/js/manifests/std_js_skipped.json"))
            .unwrap(),
    )
    .unwrap();
    let skipped = skipped["skipped"].as_array().unwrap();
    for name in ["fixture.sdk.interpret", "fixture.sdk.current"] {
        assert!(
            skipped.iter().all(|entry| entry["source"] != name),
            "{skipped:?}"
        );
    }
}

#[test]
fn queried_generic_function_keeps_provider_types_and_the_record_return() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import { createProxy } from "./provider";
            export type ProxyService = typeof createProxy;
            export interface Tokens { proxy: ProxyService; }
            "#,
        ),
        (
            "provider.d.ts",
            r#"
            export interface Backend { get(key: string): string; }
            export declare function createProxy<T extends Record<PropertyKey, unknown>>(
                record: T,
                name: string,
                backend: Backend,
                options?: { decode?: (stored: string) => Partial<T> }
            ): T;
            "#,
        ),
    ]);
    let service = module(&bindings, "fixture.sdk.ProxyService");
    let call = member(service, "call");
    assert_eq!(call["kind"], "call");
    assert_eq!(call["partial"], true);
    assert_eq!(call["arity"], 5);
    assert_eq!(call["parameters"].as_array().unwrap().len(), 4);
    assert_eq!(call["parameters"][3]["optional"], true);
    let abbreviated = member(service, "call_without_options");
    assert_eq!(abbreviated["arity"], 4);
    assert_eq!(abbreviated["receiver_alias_of"], "call");
    assert_eq!(call["return_type"], "T");
    assert_eq!(call["parameters"][0]["type"], "T");
    assert_eq!(call["property_key_bounds"], serde_json::json!(["T"]));
    assert_eq!(
        call["parameters"][2]["type"],
        "fixture.sdk.declarations.provider.Backend"
    );
    let source =
        std::fs::read_to_string(options.output.join(service["source"].as_str().unwrap())).unwrap();
    assert!(
        source.contains("import type std.js.Record.{PropertyKeyed, RawValue}."),
        "{source}"
    );
    assert!(
        source.contains("[PropertyKeyed[T], RawValue[T]]"),
        "{source}"
    );
    let tokens = module(&bindings, "fixture.sdk.Tokens");
    assert_eq!(
        member(tokens, "proxy")["return_type"],
        "fixture.sdk.ProxyService"
    );
}

#[test]
fn explicit_callback_receivers_survive_in_constructor_and_call_signatures() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context { label: string; }
        export type Read = (this: Context, name: string) => number;
        export interface Hooks<Owner> {
          read: Read;
          notify: (this: Owner, name: string, ready: boolean) => void;
          unbound: (this: void, flag: boolean) => string;
        }
        "#,
    )]);
    let hooks = module(&bindings, "fixture.sdk.Hooks");
    assert_eq!(member(hooks, "read")["return_type"], "fixture.sdk.Read");
    assert_eq!(
        member(hooks, "notify")["return_type"],
        "fixture.sdk.callbacks.ReceiverProcedure2[Owner, std.js.String.JsString, Bool]"
    );
    assert_eq!(
        member(hooks, "unbound")["return_type"],
        "(Bool) -> std.js.String.JsString"
    );
    let read = module(&bindings, "fixture.sdk.Read");
    let factory = member(read, "from_function");
    assert_eq!(factory["kind"], "receiver_function");
    assert_eq!(
        factory["parameters"][0]["type"],
        "(fixture.sdk.Context, std.js.String.JsString) -> std.js.Number.JsNumber"
    );
    let call = member(read, "call_with_receiver");
    assert_eq!(call["kind"], "receiver_call");
    assert_eq!(call["parameters"][0]["type"], "fixture.sdk.Context");
    assert_eq!(call["return_type"], "std.js.Number.JsNumber");
    let notification = module(&bindings, "fixture.sdk.callbacks.ReceiverProcedure2");
    assert_eq!(
        member(notification, "from_function")["kind"],
        "receiver_procedure"
    );
    assert_eq!(
        member(notification, "call_with_receiver")["return_type"],
        "std.core.Unit"
    );
}

#[test]
fn partial_heritage_keeps_optional_metadata_and_exact_string_fields() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Envelope<Payload> {
            value: Payload;
            readonly fallback: Payload;
            readonly fresh: boolean;
        }
        export interface Response<T> extends Partial<Envelope<T>> {
            value: T;
            source?: "upstream" | "saved";
        }
        export interface CacheEntry {
            source: "saved" | "upstream";
        }
        "#,
    )]);
    let response = module(&bindings, "fixture.sdk.Response");
    assert_eq!(member(response, "value")["return_type"], "T");
    assert_eq!(
        member(response, "fallback")["return_type"],
        "std.core.Option[T]"
    );
    assert_eq!(
        member(response, "fresh")["return_type"],
        "std.core.Option[Bool]"
    );
    assert_eq!(
        member(response, "source")["return_type"],
        "std.core.Option[fixture.sdk.literals.ResponseSource]"
    );
    let source = module(&bindings, "fixture.sdk.literals.ResponseSource");
    let cache_source = module(&bindings, "fixture.sdk.literals.CacheEntrySource");
    for type_module in [source, cache_source] {
        assert_eq!(
            member(type_module, "upstream")["shape"]["value"],
            "upstream"
        );
        assert_eq!(member(type_module, "saved")["shape"]["value"], "saved");
    }
    let alias_count = ["ResponseSource", "CacheEntrySource"]
        .iter()
        .map(|name| {
            std::fs::read_to_string(
                options
                    .output
                    .join(format!("fixture/sdk/literals/{name}.terl")),
            )
            .unwrap()
        })
        .filter(|source| source.contains("= fixture.sdk.literals."))
        .count();
    assert_eq!(alias_count, 1);
}

#[test]
fn declaration_graph_keeps_raw_values_in_nested_host_records() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Status { readonly ready: boolean; }
        export interface MethodTable {
            readonly bridge: {
                readonly status: {
                    readonly parameters: undefined;
                    readonly displayName: string;
                    readonly result: Status;
                };
            };
            readonly notifications: {
                readonly "open-settings": { readonly parameters: undefined; readonly result: Status };
            };
        }
        export interface EventTable {
            readonly bridge: Readonly<Record<never, never>>;
        }
        "#,
    )]);
    let methods = module(&bindings, "fixture.sdk.MethodTable");
    assert_eq!(
        member(methods, "bridge")["return_type"],
        "{status: std.js.Record.ReadonlyField[{parameters: std.js.Record.ReadonlyField[std.js.Undefined], displayName: std.js.Record.ReadonlyField[std.js.String.JsString], result: std.js.Record.ReadonlyField[fixture.sdk.Status]}]}"
    );
    let notifications = module(&bindings, "fixture.sdk.records.MethodTableNotifications");
    assert_eq!(
        member(notifications, "open_settings")["js_name"],
        "open-settings"
    );
    assert_eq!(
        member(notifications, "open_settings")["return_type"],
        "{parameters: std.js.Record.ReadonlyField[std.js.Undefined], result: std.js.Record.ReadonlyField[fixture.sdk.Status]}"
    );
    let events = module(&bindings, "fixture.sdk.EventTable");
    assert_eq!(
        member(events, "bridge")["return_type"],
        "fixture.sdk.records.EmptyRecord"
    );
    let empty = module(&bindings, "fixture.sdk.records.EmptyRecord");
    assert_eq!(member(empty, "construct")["arity"], 0);
}

#[test]
fn boolean_singletons_keep_exact_values_and_full_boolean_unions() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
            export interface Gate {
                readonly flag?: true;
                read(): true;
                set(value: false): true;
                flexible(): true | false;
            }
            export type Accepted = true;
        "#,
    )]);
    let gate = module(&bindings, "fixture.sdk.Gate");
    let yes = "fixture.sdk.literals.BooleanTrue";
    let no = "fixture.sdk.literals.BooleanFalse";
    assert_eq!(
        member(gate, "flag")["return_type"],
        format!("std.core.Option[{yes}]")
    );
    assert_eq!(member(gate, "read")["return_type"], yes);
    assert_eq!(member(gate, "set")["parameters"][0]["type"], no);
    assert_eq!(member(gate, "flexible")["return_type"], "Bool");
    for (name, value) in [(yes, true), (no, false), ("fixture.sdk.Accepted", true)] {
        let literal = module(&bindings, name);
        assert_eq!(member(literal, "value")["shape"]["value"], value);
        assert_eq!(member(literal, "as_bool")["return_type"], "Bool");
    }
}

#[test]
fn numeric_literals_share_exact_host_types_across_signatures_and_aliases() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type One = 1;
        export type AlsoOne = 0x1;
        export type Zero = -0;
        type IsOne<T> = T extends 1 ? boolean : string;
        export type Match = IsOne<0x1>;
        export type Miss = IsOne<2>;
        export interface Numbers {
            readonly version: 1e0;
            choose(input: -1 | One): 1.5;
            reader(read: () => 1): void;
            readonly zero: 0;
        }
        "#,
    )]);
    let numbers = module(&bindings, "fixture.sdk.Numbers");
    assert_eq!(
        member(numbers, "version")["return_type"],
        "fixture.sdk.literals.Number1"
    );
    assert_eq!(
        member(numbers, "zero")["return_type"],
        "fixture.sdk.literals.Number0"
    );
    let choose = member(numbers, "choose");
    assert_eq!(
        choose["parameters"][0]["type"],
        "fixture.sdk.One | fixture.sdk.literals.NumberMinus1"
    );
    assert_eq!(
        member(numbers, "reader")["parameters"][0]["type"],
        "() -> fixture.sdk.literals.Number1"
    );
    let fractional = module(&bindings, choose["return_type"].as_str().unwrap());
    assert_eq!(member(fractional, "value")["shape"]["value"], 1.5);
    let negative = module(&bindings, "fixture.sdk.literals.NumberMinus1");
    assert_eq!(member(negative, "value")["shape"]["value"], -1);
    assert_eq!(
        member(negative, "as_number")["return_type"],
        "std.js.Number.JsNumber"
    );
    for name in ["One", "AlsoOne"] {
        let alias = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(member(alias, "value")["shape"]["value"], 1);
        let source =
            std::fs::read_to_string(options.output.join(alias["source"].as_str().unwrap()))
                .unwrap();
        assert!(source.contains("fixture.sdk.literals.Number1"), "{source}");
    }
    for (name, expected) in [("Match", "Bool"), ("Miss", "std.js.String.JsString")] {
        let alias = module(&bindings, &format!("fixture.sdk.{name}"));
        let source =
            std::fs::read_to_string(options.output.join(alias["source"].as_str().unwrap()))
                .unwrap();
        assert!(source.contains(expected), "{source}");
    }
}

#[test]
fn readonly_array_unions_preserve_raw_nullish_alias_values() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Flags = Record<string, boolean | null | undefined>;
        export type Choice = string | Flags | readonly (string | Flags | null | undefined)[] | null | undefined;
        export interface Host {
            value: Choice;
            optional?: readonly (string | Flags | null | undefined)[];
            read(): Choice;
            write(value: Choice): void;
        }
        "#,
    )]);

    let alias = module(&bindings, "fixture.sdk.Choice");
    let source =
        std::fs::read_to_string(options.output.join(alias["source"].as_str().unwrap())).unwrap();
    let (_, target) = source.split_once("pub type Choice =").unwrap();
    assert!(target.contains("std.js.ReadonlyArray[Flags | Null | JsString | Undefined]"));
    assert!(!target.contains("Option["));
    assert_eq!(target.matches("Null").count(), 2);
    assert_eq!(target.matches("Undefined").count(), 2);
    let host = module(&bindings, "fixture.sdk.Host");
    assert_eq!(member(host, "value")["return_type"], "fixture.sdk.Choice");
    assert_eq!(member(host, "read")["return_type"], "fixture.sdk.Choice");
    assert_eq!(
        member(host, "write")["parameters"][0]["type"],
        "fixture.sdk.Choice"
    );
    assert_eq!(
        member(host, "optional")["return_type"],
        "std.core.Option[std.js.ReadonlyArray[fixture.sdk.Flags | std.js.Null | std.js.String.JsString | std.js.Undefined]]"
    );
}

#[test]
fn callback_collections_preserve_their_host_signatures() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Input { name: string; }
        export interface Output { enabled: boolean; }
        export type Transform = (input: Input) => Output;
        export type Callback = (...args: never[]) => unknown;
        export type Annotated<C> = [...string[], C];
        export type Factory = Callback | Annotated<Callback> | (new (...args: never[]) => unknown);
        export type FactoryMap = Record<string, Factory>;
        export type ReceiverFactory = (this: never, ...args: never[]) => unknown;
        export type Provider = ReceiverFactory | (new (...args: never[]) => unknown);
        export type ProviderMap = Record<string, Provider>;
        export type Dispatch = (...args: never[]) => Output | Transform;
        export type DispatchMap = Record<string, Dispatch | Array<string | Dispatch>>;
        export interface Host {
            readonly transforms?: readonly Transform[];
            readonly factories: FactoryMap;
            readonly providers: ProviderMap;
            readonly dispatch: DispatchMap;
        }
        "#,
    )]);
    let factory_map = module(&bindings, "fixture.sdk.FactoryMap");
    let source =
        std::fs::read_to_string(options.output.join(factory_map["source"].as_str().unwrap()))
            .unwrap();
    assert!(
        source.contains("pub type FactoryMap = std.js.Record[Factory]"),
        "{source}"
    );
    let host = module(&bindings, "fixture.sdk.Host");
    let receiver_factory = module(&bindings, "fixture.sdk.ReceiverFactory");
    let receiver_source = std::fs::read_to_string(
        options
            .output
            .join(receiver_factory["source"].as_str().unwrap()),
    )
    .unwrap();
    assert!(
        receiver_source.contains("ReceiverFunctionWithArguments[Never, Never, Unknown]"),
        "{receiver_source}"
    );
    assert_eq!(
        member(host, "transforms")["return_type"],
        "std.core.Option[std.js.ReadonlyArray[fixture.sdk.Transform]]"
    );
    assert_eq!(
        member(host, "factories")["return_type"],
        "fixture.sdk.FactoryMap"
    );
    assert_eq!(
        member(host, "providers")["return_type"],
        "fixture.sdk.ProviderMap"
    );
    assert_eq!(
        member(host, "dispatch")["return_type"],
        "fixture.sdk.DispatchMap"
    );
    assert_eq!(
        member(
            module(&bindings, "fixture.sdk.ProviderMap"),
            "get_string_index"
        )["return_type"],
        "fixture.sdk.Provider | std.js.Undefined"
    );
    assert_eq!(
        member(host, "construct")["js_names"],
        serde_json::json!(["transforms", "factories", "providers", "dispatch"])
    );
}

#[test]
fn dependent_record_getters_keep_their_open_index_and_checked_closed_constructors() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type BindingMap<T> = T extends { label: string }
            ? { [Name in keyof T]?: string }
            : Record<string, string>;
        export interface Options<T> { readonly bindings?: BindingMap<NoInfer<T>>; }
        export type LabelBindings = BindingMap<{ label: string }>;
        export interface Label { label: string }
        export type Definition<T extends object> =
            Pick<{ value?: T; id: string }, "value" | "id"> &
            ({ inline: string; path?: never } | { inline?: never; path: string });
        export type LabelDefinition = Definition<Label>;
        export interface Registry {
            register<T extends object>(definition: Definition<T>): this;
        }
        declare const registry: Registry;
        export type RegisterLabel = typeof registry.register<Label>;
        "#,
    )]);
    let option = module(&bindings, "fixture.sdk.Options");
    assert_eq!(
        member(option, "bindings")["return_type"],
        "std.core.Option[fixture.sdk.BindingMap[T]]"
    );
    let closed_bindings = module(&bindings, "fixture.sdk.LabelBindings");
    assert_eq!(
        member(closed_bindings, "construct")["js_names"],
        serde_json::json!(["label"])
    );
    let definition = module(&bindings, "fixture.sdk.Definition");
    assert_eq!(
        member(definition, "value")["return_type"],
        "std.core.Option[T]"
    );
    for rendering in ["inline", "path"] {
        assert_eq!(
            member(definition, rendering)["return_type"],
            "std.core.Option[std.js.String.JsString]"
        );
    }
    let closed = module(&bindings, "fixture.sdk.LabelDefinition");
    assert_eq!(
        member(closed, "from_inline")["js_names"],
        serde_json::json!(["id", "inline"])
    );
    let source =
        std::fs::read_to_string(options.output.join(closed["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("Definition[Label]"), "{source}");
    let register = module(&bindings, "fixture.sdk.RegisterLabel");
    assert_eq!(
        member(register, "invoke")["parameters"][0]["type"],
        "fixture.sdk.LabelDefinition"
    );
}

#[test]
fn property_key_records_keep_all_index_domains_and_named_refinements() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
        export interface Metadata { readonly label?: string; }
        export type Indexed<Value> = Record<PropertyKey, Value>;
        export type Numeric = Record<number, string>;
        export type Symbolic = { readonly [key: symbol]: string };
        export type ReadonlyText = Readonly<Record<string, string>>;
        export interface NominalString { readonly [key: string]: string; }
        export interface ExplicitIndexes {
            readonly [key: string]: string;
            readonly [key: symbol]: string;
        }
        export type Refined = Metadata & Record<PropertyKey, unknown>;
        export type Required = { label: string } & Record<number | symbol, unknown>;
        export interface Client {
            read(target: Refined, key: PropertyKey): unknown;
            symbolIdentity(key: symbol): symbol;
        }
        export { Local } from "./Shadow";
        "#,
        ),
        (
            "Shadow.d.ts",
            r#"
        type PropertyKey = "title";
        export interface Local { read(key: PropertyKey): boolean; }
        "#,
        ),
    ]);
    let indexed = module(&bindings, "fixture.sdk.Indexed");
    let refined = module(&bindings, "fixture.sdk.Refined");
    for name in [
        "Indexed",
        "Numeric",
        "Symbolic",
        "ReadonlyText",
        "ExplicitIndexes",
        "Refined",
    ] {
        assert_eq!(
            module(&bindings, &format!("fixture.sdk.{name}"))["typescript_property_key_record"],
            true,
            "{name}",
        );
    }
    assert!(
        module(&bindings, "fixture.sdk.NominalString")["typescript_property_key_record"].is_null()
    );
    for (domain, key) in [
        ("string", "std.js.String.JsString"),
        ("number", "std.js.Number.JsNumber"),
        ("symbol", "std.js.Symbol"),
    ] {
        let getter_name = format!("get_{domain}_index");
        let setter_name = format!("set_{domain}_index");
        let getter = member(indexed, &getter_name);
        assert_eq!(getter["parameters"][0]["type"], key);
        assert_eq!(getter["return_type"], "Value | std.js.Undefined");
        assert_eq!(
            member(indexed, &setter_name)["parameters"][1]["type"],
            "Value"
        );
        assert_eq!(
            member(refined, &getter_name)["return_type"],
            "std.js.Unknown"
        );
        assert!(refined["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["name"] != setter_name));
    }
    assert_eq!(
        member(refined, "label")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(member(refined, "empty")["kind"], "shape_construct");
    let required = module(&bindings, "fixture.sdk.Required");
    assert!(required["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["name"] != "empty"));
    let client = module(&bindings, "fixture.sdk.Client");
    let key = member(client, "read")["parameters"][1]["type"]
        .as_str()
        .unwrap();
    for kind in [
        "std.js.String.JsString",
        "std.js.Number.JsNumber",
        "std.js.Symbol",
    ] {
        assert!(key.contains(kind), "{key}");
    }
    assert_eq!(
        member(client, "symbol_identity")["return_type"],
        "std.js.Symbol"
    );
    let local = module(&bindings, "fixture.sdk.Local");
    assert!(member(local, "read")["parameters"][0]["type"]
        .as_str()
        .unwrap()
        .ends_with(".PropertyKey"));
}

#[test]
fn closed_template_strings_have_checked_native_constructors() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Mode = `@${string}` | ` ${string}=${string}` | "raw";
        export type Numeric = `id-${number}`;
        type BindingMap<T> = T extends { text: string }
            ? { [P in keyof T]?: Mode }
            : Record<string, string>;
        export type TextBindings = BindingMap<{ text: string }>;
        "#,
    )]);
    let mode = module(&bindings, "fixture.sdk.Mode");
    let parser = member(mode, "from_string");
    assert_eq!(parser["kind"], "string_narrow");
    assert_eq!(parser["return_type"], "std.core.Option[fixture.sdk.Mode]");
    assert_eq!(parser["undefined_only"], true);
    assert_eq!(
        parser["string_templates"],
        serde_json::json!([[" ", "=", ""], ["@", ""], ["raw"]])
    );
    let bindings_record = module(&bindings, "fixture.sdk.TextBindings");
    let constructor = member(bindings_record, "construct");
    assert_eq!(constructor["js_names"], serde_json::json!(["text"]));
    assert_eq!(constructor["parameters"][0]["type"], "fixture.sdk.Mode");
    assert_eq!(constructor["parameters"][0]["optional"], true);
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|output| { output["module"] == "fixture.sdk.Numeric" }));
}

#[test]
fn property_callbacks_preserve_open_receiver_arguments_after_proving_the_alias_bounds() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type View<ElementType extends Element> =
            { invoke(element: ElementType): string }["invoke"];
        export type Controller<Host extends Element> =
            (new (...args: any[]) => Host) | ((...args: any[]) => Host | undefined);
        export type Recipe<F extends ((...args: any[]) => unknown) | (abstract new (...args: any[]) => unknown)> =
            F | (F extends abstract new (...args: any[]) => unknown
                ? (...args: ConstructorParameters<F>) => InstanceType<F> : never);
        export interface Component<Host extends HTMLElement> {
            view?: View<Host>;
            readonly controller?: Recipe<Controller<Host>>;
        }
        export interface Unbounded<Host> { view?: View<Host>; }
        export interface TooBroad<Host extends EventTarget> {
            view?: View<Host>;
            readonly controller?: Recipe<Controller<Host>>;
        }
        export type Definition<Host extends HTMLElement> =
            Pick<{ id: string }, "id"> & (
                { view: View<Host>; path?: never } |
                { view?: never; path: string }
            );
        "#,
    )]);
    for owner in ["Component", "Definition"] {
        let generated = module(&bindings, &format!("fixture.sdk.{owner}"));
        let getter = member(generated, "view");
        assert_eq!(
            getter["return_type"],
            "std.core.Option[(Host) -> std.js.String.JsString]"
        );
        assert_eq!(getter["undefined_only"], true);
        assert!(!generated["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|operation| operation["name"] == "set_view"));
    }
    for owner in ["Unbounded", "TooBroad"] {
        let generated = module(&bindings, &format!("fixture.sdk.{owner}"));
        assert!(generated["members"].as_array().unwrap().is_empty());
    }
    let controller = member(module(&bindings, "fixture.sdk.Component"), "controller");
    let controller_type = controller["return_type"].as_str().unwrap();
    assert!(controller_type.contains("VariadicConstructorOf[std.js.Callable.AnyArguments, Host]"));
    assert!(controller_type.contains("VariadicFunction[std.js.Callable.AnyArguments, Host]"));
    assert!(controller_type.contains("std.js.Callable.UndefinedOr[Host]"));
    assert_eq!(
        module(&bindings, "fixture.sdk.View")["callable_alias"],
        true
    );
}

#[test]
fn inline_readonly_dictionaries_share_an_index_getter_and_preserve_inheritance() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export namespace records {
            export interface ReadonlyDictionaryTest { occupied: boolean; }
        }
        export interface Parent<T> {
            readonly entries: Readonly<Record<string, T>>;
        }
        export interface Store extends Parent<string> {
            readonly headers?: Readonly<Record<string, string | null>>;
        }
        "#,
    )]);
    let view = "fixture.sdk.records.ReadonlyDictionary_2";
    let dictionary = module(&bindings, view);
    assert_eq!(dictionary["members"].as_array().unwrap().len(), 1);
    assert_eq!(
        member(dictionary, "get_string_index")["return_type"],
        "Value | std.js.Undefined"
    );
    let generic = module(&bindings, "fixture.sdk.Parent");
    assert_eq!(
        member(generic, "entries")["return_type"],
        format!("{view}[T]")
    );
    let store = module(&bindings, "fixture.sdk.Store");
    assert_eq!(
        member(store, "entries")["return_type"],
        format!("{view}[std.js.String.JsString]")
    );
    assert_eq!(
        member(store, "headers")["return_type"],
        format!("std.core.Option[{view}[std.js.Null | std.js.String.JsString]]")
    );
    assert_eq!(member(store, "headers")["undefined_only"], true);
}

#[test]
fn discriminated_results_keep_inline_readonly_dictionary_fields() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Result =
            | { readonly type: "accepted"; readonly metadata?: Readonly<Record<string, number>> }
            | { readonly type: "refused"; readonly metadata?: Readonly<Record<string, number>>; readonly reason: string };
        export interface Rule {
            evaluate(input: string): Result;
            readonly target: { readonly label?: string; readonly metadata?: Readonly<Record<string, number>> };
        }
        "#,
    )]);
    let result = module(&bindings, "fixture.sdk.Result");
    let view = "fixture.sdk.records.ReadonlyDictionary";
    let dictionary = format!("{view}[std.js.Number.JsNumber]");
    assert_eq!(
        member(result, "metadata")["return_type"],
        format!("std.core.Option[{dictionary}]"),
    );
    let accepted = member(result, "from_type_accepted");
    assert_eq!(accepted["parameters"][0]["type"], dictionary);
    assert_eq!(accepted["parameters"][0]["optional"], true);
    let refused = member(result, "as_type_refused");
    assert_eq!(
        refused["return_type"],
        "std.core.Option[fixture.sdk.Result.TypeRefused]"
    );
    let rule = module(&bindings, "fixture.sdk.Rule");
    assert_eq!(
        member(rule, "evaluate")["return_type"],
        "fixture.sdk.Result"
    );
    let target_path = member(rule, "target_")["return_type"].as_str().unwrap();
    let target = module(&bindings, target_path);
    assert_eq!(
        member(target, "metadata")["return_type"],
        format!("std.core.Option[{dictionary}]"),
    );
    assert_eq!(member(target, "metadata")["undefined_only"], true);
    let readonly = module(&bindings, view);
    assert_eq!(readonly["members"].as_array().unwrap().len(), 1);
    member(readonly, "get_string_index");
}

#[test]
fn default_receivers_check_alias_bounds_and_project_concrete_parameters() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Query<Choice> {
            find(value: Choice extends number ? number : string): boolean;
        }
        export type Search<Choice extends string | number = number> = Query<Choice>;
        export interface SearchDefaultTest { occupied: boolean; }
        export type Invalid<Choice extends number = string> = Query<Choice>;
        "#,
    )]);
    let default = module(&bindings, "fixture.sdk.SearchDefault_2");
    let find = member(default, "find");
    assert_eq!(find["parameters"][0]["type"], "std.js.Number.JsNumber");
    assert_eq!(find["return_type"], "Bool");
    for name in ["fixture.sdk.SearchDefault", "fixture.sdk.InvalidDefault"] {
        assert!(bindings["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["module"] != name));
    }
}

#[test]
fn method_callback_defaults_preserve_the_checked_parameter_types() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import type { Render } from "./view";
            export type View<Host extends Element = HTMLElement> = Render<Host>;
            export type Invalid<Host extends Element = string> = Render<Host>;
            export type WrongApplication = View<string>;
            export type MissingBound<Host> = Render<Host>;
            "#,
        ),
        (
            "view.d.ts",
            r#"
            export type Render<Host extends Element> = {
                render(host: Host): string;
            }["render"];
            "#,
        ),
    ]);

    let open = module(&bindings, "fixture.sdk.View");
    assert_eq!(open["callable_alias"], true);
    let source =
        std::fs::read_to_string(options.output.join(open["source"].as_str().unwrap())).unwrap();
    assert!(
        source.contains("pub type View[Host => std.js.Dom.Element]"),
        "{source}"
    );

    let default = module(&bindings, "fixture.sdk.ViewDefault");
    assert_eq!(default["callable_alias"], true);
    let source =
        std::fs::read_to_string(options.output.join(default["source"].as_str().unwrap())).unwrap();
    assert!(source
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .contains("pub type ViewDefault = (std.js.Dom.HTMLElement) -> std.js.String.JsString."));
    for name in ["InvalidDefault", "WrongApplication", "MissingBound"] {
        assert!(
            bindings["outputs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["module"] != format!("fixture.sdk.{name}")),
            "{name} was emitted with an invalid callback application. Skips: {}",
            bindings["skipped"]
        );
    }
}

#[test]
fn checked_keyed_methods_preserve_required_and_optional_record_arguments() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type RequiredKeys<T extends Record<string, unknown>> = string extends keyof T ? never : {
            [K in keyof T]-?: Record<never, never> extends Pick<T, K> ? never : K
        }[keyof T];
        type Params<T, K extends Extract<keyof T, string>> =
            T[K] extends { params?: infer P }
                ? P extends Record<string, unknown> ? P : Record<string, never>
                : Record<string, never>;
        type Args<T, K extends Extract<keyof T, string>> =
            RequiredKeys<Params<T, K>> extends never ? [params?: Params<T, K>] : [params: Params<T, K>];
        export interface Editor<T> {
            open<K extends Extract<keyof T, string>>(key: K, ...args: Args<T, K>): string;
            read<K extends Extract<keyof T, string>>(key: K, ...args: Args<T, K>): string;
        }
        export interface PagesFilterParamsTest { occupied: boolean; }
        export type Pages = Editor<{
            "app.details": { params: { itemId: string } };
            filter: { params: { term?: string } };
            home: {};
        }>;
        declare const editor: Pages;
        export type ReadHome = typeof editor.read<"home">;
        export type ReadUnknown = typeof editor.read<"unknown">;
        export type GeneratedPages = Record<"index", {}>;
        export type GeneratedEditor = Editor<GeneratedPages>;
        "#,
    )]);

    let pages = module(&bindings, "fixture.sdk.Pages");
    let details = member(pages, "open_app_details");
    assert_eq!(details["fixed_key"], "app.details");
    assert_eq!(details["parameters"][0]["optional"], false);
    let details_input = module(
        &bindings,
        details["parameters"][0]["type"].as_str().unwrap(),
    );
    let details_constructor = member(details_input, "construct");
    assert_eq!(
        details_constructor["js_names"],
        serde_json::json!(["itemId"])
    );
    assert_eq!(details_constructor["parameters"][0]["optional"], false);

    let filter = member(pages, "open_filter");
    assert_eq!(filter["parameters"][0]["optional"], true);
    let filter_input = filter["parameters"][0]["type"].as_str().unwrap();
    assert_ne!(filter_input, "fixture.sdk.PagesFilterParams");
    assert_eq!(
        member(pages, "read_filter")["parameters"][0]["type"],
        filter_input
    );
    let filter_constructor = member(module(&bindings, filter_input), "construct");
    assert_eq!(filter_constructor["js_names"], serde_json::json!(["term"]));
    assert_eq!(filter_constructor["parameters"][0]["optional"], true);

    let home = member(module(&bindings, "fixture.sdk.ReadHome"), "invoke");
    assert_eq!(home["parameters"][1]["type"], "std.js.Record[Never]");
    assert_eq!(home["parameters"][1]["optional"], true);
    let generated = module(&bindings, "fixture.sdk.GeneratedEditor");
    assert_eq!(member(generated, "open_index")["fixed_key"], "index");
    assert_eq!(
        member(generated, "open_index")["parameters"][0]["optional"],
        true
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.ReadUnknown"));
}

#[test]
fn inherited_promises_preserve_raw_payloads_and_declared_members() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
        import type { Promise as LocalPromise } from "./local";
        export interface Outcome { name: string; }
        export type MaybeOutcome = Outcome | undefined;
        export interface Reply extends Promise<MaybeOutcome> {
            readonly id: string;
        }
        export interface GenericReply<T> extends Promise<T> {
            readonly id: string;
        }
        export interface OwnView extends Promise<Outcome> {
            asPromise(): string;
        }
        export interface Shadow extends LocalPromise<Outcome> { id: string; }
        export interface Adapted extends Promise<{camelCase: string}> { id: string; }
        "#,
        ),
        ("local.d.ts", "export interface Promise<T> { value: T; }"),
    ]);
    let member_at = |owner, name| member(module(&bindings, owner), name);
    let view = member_at("fixture.sdk.Reply", "as_promise");
    assert_eq!(view["kind"], "identity");
    assert_eq!(
        view["return_type"],
        "std.js.Promise[fixture.sdk.Outcome | std.js.Undefined]"
    );
    assert_eq!(
        member_at("fixture.sdk.GenericReply", "as_promise")["return_type"],
        "std.js.Promise[T]"
    );
    let own = member_at("fixture.sdk.OwnView", "as_promise");
    assert_eq!(own["kind"], "method");
    assert_eq!(own["js_name"], "asPromise");
    for name in ["fixture.sdk.Shadow", "fixture.sdk.Adapted"] {
        assert!(module(&bindings, name)["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["name"] != "as_promise"));
    }
}

#[test]
fn readonly_value_queries_share_the_declaration_and_keep_synthetic_tables_separate() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import { tokenNames as renamed, mutable } from "./constants";
            declare function execute(): string;
            declare const HostCommands: { readonly status: "ready" };
            export interface Host {
                readonly commands: Readonly<{ execute: typeof execute }>;
                readonly commandStatus: typeof HostCommands;
                tokens: typeof renamed;
                readonly optional?: typeof renamed;
                readonly unsupported: typeof mutable;
            }
            export interface Other {
                readonly tokens: typeof renamed;
            }
            "#,
        ),
        (
            "constants.d.ts",
            r#"
            export declare const tokenNames: { readonly "$scope": "$scope" };
            export declare const mutable: { status: string };
            export interface TokenNamesTest { occupied: boolean; }
            "#,
        ),
    ]);
    let host = module(&bindings, "fixture.sdk.Host");
    let other = module(&bindings, "fixture.sdk.Other");
    let tokens = member(host, "tokens")["return_type"].as_str().unwrap();
    assert!(tokens.ends_with("TokenNames2"), "{tokens}");
    assert_eq!(member(other, "tokens")["return_type"], tokens);
    assert_eq!(
        member(host, "optional")["return_type"],
        format!("std.core.Option[{tokens}]")
    );
    let scope = member(module(&bindings, tokens), "scope");
    assert_eq!(scope["js_name"], "$scope");
    assert_eq!(
        member(
            module(&bindings, scope["return_type"].as_str().unwrap()),
            "as_string"
        )["return_type"],
        "std.js.String.JsString"
    );
    assert!(host["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "unsupported"));
    let commands = member(host, "commands")["return_type"].as_str().unwrap();
    let status = member(host, "command_status")["return_type"]
        .as_str()
        .unwrap();
    assert_ne!(commands, status);
    assert_eq!(
        member(module(&bindings, commands), "execute")["kind"],
        "method"
    );
    assert_eq!(
        member(module(&bindings, status), "status")["kind"],
        "property"
    );
}

#[test]
fn readonly_function_tables_return_private_symbol_handles_and_accept_typed_entries() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import { group } from "./factory";
            import type { Group } from "./factory";
            export type { Attributes as PublicAttributes } from "./factory";
            export interface Host {
                readonly view: Readonly<{ attrs: typeof group; name: string }>;
                use(value: Group): void;
            }
            "#,
        ),
        (
            "factory.d.ts",
            r#"
            declare const attrs: unique symbol;
            declare const props: unique symbol;
            declare const visible: unique symbol;
            export { visible };
            type Primitive = string | null | undefined;
            type Reader<T> = () => T;
            type Value<T> = T | Reader<T>;
            export type Attributes = Readonly<Record<string, Value<Primitive>>>;
            export type Group = {
                readonly [attrs]: Attributes;
                readonly [props]?: boolean;
            } | {
                readonly [attrs]?: Attributes;
                readonly [props]: boolean;
            };
            export type Visible = { readonly [visible]: Attributes };
            export type OptionalOnly = { readonly [attrs]: Attributes } | { readonly [props]?: boolean };
            export declare function group(values: Attributes): Group;
            "#,
        ),
    ]);
    let host = module(&bindings, "fixture.sdk.Host");
    assert_eq!(member(host, "view")["return_type"], "fixture.sdk.HostView");
    let view = module(&bindings, "fixture.sdk.HostView");
    let attrs = member(view, "attrs");
    assert_eq!(
        attrs["parameters"][0]["type"],
        "fixture.sdk.declarations.factory.Attributes"
    );
    let group = attrs["return_type"].as_str().unwrap();
    assert_eq!(member(host, "use")["parameters"][0]["type"], group);
    assert_eq!(module(&bindings, group)["members"], serde_json::json!([]));
    assert!(std::fs::read_to_string(
        options
            .output
            .join(module(&bindings, group)["source"].as_str().unwrap())
    )
    .unwrap()
    .contains("pub opaque type Group."));
    member(view, "name");
    let attributes = module(&bindings, "fixture.sdk.declarations.factory.Attributes");
    let entries = member(attributes, "from_entries");
    assert_eq!(entries["kind"], "record_entries");
    assert_eq!(entries["arity"], 1);
    assert_eq!(
        member(
            module(&bindings, "fixture.sdk.PublicAttributes"),
            "from_entries"
        )["return_type"],
        "PublicAttributes"
    );
    for contract in [
        entries["parameters"][0]["type"].as_str().unwrap(),
        member(attributes, "get_string_index")["return_type"]
            .as_str()
            .unwrap(),
    ] {
        assert!(
            contract.contains("() -> (") && contract.contains("std.js.Null"),
            "{contract}"
        );
        assert!(!contract.contains("Option["), "{contract}");
    }
    for name in ["Visible", "OptionalOnly"] {
        assert!(bindings["skipped"].as_array().unwrap().iter().any(|item| {
            item["source"]
                .as_str()
                .unwrap()
                .ends_with(&format!(".{name}"))
                && item["reason"] == "ts_bindgen.unsupported_property_key"
        }));
    }
}

#[test]
fn mixed_unions_accept_closed_records_with_raw_fields() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Recipe = { currentValue: boolean | string } | string;
        export type OptionalRecipe = { value?: boolean } | string;
        export type RenamedRecipe = { "current-value": boolean } | string;
        export type NullableRecipe = { value: boolean | undefined } | string;
        export interface Registry {
          install(recipe: Recipe): void;
        }
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    assert_eq!(
        member(registry, "install")["parameters"][0]["type"],
        "fixture.sdk.Recipe"
    );
    let source = std::fs::read_to_string(options.output.join("fixture/sdk/Recipe.terl")).unwrap();
    assert!(
        source.contains("{currentValue: Bool | JsString}"),
        "{source}"
    );
    assert_eq!(
        member(
            module(&bindings, "fixture.sdk.records.OptionalRecipe"),
            "construct"
        )["parameters"][0]["optional"],
        true
    );
    for name in ["RenamedRecipe", "NullableRecipe"] {
        assert!(!options
            .output
            .join(format!("fixture/sdk/{name}.terl"))
            .exists());
    }
}

#[test]
fn browser_dictionary_fields_survive_inheritance_and_indexed_access() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Settings extends RegistrationOptions { enabled?: boolean; }
        export type Credentials = WorkerOptions["credentials"];
        "#,
    )]);
    let settings = module(&bindings, "fixture.sdk.Settings");
    assert_eq!(
        member(settings, "scope")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    let constructor = member(settings, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["enabled", "scope", "type", "updateViaCache"])
    );
    assert_ne!(constructor["partial"], true);
    member(module(&bindings, "std.js.Dom.WorkerType"), "classic");
    member(
        module(&bindings, "std.js.Dom.ServiceWorkerUpdateViaCache"),
        "imports",
    );
    member(
        module(&bindings, "std.js.Dom.RequestCredentials"),
        "same_origin",
    );
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/Credentials.terl")).unwrap();
    assert!(source.contains("RequestCredentials"), "{source}");
}

#[test]
fn discriminated_record_unions_preserve_options_and_generic_re_exports() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Base { label?: string }
        export type Config<T> = Base & { decode?: (text: string) => T } &
          ({ retry: true; delay?: number } | { retry?: false; delay?: never });
        export type BooleanConfig = Config<boolean>;
        export type Choice<T> = T | ((...args: never[]) => T);
        export interface Host {
          install(config?: Choice<Config<unknown>>): void;
          open<T>(config?: Config<T>): T;
        }
        "#,
    )]);
    for (name, decoded) in [("Config", "T"), ("BooleanConfig", "Bool")] {
        let binding = module(&bindings, &format!("fixture.sdk.{name}"));
        let enabled = member(binding, "from_retry_true");
        assert_eq!(enabled["kind"], "shape_construct");
        assert_eq!(enabled["shape"]["value"][2][1]["value"], true);
        assert_eq!(enabled["parameters"].as_array().unwrap().len(), 3);
        assert_eq!(enabled["parameters"][1]["optional"], true);
        assert_eq!(
            enabled["parameters"][1]["type"],
            format!("(std.js.String.JsString) -> {decoded}")
        );
        let disabled = member(binding, "from_retry_false");
        assert_eq!(disabled["shape"]["value"][2][1]["value"], false);
        assert_eq!(disabled["parameters"].as_array().unwrap().len(), 2);
        let absent = member(binding, "without_retry");
        assert_eq!(absent["shape"]["value"].as_array().unwrap().len(), 2);
        assert_ne!(absent["partial"], true);
    }
    let source = std::fs::read_to_string(options.output.join("fixture/sdk/Config.terl")).unwrap();
    assert!(source.contains("pub from_retry_true[T]("), "{source}");
    let host = module(&bindings, "fixture.sdk.Host");
    let install = member(host, "install");
    assert_ne!(install["partial"], true);
    assert_eq!(
        install["parameters"][0]["type"],
        "fixture.sdk.Choice[fixture.sdk.Config[std.js.Unknown]]"
    );
    let choice = std::fs::read_to_string(options.output.join("fixture/sdk/Choice.terl")).unwrap();
    assert!(choice.contains("VariadicFunction"), "{choice}");
    let open = member(host, "open");
    assert_ne!(open["partial"], true);
    assert_eq!(open["parameters"][0]["type"], "fixture.sdk.Config[T]");
}

#[test]
fn bundled_core_defaults_resolve_through_the_pinned_library() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Reader {
            implicit(input: ReadableStream<Uint8Array>): void;
            explicit(input: ReadableStream<Uint8Array<ArrayBuffer>>): void;
        }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for name in ["implicit", "explicit"] {
        assert_eq!(
            member(reader, name)["parameters"][0]["type"],
            "std.js.Dom.ReadableStream[std.js.Uint8Array[std.js.ArrayBuffer]]"
        );
    }
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|output| !output["module"].as_str().unwrap().starts_with("std.js.")));
}

#[test]
fn bundled_core_defaults_respect_local_types_and_ambient_augmentation() {
    let (_, _, local) = fixture(&[(
        "Root.d.ts",
        "export interface Uint8Array<T = string> { readonly local: T }
         export interface Reader { read(input: Uint8Array): void }",
    )]);
    assert_eq!(
        member(module(&local, "fixture.sdk.Reader"), "read")["parameters"][0]["type"],
        "fixture.sdk.Uint8Array[std.js.String.JsString]"
    );

    let (_, _, augmented) = fixture(&[(
        "Root.d.ts",
        "declare global { interface ArrayBufferTypes { projectBuffer: string } }
         export interface Reader { read(input: Uint8Array): void; ready(): boolean }",
    )]);
    let reader = module(&augmented, "fixture.sdk.Reader");
    assert_eq!(member(reader, "ready")["return_type"], "Bool");
    assert!(reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|operation| operation["name"] != "read"));
}

#[test]
fn named_method_predicates_preserve_the_narrowed_parameter() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export type OptionalLabel = string | undefined;
         export interface Reader {
            check(label: string, input: unknown): input is ReadableStream<Uint8Array>;
            label?(input: unknown): input is string;
            nullable(input: unknown): input is OptionalLabel;
            incompatible(input: unknown): input is { 'raw-key': string };
            assertInput(input: unknown): asserts input is string;
            checkThis(): this is Reader;
        }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    let check = member(reader, "check");
    assert_eq!(check["predicate_subject"], 1);
    assert_eq!(
        check["return_type"],
        "std.core.Option[std.js.Dom.ReadableStream[std.js.Uint8Array[std.js.ArrayBuffer]]]"
    );
    let label = member(reader, "label");
    assert_eq!(label["predicate_subject"], 0);
    assert_eq!(label["optional_method"], true);
    assert_eq!(
        label["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(reader, "nullable")["return_type"],
        "std.core.Option[std.js.String.JsString | std.js.Undefined]"
    );
    for name in [
        "Reader.incompatible",
        "Reader.assertInput",
        "Reader.checkThis",
    ] {
        assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
            entry["source"] == name && entry["reason"] == "ts_bindgen.unsupported_type_predicate"
        }));
    }
}

#[test]
fn closed_defaults_preserve_string_key_record_field_names() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Entries = Record<string, unknown>;
         type Keys<T extends Entries> = {
             from: Extract<keyof T, string>;
             displayName: Extract<keyof T, string>;
         };
         export interface Host<T extends Entries = Entries, K extends Keys<T> = Keys<T>> {
             keys(): K;
         }
         export interface Registry { attach(callback: (host: Host) => string): void }",
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    assert_eq!(
        member(registry, "attach")["parameters"][0]["type"],
        "(fixture.sdk.Host[fixture.sdk.Entries, {from: std.js.String.JsString, displayName: std.js.String.JsString}]) -> std.js.String.JsString"
    );
}

#[test]
fn named_cleanup_results_and_optional_index_records_keep_the_host_contract() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Dispose = () => void;
         export type Cleanup = Dispose;
         type Match = string | boolean;
         export interface Criteria {
             [key: string]: Match | undefined;
             from?: Match;
             to?: Match;
         }
         export interface IncompatibleCriteria {
             [key: string]: string | undefined;
             to?: boolean;
         }
         export interface Host { register(criteria: Criteria): Cleanup }",
    )]);
    let cleanup = member(module(&bindings, "fixture.sdk.Host"), "register");
    assert_eq!(cleanup["return_type"], "() -> std.core.Unit");
    let constructor = member(module(&bindings, "fixture.sdk.Criteria"), "construct");
    assert_eq!(constructor["js_names"], serde_json::json!(["from", "to"]));
    assert_eq!(constructor["parameters"][0]["optional"], true);
    assert_eq!(constructor["parameters"][1]["optional"], true);
    assert!(
        module(&bindings, "fixture.sdk.IncompatibleCriteria")["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|member| member["name"] != "construct")
    );
}

#[test]
fn checked_queries_construct_records_distinguished_by_property_presence() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Adapter<T> { save(data: T): void }
        export type Settings<T extends object> = { id: string; data: T } &
            ({ storage?: undefined; save?: false } | { storage: 'disk' | Adapter<T>; save?: boolean });
        type NamedSettings<T extends object> = Settings<T> extends infer Config
            ? Config extends Settings<T> ? Omit<Config, 'id'> & { id?: string } : never
            : never;
        export type Data = { value: number };
        export interface Session<T> { readonly data: T }
        export interface Factory { <T extends object>(config: Settings<T>): Session<T> }
        declare const factory: Factory;
        export type Create = typeof factory<Data>;
        export type ConcreteSettings = Settings<Data>;
        export interface Host {
            register<T extends object>(name: string, config: NamedSettings<T> | (() => NamedSettings<T>)): this;
        }
        declare const host: Host;
        export type Register = typeof host.register<Data>;
        export type PlainSettings = { id: string; data: Data };
        export type CheckPlain = PlainSettings extends ConcreteSettings ? number : boolean;
        export type OptionalValue = string | undefined;
        type RequiresConversion = { value: OptionalValue };
        export type UnrepresentableSettings = Settings<RequiresConversion>;
        "#,
    )]);
    let configuration = module(&bindings, "fixture.sdk.ConcreteSettings");
    assert_eq!(
        member(configuration, "id")["return_type"],
        "std.js.String.JsString"
    );
    assert_eq!(
        member(configuration, "data")["return_type"],
        "fixture.sdk.Data"
    );
    assert_eq!(
        member(configuration, "save")["return_type"],
        "std.core.Option[Bool]"
    );
    let storage = member(configuration, "storage");
    assert_eq!(storage["undefined_only"], true);
    assert!(storage["return_type"]
        .as_str()
        .unwrap()
        .contains("fixture.sdk.Adapter[fixture.sdk.Data]"));
    let absent = member(configuration, "without_storage");
    assert_eq!(
        absent["shape"]["value"],
        serde_json::json!([
            ["id", {"kind": "argument", "value": 0}],
            ["data", {"kind": "argument", "value": 1}]
        ])
    );
    assert_eq!(absent["partial"], true);
    let disk = member(configuration, "from_storage_disk");
    assert_eq!(disk["shape"]["value"][2][1]["value"], "disk");
    assert_eq!(disk["parameters"][2]["optional"], true);
    let adapter = member(configuration, "from_storage_adapter");
    assert_eq!(
        adapter["parameters"][2]["type"],
        "fixture.sdk.Adapter[fixture.sdk.Data]"
    );
    let create = member(module(&bindings, "fixture.sdk.Create"), "invoke");
    assert_eq!(
        create["parameters"][0]["type"],
        "fixture.sdk.ConcreteSettings"
    );
    assert_eq!(
        create["return_type"],
        "fixture.sdk.Session[fixture.sdk.Data]"
    );
    let register = member(module(&bindings, "fixture.sdk.Register"), "invoke");
    assert_eq!(
        register["parameters"][1]["type"],
        "(() -> fixture.sdk.RegisterConfig) | fixture.sdk.RegisterConfig"
    );
    let named = member(
        module(&bindings, "fixture.sdk.RegisterConfig"),
        "without_storage",
    );
    assert_eq!(named["parameters"][1]["optional"], true);
    assert_eq!(named["shape"]["value"][0][0], "data");
    assert_eq!(named["shape"]["value"][1][0], "id");
    let unrepresentable = module(&bindings, "fixture.sdk.UnrepresentableSettings");
    assert!(unrepresentable["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["kind"] != "shape_construct"));
}

#[test]
fn record_unions_preserve_nullable_fields_finite_fields_and_open_string_cases() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Change =
            | { kind: "done"; path: string | null; move: "push" | "replace" }
            | { kind: "cancelled"; path: string | null; move: "push" | "replace"; message: string };
        export type Open =
            | { kind: "known"; example: string }
            | { kind: "other"; detail: number }
            | { kind: string };
        export interface Table { readonly change: { readonly result: Change; readonly parameters: undefined } }
        "#,
    )]);
    let change = module(&bindings, "fixture.sdk.Change");
    assert_eq!(
        member(change, "path")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(change, "move")["return_type"],
        "fixture.sdk.literals.ChangeMove"
    );
    let done = member(change, "from_kind_done");
    assert_eq!(
        done["parameters"][0]["type"],
        "std.js.Null | std.js.String.JsString"
    );
    assert_eq!(
        done["parameters"][1]["type"],
        "fixture.sdk.literals.ChangeMove"
    );
    assert!(!change["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|member| member["name"] == "message"));
    let open = module(&bindings, "fixture.sdk.Open");
    assert_eq!(
        member(open, "kind")["return_type"],
        "std.js.String.JsString"
    );
    assert_eq!(
        member(open, "from_kind")["parameters"][0]["type"],
        "std.js.String.JsString"
    );
    assert_eq!(
        member(open, "from_kind_known")["shape"]["value"][0][1]["value"],
        "known"
    );
    assert!(!open["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|member| member["name"] == "example"));
    let table = module(&bindings, "fixture.sdk.Table");
    assert_eq!(
        member(table, "change")["return_type"],
        "{result: std.js.Record.ReadonlyField[fixture.sdk.Change], parameters: std.js.Record.ReadonlyField[std.js.Undefined]}"
    );
}

#[test]
fn record_narrowing_checks_overlaps_and_reexports_generic_views() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Closed<T> = { kind: "known"; value: T } | { kind: "other" };
        export type PublicClosed = Closed<string>;
        export type Open = { kind: "known"; value: string; version?: number } | { kind: string };
        "#,
    )]);
    let closed = member(module(&bindings, "fixture.sdk.Closed"), "as_kind_known");
    assert_eq!(closed["kind"], "record_narrow");
    assert_eq!(closed["record_guard"].as_array().unwrap().len(), 1);
    assert_eq!(
        closed["return_type"],
        "std.core.Option[fixture.sdk.Closed.KindKnown[T]]"
    );
    let public = member(
        module(&bindings, "fixture.sdk.PublicClosed"),
        "as_kind_known",
    );
    assert_eq!(
        public["return_type"],
        "std.core.Option[fixture.sdk.PublicClosed.KindKnown[std.js.String.JsString]]"
    );
    assert_eq!(
        member(
            module(&bindings, "fixture.sdk.PublicClosed.KindKnown"),
            "value"
        )["return_type"],
        "T"
    );
    let open = member(module(&bindings, "fixture.sdk.Open"), "as_kind_known");
    assert_eq!(
        open["record_guard"],
        serde_json::json!([
            {"key": "kind", "optional": false, "check": {"kind": "literal", "value": "known"}},
            {"key": "value", "optional": false, "check": {"kind": "string"}},
            {"key": "version", "optional": true, "check": {"kind": "number"}}
        ])
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Open.KindKnown"), "version")["return_type"],
        "std.core.Option[std.js.Number.JsNumber]"
    );
}

#[test]
fn named_record_union_narrowing_proves_domains_across_generic_and_nested_arms() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Bridge =
            | { source: "bridge"; phase: "complete"; location: string | null }
            | { source: "bridge"; phase: "cancelled"; location: string | null; reason: string };
        export interface Platform<T> {
            readonly source: "linux" | "bsd";
            readonly phase: "complete";
            readonly location: string | null;
            readonly payload: T;
        }
        export interface Overlap {
            readonly source: string;
            readonly phase: string;
            readonly location: string | null;
        }
        export type Event = Bridge | Platform<boolean>;
        export type OverlappingEvent = Bridge | Overlap;
        "#,
    )]);
    let event = module(&bindings, "fixture.sdk.Event");
    let bridge = member(event, "as_bridge");
    assert_eq!(bridge["return_type"], "std.core.Option[fixture.sdk.Bridge]");
    assert_eq!(
        bridge["record_guard"],
        serde_json::json!([
            {"key": "source", "optional": false, "check": {"kind":"literal", "value":"bridge"}}
        ])
    );
    let platform = member(event, "as_platform");
    assert_eq!(
        platform["return_type"],
        "std.core.Option[fixture.sdk.Platform[Bool]]"
    );
    assert_eq!(platform["record_guard"][0]["check"]["kind"], "union");
    assert_eq!(
        platform["record_guard"][0]["check"]["value"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        member(event, "location")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(event, "phase")["return_type"],
        "fixture.sdk.literals.BridgePhase"
    );
    let overlapping = module(&bindings, "fixture.sdk.OverlappingEvent");
    assert_eq!(
        member(overlapping, "location")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert!(!overlapping["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["kind"] == "record_narrow"));
}

#[test]
fn callback_unions_preserve_signatures_and_raw_optional_slots() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Method<T extends unknown[]> = { invoke(...args: T): void }["invoke"];
        export type Handler = Method<[name: string]> | Method<[name: string, count?: number]>;
        export type Delay = number | ((attempt: number, cause?: string) => number);
        export interface EmptyMetadata {}
        export type WithMetadata = ((value?: string) => boolean) & EmptyMetadata;
        export type WithRequiredField = ((value?: string) => boolean) & { name: string };
        export interface Options { handler?: Handler; delay?: Delay; }
        "#,
    )]);
    let read = |name: &str| {
        let target = module(&bindings, &format!("fixture.sdk.{name}"));
        std::fs::read_to_string(options.output.join(target["source"].as_str().unwrap())).unwrap()
    };
    let handler = read("Handler");
    assert!(handler.contains("((JsString) -> Unit)"), "{handler}");
    assert!(
        handler.contains("((JsString, JsNumber | std.js.Undefined) -> Unit)"),
        "{handler}"
    );
    let delay = read("Delay");
    assert!(
        delay.contains("((JsNumber, JsString | std.js.Undefined) -> JsNumber)"),
        "{delay}"
    );
    let with_metadata = read("WithMetadata");
    assert!(
        with_metadata.contains("(std.js.String.JsString | std.js.Undefined) -> Bool"),
        "{with_metadata}"
    );
    let with_field = read("WithRequiredField");
    assert!(
        with_field.contains("pub opaque type WithRequiredField."),
        "{with_field}"
    );
    let with_field = module(&bindings, "fixture.sdk.WithRequiredField");
    assert_eq!(
        member(with_field, "name")["return_type"],
        "std.js.String.JsString"
    );
    assert_eq!(
        member(with_field, "call")["parameters"][0]["optional"],
        true
    );
    assert_eq!(member(with_field, "call")["return_type"], "Bool");
    let options = module(&bindings, "fixture.sdk.Options");
    member(options, "handler");
    member(options, "delay");
}

#[test]
fn explicit_method_queries_preserve_factories_returning_checked_callbacks_and_records() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Handler = { handle(path: string): void }["handle"];
        type CompileHook = { compile(prefix: string): Handler }["compile"];
        type Definition = { compileHook: (prefix: string) => (path: string) => void };
        type InvalidDefinition = { compileHook: () => boolean };
        type Allowed<T> = T extends { configuration: unknown } ? never : T;
        type Factory<T> = (...args: never[]) => T & (Handler | { compileHook?: CompileHook }) & Allowed<NoInfer<T>>;
        interface Registry {
            register<T>(name: string, factory: Factory<T> | (string | Factory<T>)[]): this;
            register<T, Config extends boolean | Record<string, string>>(name: string, factory: () => Config): this;
        }
        declare const registry: Registry;
        export type Register = typeof registry.register<(path: string) => void>;
        export type RegisterObject = typeof registry.register<Definition>;
        export type RegisterInvalidObject = typeof registry.register<InvalidDefinition>;
        type Choice = Definition | ((path: string) => void);
        export type RegisterChoice = typeof registry.register<Choice>;
        "#,
    )]);
    let invoke = member(module(&bindings, "fixture.sdk.Register"), "invoke");
    assert_eq!(invoke["js_name"], "register");
    let factory = invoke["parameters"][1]["type"].as_str().unwrap();
    assert!(factory.contains("VariadicFunction[std.js.Callable.NeverArguments, (std.js.String.JsString) -> std.core.Unit]"), "{factory}");
    assert!(factory.contains("std.js.Array["), "{factory}");
    let object = member(module(&bindings, "fixture.sdk.RegisterObject"), "invoke");
    let factory = object["parameters"][1]["type"].as_str().unwrap();
    assert!(
        factory.contains(
            "{compileHook: (std.js.String.JsString) -> ((std.js.String.JsString) -> std.core.Unit)}"
        ),
        "{factory}"
    );
    let invalid = member(
        module(&bindings, "fixture.sdk.RegisterInvalidObject"),
        "invoke",
    );
    let factory = invalid["parameters"][1]["type"].as_str().unwrap();
    assert!(
        factory.contains("fixture.sdk.Factory[fixture.sdk.InvalidDefinition]"),
        "{factory}"
    );
    assert!(!factory.contains("VariadicFunction"), "{factory}");
    let choice = member(module(&bindings, "fixture.sdk.RegisterChoice"), "invoke");
    let factory = choice["parameters"][1]["type"].as_str().unwrap();
    assert!(
        factory.contains("((std.js.String.JsString) -> std.core.Unit) | {compileHook:"),
        "{factory}"
    );
}
fn member<'a>(module: &'a Value, name: &str) -> &'a Value {
    module["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("missing {name}: {module}"))
}

#[test]
fn string_record_aliases_and_bases_preserve_nullable_values_and_callbacks() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Flags = Record<string, boolean | null | undefined>;
        export type Callbacks<T> = Record<string, (value: T | undefined) => boolean>;
        type FlagsBase = Flags;
        export interface Options extends FlagsBase { primary: boolean; }
        "#,
    )]);
    let value = "Bool | std.js.Null | std.js.Undefined";
    for name in ["Flags", "Options"] {
        let record = module(&bindings, &format!("fixture.sdk.{name}"));
        let read = member(record, "get_string_index");
        let write = member(record, "set_string_index");
        assert_eq!(read["kind"], "index");
        assert_eq!(read["return_type"], value);
        assert_eq!(write["kind"], "index_set");
        assert_eq!(write["parameters"][1]["type"], value);
    }
    let callbacks = module(&bindings, "fixture.sdk.Callbacks");
    let callback = "(T | std.js.Undefined) -> Bool";
    assert_eq!(
        member(callbacks, "get_string_index")["return_type"],
        format!("std.js.Callable.UndefinedOr[{callback}]")
    );
    assert_eq!(
        member(callbacks, "set_string_index")["parameters"][1]["type"],
        callback
    );
}

#[test]
fn string_indexes_preserve_nested_host_dictionary_records() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Entry = { values?: Record<string, unknown> };
        export type PublicEntry = Entry;
        export type Entries = Record<string, Entry>;
        export type PublicEntries = Entries;
        "#,
    )]);
    let entry = module(&bindings, "fixture.sdk.Entry");
    assert_eq!(
        member(entry, "values")["return_type"],
        "std.core.Option[std.js.Record[std.js.Unknown]]"
    );
    for name in ["Entry", "PublicEntry"] {
        let source =
            std::fs::read_to_string(options.output.join(format!("fixture/sdk/{name}.terl")))
                .unwrap();
        assert!(
            source.contains("pub construct(values: Option[Record[Unknown]])"),
            "{source}"
        );
    }
    for name in ["Entries", "PublicEntries"] {
        let entries = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(
            member(entries, "get_string_index")["return_type"],
            "fixture.sdk.Entry | std.js.Undefined"
        );
        assert_eq!(
            member(entries, "set_string_index")["parameters"][1]["type"],
            "fixture.sdk.Entry"
        );
    }
}

#[test]
fn index_signatures_preserve_key_domains_mutability_and_missing_values() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Table<T> {
          [value: string | number | symbol]: T;
        }
        export interface ReadonlyNumbers extends Table<string> {
          readonly [key: number]: string;
        }
        export declare class Scope {
          [key: string]: unknown;
        }
        export interface Nullable {
          [key: string]: string | null | undefined;
        }
        "#,
    )]);
    let table = module(&bindings, "fixture.sdk.Table");
    for (domain, key_type) in [
        ("string", "std.js.String.JsString"),
        ("symbol", "std.js.Symbol"),
    ] {
        let get = member(table, &format!("get_{domain}_index"));
        assert_eq!(get["kind"], "index");
        assert_eq!(get["js_name"], format!("[{domain}]"));
        assert_eq!(get["parameters"][0]["type"], key_type);
        assert_eq!(get["return_type"], "T | std.js.Undefined");
        let set = member(table, &format!("set_{domain}_index"));
        assert_eq!(set["kind"], "index_set");
        assert_eq!(set["parameters"][1]["type"], "T");
        assert_eq!(set["return_type"], "std.core.Unit");
    }
    let numbers = module(&bindings, "fixture.sdk.ReadonlyNumbers");
    assert_eq!(
        member(numbers, "get_number_index")["parameters"][0]["type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(
        member(numbers, "set_string_index")["parameters"][1]["type"],
        "std.js.String.JsString"
    );
    assert!(numbers["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|operation| operation["name"] != "set_number_index"));
    let scope = module(&bindings, "fixture.sdk.Scope");
    assert_eq!(
        member(scope, "get_string_index")["return_type"],
        "std.js.Unknown"
    );
    let nullable = module(&bindings, "fixture.sdk.Nullable");
    let raw = "std.js.Null | std.js.String.JsString | std.js.Undefined";
    assert_eq!(member(nullable, "get_string_index")["return_type"], raw);
    assert_eq!(
        member(nullable, "set_string_index")["parameters"][1]["type"],
        raw
    );
}

#[test]
fn manifest_distinguishes_callable_aliases_from_opaque_references() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Validator = (value: string) => boolean;
        export type ValidatorAlias = Validator;
        export type Listener = (value: string) => void;
        export type Lookup = (value: string) => string | undefined;
        export type UncheckedArguments = (...args: any[]) => unknown;
        "#,
    )]);
    for name in ["Validator", "ValidatorAlias", "Listener", "Lookup"] {
        let alias = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(alias["callable_alias"], true);
        assert!(alias
            .get("callable_alias_requires_return_adapter")
            .is_none());
        assert!(alias["members"].as_array().unwrap().is_empty());
    }
    let opaque = module(&bindings, "fixture.sdk.UncheckedArguments");
    assert!(opaque.get("callable_alias").is_none());
}

#[test]
fn callback_signatures_preserve_null_and_undefined_at_the_host_boundary() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Input = string | null | undefined;
        export type Callback = (input: Input) => Input;
        export interface Source {
          read(): string | null | undefined;
          use(callback: Callback): boolean;
        }
        "#,
    )]);
    let callback = module(&bindings, "fixture.sdk.Callback");
    let source =
        std::fs::read_to_string(options.output.join(callback["source"].as_str().unwrap())).unwrap();
    let (_, signature) = source.split_once("pub type Callback").unwrap();
    assert_eq!(signature.matches("Null").count(), 2, "{signature}");
    assert_eq!(signature.matches("Undefined").count(), 2, "{signature}");
    assert!(!source.contains("Option["), "{source}");
    let read = member(module(&bindings, "fixture.sdk.Source"), "read");
    assert_eq!(
        read["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
}

#[test]
fn closed_literal_alias_arguments_are_named_after_validating_bounds() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context<Operation extends string = string> {
            readonly operation: Operation;
        }
        export interface ExactContext extends Context<"known"> {
            readonly name: string;
        }
        export interface WrongContext {
            readonly operation: number;
        }
        export type Policy<TContext extends Context, TDecision extends "allow" | "deny"> = (context: TContext) => TDecision;
        export type Checked = Policy<ExactContext, "allow" | "deny">;
        export type BadContext = Policy<WrongContext, "allow">;
        export type BadLiteral = Policy<ExactContext, "other">;
        export type Keys = keyof ExactContext;
        "#,
    )]);
    let checked = module(&bindings, "fixture.sdk.Checked");
    let source =
        std::fs::read_to_string(options.output.join(checked["source"].as_str().unwrap())).unwrap();
    assert!(source.contains(
        "fixture.sdk.Policy[fixture.sdk.ExactContext, fixture.sdk.literals.CheckedDecision]"
    ));
    let decision = module(&bindings, "fixture.sdk.literals.CheckedDecision");
    assert_eq!(member(decision, "allow")["shape"]["value"], "allow");
    assert_eq!(member(decision, "deny")["shape"]["value"], "deny");
    let keys = module(&bindings, "fixture.sdk.Keys");
    assert_eq!(member(keys, "name")["shape"]["value"], "name");
    assert_eq!(member(keys, "operation")["shape"]["value"], "operation");
    for alias in ["BadContext", "BadLiteral"] {
        let path = format!("fixture.sdk.{alias}");
        assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
            entry["source"] == path
                && entry["reason"] == "ts_bindgen.unsupported_generic_constraint"
        }));
    }
}

#[test]
fn constant_object_key_queries_follow_value_exports() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import * as values from "./barrel";
            import { modes as imported } from "./barrel";
            declare const local: { readonly "local-name": "not a key" };
            export type LocalMode = keyof typeof local;
            export type ImportedMode = keyof typeof imported;
            export type QualifiedMode = keyof typeof values.modes;
            export type OpenMode = keyof typeof values.open;
            export type NumericMode = keyof typeof values.numeric;
            export interface Receiver { mode?: QualifiedMode; }
            "#,
        ),
        ("barrel.d.ts", "export * from './values';"),
        (
            "values.d.ts",
            r#"
            export declare const modes: { readonly innerHTML: "replacement"; 'after-end': number };
            export declare const open: { [name: string]: boolean };
            export declare const numeric: { 7: boolean };
            "#,
        ),
    ]);
    let local = module(&bindings, "fixture.sdk.LocalMode");
    assert_eq!(member(local, "local_name")["shape"]["value"], "local-name");
    for name in ["ImportedMode", "QualifiedMode"] {
        let mode = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(member(mode, "inner_html")["shape"]["value"], "innerHTML");
        assert_eq!(member(mode, "after_end")["shape"]["value"], "after-end");
    }
    let receiver = module(&bindings, "fixture.sdk.Receiver");
    assert_eq!(
        member(receiver, "mode")["return_type"],
        "std.core.Option[fixture.sdk.QualifiedMode]"
    );
    for name in ["OpenMode", "NumericMode"] {
        let name = format!("fixture.sdk.{name}");
        assert!(bindings["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["source"] == name));
    }
}

#[test]
fn string_literal_sets_match_indexed_members_and_keep_their_raw_values() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            export { Mode, Sink, Target } from "./protocol";
            export type SameMode = "POST" | "GET";
            export type AlwaysGet = "GET";
            export type Request = { method: "GET"; url: string };
        "#,
        ),
        (
            "protocol.d.ts",
            r#"
            export interface Target { mode: "GET" | "POST"; }
            export interface Sink { select(mode: "POST" | "GET"): Mode; }
            export type Mode = Target["mode"];
        "#,
        ),
    ]);
    let target = module(&bindings, "fixture.sdk.Target");
    let mode = member(target, "mode")["return_type"].as_str().unwrap();
    let canonical = module(&bindings, mode);
    assert_eq!(
        canonical["string_literal_domain"],
        serde_json::json!(["GET", "POST"])
    );
    for qualified in [
        canonical,
        module(&bindings, "fixture.sdk.Mode"),
        module(&bindings, "fixture.sdk.SameMode"),
    ] {
        assert_eq!(member(qualified, "get")["kind"], "shape_construct");
        assert_eq!(member(qualified, "get")["arity"], 0);
        assert_eq!(member(qualified, "post")["kind"], "shape_construct");
        assert_eq!(
            member(qualified, "as_string")["return_type"],
            "std.js.String.JsString"
        );
        assert_eq!(qualified["members"].as_array().unwrap().len(), 3);
    }
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Sink"), "select")["parameters"][0]["type"],
        mode
    );
    let construct = member(module(&bindings, "fixture.sdk.Request"), "construct");
    assert_eq!(construct["kind"], "shape_construct");
    assert_eq!(construct["arity"], 1);
}

#[test]
fn conditional_rest_calls_project_checked_record_arguments_and_shared_options() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Entry = { values?: Record<string, unknown> };
        type Table = Record<string, Entry>;
        export type Values<T extends Table, K extends Extract<keyof T, string>> =
            T[K] extends { values?: infer V }
                ? V extends Record<string, unknown> ? V : Record<string, never>
                : Record<string, never>;
        export type PublishedValues<R extends Table, Name extends Extract<keyof R, string>> =
            Values<R, Name>;
        type Args<T extends Table, K extends Extract<keyof T, string>, O> =
            keyof Values<T, K> extends never
                ? [values?: Values<T, K>, options?: O]
                : [values: Values<T, K>, options?: O];
        type RequiredKeys<V extends Record<string, unknown>> =
            string extends keyof V ? never : {
                [P in keyof V]-?: Record<never, never> extends Pick<V, P> ? never : P
            }[keyof V];
        type OptionalArgs<T extends Table, K extends Extract<keyof T, string>, O> =
            RequiredKeys<Values<T, K>> extends never
                ? [values?: Values<T, K>, options?: O]
                : [values: Values<T, K>, options?: O];
        type OtherValues<T extends Table, K extends Extract<keyof T, string>> =
            T[K] extends { values?: infer V }
                ? V extends Record<string, unknown> ? V : Record<string, never>
                : Record<string, boolean>;
        type OtherArgs<T extends Table, K extends Extract<keyof T, string>, O> =
            RequiredKeys<OtherValues<T, K>> extends never
                ? [values?: OtherValues<T, K>, options?: O]
                : [values: OtherValues<T, K>, options?: O];
        type RequiredTail<T extends Table, K extends Extract<keyof T, string>, O> =
            RequiredKeys<Values<T, K>> extends never
                ? [values?: Values<T, K>, options?: O]
                : [values: Values<T, K>, options: O];
        type Divergent<T extends Table, K extends Extract<keyof T, string>> =
            keyof Values<T, K> extends never
                ? [values?: Values<T, K>, options?: boolean]
                : [values: Values<T, K>, options?: string];
        export interface Registry<T extends Table> {
            echo<K extends Extract<keyof T, string>>(key: K, ...args: Args<T, K, boolean>): string | null;
            search<K extends Extract<keyof T, string>>(key: K, ...args: OptionalArgs<T, K, boolean>): string | null;
            other<K extends Extract<keyof T, string>>(key: K, ...args: OtherArgs<T, K, boolean>): string | null;
            requiredTail<K extends Extract<keyof T, string>>(key: K, ...args: RequiredTail<T, K, boolean>): string | null;
            rejected<K extends Extract<keyof T, string>>(key: K, ...args: Divergent<T, K>): string | null;
        }
        export interface Store {
            peek<V extends Record<string, unknown>>(key: string): V;
        }
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let echo = member(registry, "echo");
    assert_eq!(echo["partial"], true);
    assert_eq!(echo["parameters"][1]["optional"], false);
    assert_eq!(echo["parameters"][2]["optional"], true);
    assert_eq!(
        member(registry, "echo_without_options")["receiver_alias_of"],
        "echo"
    );
    let search = member(registry, "search_without_values_and_options");
    assert_eq!(
        member(registry, "search")["conditionally_omittable_record"],
        1
    );
    assert_eq!(search["receiver_alias_of"], "search");
    assert_eq!(search["kind"], "method");
    assert_eq!(search["arity"], 2);
    let optional_search = member(registry, "search_overload_2");
    assert_eq!(optional_search["receiver_overload_of"], "search");
    assert_eq!(optional_search["parameters"][1]["optional"], true);
    assert_eq!(optional_search["parameters"][1]["type"], "TValue");
    assert_eq!(
        member(registry, "search_overload_2_without_options")["receiver_alias_of"],
        "search_overload_2",
    );
    assert_eq!(
        member(registry, "required_tail")["parameters"][2]["optional"],
        false
    );
    let source =
        std::fs::read_to_string(options.output.join(registry["source"].as_str().unwrap())).unwrap();
    let signature_test =
        std::fs::read_to_string(options.output.join(registry["test"].as_str().unwrap())).unwrap();
    assert!(signature_test.contains("receiver.search_without_values_and_options(key)"));
    assert!(signature_test.contains("receiver.search_overload_2(key, values, options)"));
    assert!(source.contains("values: Option[TValue]"));
    assert!(source.contains("FieldType[T, K, TEntry]"), "{source}");
    assert!(
        source.contains("RecordPropertyType[TEntry, Atom[\"values\"], TValue]"),
        "{source}"
    );
    assert!(
        source.contains("FieldType[TEntry, Atom[\"values\"], TValue]"),
        "{source}"
    );
    assert!(source.contains("StringKey[T, K]"), "{source}");
    assert!(source.contains("RawValue[TValue]"), "{source}");
    assert!(source.contains("NoRequiredFields[TValue]"), "{source}");
    for (name, shape, key) in [("Values", "T", "K"), ("PublishedValues", "R", "Name")] {
        let projected = module(&bindings, &format!("fixture.sdk.{name}"));
        let source =
            std::fs::read_to_string(options.output.join(projected["source"].as_str().unwrap()))
                .unwrap();
        assert!(
            source.contains(&format!("{key} => std.js.StringKeys[{shape}]")),
            "{source}"
        );
        assert!(
            source.contains(&format!(
                "std.js.Record.RecordPropertyAt[{shape}, {key}, Atom[\"values\"]]"
            )),
            "{source}"
        );
    }
    assert!(registry["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|method| !matches!(
            method["name"].as_str(),
            Some(
                "rejected"
                    | "echo_without_values_and_options"
                    | "required_tail_without_options"
                    | "required_tail_without_values_and_options"
            )
        )));
    let store = module(&bindings, "fixture.sdk.Store");
    let signature_test =
        std::fs::read_to_string(options.output.join(store["test"].as_str().unwrap())).unwrap();
    assert!(signature_test.contains("fixture.sdk.Store.peek[V](receiver, key)"));
}

#[test]
fn record_utilities_project_pinned_namespace_fields_in_the_correct_scope() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Standard = Intl.NumberFormatOptions;
        export type Currency = Omit<Standard, "style">;
        export type Digits = Pick<Standard, "minimumFractionDigits" | "maximumFractionDigits">;
        export interface Formatter { format(options: Currency): string; }
        export namespace Shadow {
            namespace Intl { interface Custom { label: string; } }
            export namespace Inner {
                export type Missing = Intl.NumberFormatOptions;
            }
        }
        "#,
    )]);
    let currency = module(&bindings, "fixture.sdk.Currency");
    let construct = member(currency, "construct");
    assert_eq!(construct["partial"], Value::Null);
    assert_eq!(construct["js_names"].as_array().unwrap().len(), 9);
    assert!(!construct["js_names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|name| name == "style"));
    assert_eq!(
        member(currency, "currency_display")["return_type"],
        "std.core.Option[fixture.sdk.literals.CurrencyCurrencyDisplay]"
    );
    let display = module(&bindings, "fixture.sdk.literals.CurrencyCurrencyDisplay");
    for name in ["code", "symbol", "name"] {
        assert_eq!(member(display, name)["kind"], "shape_construct");
    }
    let digits = module(&bindings, "fixture.sdk.Digits");
    assert_eq!(
        member(digits, "construct")["js_names"],
        serde_json::json!(["minimumFractionDigits", "maximumFractionDigits"])
    );
    let user = module(&bindings, "fixture.sdk.Formatter");
    assert_eq!(
        member(user, "format")["parameters"][0]["type"],
        "fixture.sdk.Currency"
    );
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["source"] == "fixture.sdk.Shadow.Inner.Missing"
            && item["reason"] == "ts_bindgen.unresolved_type_reference"));
}

#[test]
fn tagged_record_construction_preserves_string_record_bounds_through_aliases() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Message<T extends Record<string, unknown>> =
            { kind: "subscribe"; name: string }
            | { kind: "snapshot"; name: string; value: T; options?: { merge: boolean } };
        export type Forwarded<T extends Record<string, unknown>> = Message<T>;
        export type Restricted<T extends { label: string }> = Message<T>;
        export type RestrictedForwarded<T extends { label: string }> = Restricted<T>;
        "#,
    )]);
    for name in ["fixture.sdk.Message", "fixture.sdk.Forwarded"] {
        let message = module(&bindings, name);
        assert_eq!(
            member(message, "kind")["return_type"],
            "fixture.sdk.literals.MessageKind"
        );
        let snapshot = member(message, "from_kind_snapshot");
        assert_eq!(snapshot["record_bounds"], serde_json::json!(["T"]));
        assert_eq!(snapshot["parameters"][1]["type"], "T");
        assert_eq!(snapshot["parameters"][2]["optional"], true);
        assert_eq!(snapshot["kind"], "shape_construct");
        let subscribe = member(message, "from_kind_subscribe");
        assert_eq!(subscribe["record_bounds"], serde_json::json!(["T"]));
        let view = module(&bindings, &format!("{name}.KindSnapshot"));
        assert_eq!(member(view, "value")["return_type"], "T");
        let source =
            std::fs::read_to_string(options.output.join(message["source"].as_str().unwrap()))
                .unwrap();
        assert!(source.contains("StringKeyed[T], RawValue[T]"), "{source}");
    }
    for name in ["fixture.sdk.Restricted", "fixture.sdk.RestrictedForwarded"] {
        let alias = module(&bindings, name);
        assert!(alias["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|member| member["kind"] != "shape_construct"));
    }
}

#[test]
fn generic_union_alias_projects_common_read_without_inheriting_writes() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Box<T> { value: T; replace(value: T): T; }
         export type Choice = Box<string> | Box<number>;
         export type Nested = Box<Box<string | number>>;",
    )]);
    let choice = module(&bindings, "fixture.sdk.Choice");
    assert_eq!(choice["members"].as_array().unwrap().len(), 1);
    let value = member(choice, "value");
    assert_eq!(value["kind"], "property");
    assert_eq!(
        value["return_type"],
        "std.js.Number.JsNumber | std.js.String.JsString"
    );
    member(module(&bindings, "fixture.sdk.Nested"), "replace");
}

#[test]
fn recursive_union_constructors_preserve_host_values() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Primitive = string | number | boolean | bigint;
         export type Child = Primitive | Node | null | undefined | (() => Child) | readonly Child[];",
    )]);
    let child = module(&bindings, "fixture.sdk.Child");
    for (name, value_type) in [
        ("from_primitive", "fixture.sdk.Primitive"),
        ("from_node", "std.js.Dom.Node"),
        ("from_callback", "() -> fixture.sdk.Child"),
        (
            "from_readonly_array",
            "std.js.ReadonlyArray[fixture.sdk.Child]",
        ),
    ] {
        let constructor = member(child, name);
        assert_eq!(constructor["return_type"], "Child");
        assert_eq!(constructor["parameters"][0]["type"], value_type);
        assert_eq!(
            constructor["shape"],
            serde_json::json!({"kind": "argument", "value": 0})
        );
        assert_eq!(constructor["partial"], Value::Null);
    }
    for (name, kind) in [("from_null", "null"), ("from_undefined", "undefined")] {
        let constructor = member(child, name);
        assert_eq!(constructor["arity"], 0);
        assert_eq!(constructor["shape"], serde_json::json!({"kind": kind}));
    }
    let call = member(child, "call");
    assert_eq!(call["arity"], 1);
    assert_eq!(call["kind"], "guarded_call");
    assert_eq!(call["return_type"], "std.core.Option[fixture.sdk.Child]");
    assert_eq!(child["members"].as_array().unwrap().len(), 7);
}

#[test]
fn inherited_property_constructors_require_a_complete_required_shape() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Base { name: string; tags?: readonly `tag-${number}`[]; }
         export interface Route extends Base { url?: string; }
         export interface RequiredBase { name: string; tags: readonly `tag-${number}`[]; }
         export interface Required extends RequiredBase { url?: string; }
         export declare class ClassBase { private token; name: string; }
         export interface Nominal extends ClassBase { url?: string; }",
    )]);
    let route = member(module(&bindings, "fixture.sdk.Route"), "construct");
    assert_eq!(route["js_names"], serde_json::json!(["url", "name"]));
    assert_eq!(route["parameters"][0]["optional"], true);
    assert_eq!(route["parameters"][1]["optional"], false);
    assert_eq!(route["partial"], true);
    for name in ["fixture.sdk.Required", "fixture.sdk.Nominal"] {
        assert!(module(&bindings, name)["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["name"] != "construct"));
    }
}

#[test]
fn partial_method_bearing_interfaces_construct_typed_record_values() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Decoder {
             pattern?: RegExp;
             valid(raw: unknown, key?: string): boolean;
             decode(raw: string): unknown;
             encode(raw: unknown): string | string[];
         }
         export interface Settings { values?: Record<string, Partial<Decoder>>; }",
    )]);
    let partial = module(&bindings, "fixture.sdk.PartialDecoder");
    let construct = member(partial, "construct");
    assert_eq!(
        construct["js_names"],
        serde_json::json!(["pattern", "valid", "decode", "encode"])
    );
    assert_eq!(construct["partial"], true);
    let parameters = construct["parameters"].as_array().unwrap();
    assert!(parameters.iter().all(|value| value["optional"] == true));
    assert_eq!(parameters[0]["type"], "std.js.RegExp");
    assert_eq!(parameters[1]["type"], "(std.js.Unknown) -> Bool");
    assert_eq!(
        parameters[2]["type"],
        "(std.js.String.JsString) -> std.js.Unknown"
    );
    assert_eq!(
        parameters[3]["type"],
        "(std.js.Unknown) -> (std.js.Array[std.js.String.JsString] | std.js.String.JsString)"
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Settings"), "set_values")["parameters"][0]["type"],
        "std.core.Option[std.js.Record[fixture.sdk.PartialDecoder]]"
    );
}

#[test]
fn ambient_js_collections_reuse_bundled_types_and_respect_local_declarations() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "export type Cache = Map<string, string>;
             export interface Store {
                 snapshot(): ReadonlyMap<string, Set<number>>;
                 update(cache: Cache): void;
             }
             export { LocalCache } from './Local.js';",
        ),
        (
            "Local.d.ts",
            "interface Map<K, V> { key: K; value: V; }
             export type LocalCache = Map<string, number>;",
        ),
    ]);
    let cache = module(&bindings, "fixture.sdk.Cache");
    let source =
        std::fs::read_to_string(options.output.join(cache["interface"].as_str().unwrap())).unwrap();
    assert!(source.contains("std.js.Map[JsString, JsString]"));
    let store = module(&bindings, "fixture.sdk.Store");
    assert_eq!(
        member(store, "snapshot")["return_type"],
        "std.js.ReadonlyMap[std.js.String.JsString, std.js.Set[std.js.Number.JsNumber]]"
    );
    assert_eq!(
        member(store, "update")["parameters"][0]["type"],
        "fixture.sdk.Cache"
    );
    let local = module(&bindings, "fixture.sdk.LocalCache");
    assert_eq!(
        member(local, "key")["return_type"],
        "std.js.String.JsString"
    );
    assert_eq!(
        member(local, "value")["return_type"],
        "std.js.Number.JsNumber"
    );
}

#[test]
fn record_union_constructors_accept_closed_callbacks_with_browser_bounds() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Child = string | (() => Child);
         export interface Context<Required, Host extends Element> { readonly host: Host; readonly required: Required; }
         type View<Host extends Element> = { render(context: Context<undefined, Host>): Child }['render'];
         export interface Registry {
             register(options: {view: View<HTMLButtonElement>; template?: never} | {view?: never; template: string}): void;
             invalid(options: {view: View<string>; template?: never} | {view?: never; template: string}): void;
         }",
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let options = member(registry, "register")["parameters"][0]["type"]
        .as_str()
        .unwrap();
    let view = member(module(&bindings, options), "from_view");
    assert_eq!(view["js_names"], serde_json::json!(["view"]));
    assert_eq!(
        view["parameters"][0]["type"],
        "(fixture.sdk.Context[std.js.Undefined, std.js.Dom.HTMLButtonElement]) -> fixture.sdk.Child"
    );
    let invalid = member(registry, "invalid")["parameters"][0]["type"]
        .as_str()
        .unwrap();
    assert!(module(&bindings, invalid)["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "from_view"));
}

#[test]
fn indexed_method_signatures_preserve_callbacks_and_bivariance() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Render<T> = { draw(context: T): string }['draw'];
         export type Result = ReturnType<Render<number>>;
         export type Allowed = ((value: string) => string) extends Render<string | number> ? boolean : number;
         export type Rejected = ((value: boolean) => string) extends Render<string | number> ? boolean : number;
         export type Bounded<T extends string> = { draw(context: T): number }['draw'];
         export type Closed = Bounded<string>;
         export type OutOfBounds = Bounded<boolean>;
         export type Unsupported = { draw(this: object, value: string): string }['draw'];",
    )]);
    for (module_name, expected) in [
        ("Render", "(T) -> std.js.String.JsString"),
        ("Result", "std.js.String.JsString"),
        ("Allowed", "Bool"),
        ("Rejected", "std.js.Number.JsNumber"),
        (
            "Closed",
            "(std.js.String.JsString) -> std.js.Number.JsNumber",
        ),
    ] {
        let output = module(&bindings, &format!("fixture.sdk.{module_name}"));
        let source =
            std::fs::read_to_string(options.output.join(output["summary"].as_str().unwrap()))
                .unwrap();
        assert!(source.contains(&format!("{expected}.")), "{source}");
    }
    assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
        entry["source"] == "fixture.sdk.Unsupported"
            && entry["reason"] == "ts_bindgen.unsupported_record_member"
    }));
    assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
        entry["source"] == "fixture.sdk.Bounded"
            && entry["reason"] == "ts_bindgen.unsupported_generic_constraint"
    }));
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| { entry["module"] != "fixture.sdk.OutOfBounds" }));
}

#[test]
fn conditional_indexed_receiver_results_keep_argument_identity() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Source<T, U> { left(): T; right(): U; }
         export interface Result<T, U> { first(): T; second(): U; }
         type Names<T extends object> = Extract<keyof T, string>;
         type Lookup<T> = T extends Source<infer P, infer Q> ? Result<Q, P> : Result<string, string>;
         export interface Table<T extends object> {
             get<K extends Names<T>>(key: K): Lookup<T[K]>;
         }
         export type PublicTable<T extends object> = Table<T>;",
    )]);
    let rules = bindings["indexed_receiver_lookups"].as_array().unwrap();
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0]["receiver"], "fixture.sdk.Table");
    assert_eq!(rules[0]["distributive_result"], true);
    assert_eq!(
        rules[0]["result_cases"],
        serde_json::json!([{
            "input": "fixture.sdk.Source", "input_arity": 2,
            "output": "fixture.sdk.Result", "output_arguments": [1, 0],
        }])
    );
    for name in ["Table", "PublicTable"] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(
            output["conditional_indexed_methods"],
            serde_json::json!(["get"])
        );
    }
}

#[test]
fn disjoint_callable_unions_keep_the_signature_and_optional_arity() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Delay = number | ((attempt: number, cause?: unknown) => number);
         export type PublicDelay = Delay;
         type Source = (value: string) => boolean;
         export type SourceOrNumber = number | Source;
         export type Effect = boolean | (() => void);
         export type NullableValue = undefined | number | (() => number);
         export type Ambiguous = string | ((value: string) => string) | ((value: number) => number);
         export type Structural = number | { id: string } | (() => number);
         export type StructuralChild = { id: string } | (() => StructuralChild) | readonly StructuralChild[];",
    )]);
    for name in ["Delay", "PublicDelay"] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        let call = member(output, "call");
        assert_eq!(call["kind"], "guarded_call");
        assert_eq!(call["parameters"][1]["optional"], true);
        assert_eq!(
            call["return_type"],
            "std.core.Option[std.js.Number.JsNumber]"
        );
        assert_eq!(
            member(output, "call_without_cause")["receiver_alias_of"],
            "call"
        );
        let number = member(output, "as_number");
        assert_eq!(number["kind"], "primitive_narrow");
        assert_eq!(number["js_name"], "number");
    }
    let named = module(&bindings, "fixture.sdk.SourceOrNumber");
    assert_eq!(
        member(named, "call")["return_type"],
        "std.core.Option[Bool]"
    );
    let effect = module(&bindings, "fixture.sdk.Effect");
    assert_eq!(
        member(effect, "call")["return_type"],
        "std.core.Option[std.core.Unit]"
    );
    for name in [
        "NullableValue",
        "Ambiguous",
        "Structural",
        "StructuralChild",
    ] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        assert!(output["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["kind"] != "guarded_call"));
    }
}

#[test]
fn variadic_factory_unions_preserve_the_callable_and_annotated_shapes() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Callback<R> = (...args: any[]) => R;
         type Annotation<F extends (...args: any[]) => unknown> = [...string[], F];
         export type Factory<R> = Callback<R> | Annotation<Callback<R>>;
         export type Closed = Factory<number>;
         export type OtherArrays = Callback<string> | Annotation<Callback<string>> | number[];
         export interface Instance { value: string; }
         export type Constructible = Callback<number> | Annotation<Callback<number>> | (new (...args: any[]) => Instance);",
    )]);
    let module_name = |name| format!("fixture.sdk.{name}");
    let factory = module(&bindings, &module_name("Factory"));
    let call = member(factory, "call");
    assert_eq!(call["kind"], "guarded_call");
    assert_eq!(call["return_type"], "std.core.Option[R]");
    assert_eq!(call["parameters"][0]["type"], "std.js.Array[RestValue]");
    assert_eq!(call["parameters"][0]["rest"], true);
    let array = member(factory, "as_array");
    assert_eq!(array["kind"], "array_narrow");
    assert_eq!(array["return_type"], "std.core.Option[fixture.sdk.Annotation[std.js.Callable.VariadicFunction[std.js.Callable.AnyArguments, R]]]");
    let closed = module(&bindings, &module_name("Closed"));
    assert_eq!(
        member(closed, "call")["return_type"],
        "std.core.Option[std.js.Number.JsNumber]"
    );
    let overlapping = module(&bindings, &module_name("OtherArrays"));
    assert_eq!(member(overlapping, "call")["kind"], "guarded_call");
    assert!(overlapping["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "as_array"));
    let constructor = module(&bindings, &module_name("Constructible"));
    let call = member(constructor, "call");
    assert_eq!(call["kind"], "nonconstructible_call");
    assert_eq!(call["partial"], true);
    assert_eq!(
        call["return_type"],
        "std.core.Option[std.js.Number.JsNumber]"
    );
    let construct = member(constructor, "new");
    assert_eq!(construct["kind"], "class_construct");
    assert_eq!(construct["partial"], true);
    assert_eq!(
        construct["return_type"],
        "std.core.Option[fixture.sdk.Instance]"
    );
}

#[test]
fn callable_unions_require_every_signature_and_keep_omittable_arguments() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Signature<Args extends unknown[]> = { invoke(...args: Args): void }['invoke'];
         type Controller<T> = T;
         export interface Scope { name: string; }
         export interface Element { label: string; }
         export interface Transclude { (): string; }
         export type Link<T> = Signature<[scope: Scope, element: Element]>
            | Signature<[scope: Scope, element: Element, controller: Controller<T>, transclude?: Transclude]>
            | Signature<[scope: Scope, element: Element, transclude: Transclude]>;
         export type PublicLink<T> = Link<T>;
         export type Incompatible = ((value: number) => void) | ((value: string) => void);",
    )]);
    for name in ["Link", "PublicLink"] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        let call = member(output, "call");
        assert_eq!(call["kind"], "union_call");
        assert_eq!(call["arity"], 5);
        assert_eq!(
            call["parameters"][2]["type"],
            "std.js.Intersection[fixture.sdk.Controller[T], fixture.sdk.Transclude]"
        );
        assert_eq!(call["parameters"][2]["optional"], false);
        assert_eq!(call["parameters"][3]["optional"], true);
        assert_eq!(call["return_type"], "std.core.Unit");
        let shorter = member(output, "call_without_transclude");
        assert_eq!(shorter["arity"], 4);
        assert_eq!(shorter["receiver_alias_of"], "call");
    }
    let incompatible = module(&bindings, "fixture.sdk.Incompatible");
    assert!(incompatible["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["kind"] != "union_call"));
}

#[test]
fn primitive_constructor_unions_use_pinned_callable_signatures() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "export type Standard = StringConstructor | NumberConstructor | BooleanConstructor;
             export type Converter = Standard | ((value: unknown) => unknown);
             export type Numeric = NumberConstructor | ((value: number) => number);
             export interface Config { type?: Converter }
             export type Extended = Converter | Config;
             export type CheckedInput = Config | ((value: number) => unknown);
             export type CheckedOutput = Config | ((value: unknown) => boolean);
             export type { Shadowed } from './local';",
        ),
        (
            "local.d.ts",
            "interface StringConstructor { new(): { label: string } }
             export type Shadowed = StringConstructor | ((value: unknown) => unknown);",
        ),
    ]);
    let standard = module(&bindings, "fixture.sdk.Standard");
    let call = member(standard, "call");
    assert_eq!(call["kind"], "union_call");
    assert_eq!(call["parameters"][0]["type"], "std.js.Unknown");
    assert_eq!(call["parameters"][0]["optional"], true);
    let result = call["return_type"].as_str().unwrap();
    for primitive in ["std.js.String.JsString", "std.js.Number.JsNumber", "Bool"] {
        assert!(result.contains(primitive), "{result}");
    }
    assert_eq!(
        member(standard, "call_without_value")["receiver_alias_of"],
        "call"
    );

    let converter = member(module(&bindings, "fixture.sdk.Converter"), "call");
    assert_eq!(converter["parameters"][0]["type"], "std.js.Unknown");
    assert_eq!(converter["parameters"][0]["optional"], false);
    assert_eq!(converter["return_type"], "std.js.Unknown");

    let numeric = member(module(&bindings, "fixture.sdk.Numeric"), "call");
    assert_eq!(numeric["parameters"][0]["type"], "std.js.Number.JsNumber");
    assert_eq!(numeric["parameters"][0]["optional"], false);
    assert_eq!(numeric["return_type"], "std.js.Number.JsNumber");
    let extended = member(module(&bindings, "fixture.sdk.Extended"), "call");
    assert_eq!(extended["kind"], "guarded_call");
    assert_eq!(extended["return_type"], "std.core.Option[std.js.Unknown]");
    assert_eq!(extended["parameters"][0]["type"], "std.js.Unknown");
    assert_eq!(extended["parameters"][0]["optional"], false);
    for name in [
        "fixture.sdk.CheckedInput",
        "fixture.sdk.CheckedOutput",
        "fixture.sdk.Shadowed",
    ] {
        assert!(module(&bindings, name)["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|member| member["kind"] != "union_call" && member["kind"] != "guarded_call"));
    }
}

#[test]
fn readonly_array_syntax_preserves_readonly_types_and_assignability() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Tree { name: string; children?: readonly Tree[]; }
         export interface Consumer { read(): ReadonlyArray<Tree>; replace(children: Array<Tree>): void; }
         export type Widen = string[] extends ReadonlyArray<string> ? string : boolean;
         export type Narrow = readonly string[] extends Array<string> ? boolean : number;",
    )]);
    let tree = module(&bindings, "fixture.sdk.Tree");
    assert_eq!(
        member(tree, "children")["return_type"],
        "std.core.Option[std.js.ReadonlyArray[fixture.sdk.Tree]]"
    );
    assert_eq!(
        member(tree, "construct")["parameters"][1]["type"],
        "std.js.ReadonlyArray[fixture.sdk.Tree]"
    );
    let consumer = module(&bindings, "fixture.sdk.Consumer");
    assert_eq!(
        member(consumer, "read")["return_type"],
        "std.js.ReadonlyArray[fixture.sdk.Tree]"
    );
    assert_eq!(
        member(consumer, "replace")["parameters"][0]["type"],
        "std.js.Array[fixture.sdk.Tree]"
    );
    for (name, result) in [
        ("Widen", "std.js.String.JsString"),
        ("Narrow", "std.js.Number.JsNumber"),
    ] {
        let source =
            std::fs::read_to_string(options.output.join(format!("fixture/sdk/{name}.terl")))
                .unwrap();
        assert!(
            source.contains(&format!("pub type {name} = {result}.")),
            "{source}"
        );
    }
}

#[test]
fn variadic_function_and_constructor_members_retain_declared_results() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Loose = ReturnType<typeof JSON.parse>;
         export interface Instance { label: string; }
         export interface Consumer {
           accept(factory: ((...args: never[]) => string) | (new (...args: any[]) => Instance)): this;
         }
         export type Build<RestValue> = new (...args: Loose[]) => RestValue;
         export type Forward<RestValue> = Build<RestValue>;
         export type Prefixed = new (label: string, ...args: unknown[]) => Instance;
         export type Abstract = abstract new (...args: Loose[]) => Instance;",
    )]);
    let consumer = module(&bindings, "fixture.sdk.Consumer");
    assert_eq!(
        member(consumer, "accept")["parameters"][0]["type"],
        "std.js.Callable.VariadicConstructorOf[std.js.Callable.AnyArguments, fixture.sdk.Instance] | std.js.Callable.VariadicFunction[std.js.Callable.NeverArguments, std.js.String.JsString]"
    );
    for name in ["Build", "Forward"] {
        let constructor = member(module(&bindings, &format!("fixture.sdk.{name}")), "new");
        assert_eq!(constructor["kind"], "construct");
        assert_eq!(constructor["arity"], 2);
        assert_eq!(
            constructor["type_parameters"],
            serde_json::json!(["RestValue_2"])
        );
        assert_eq!(
            constructor["parameters"][0]["type"],
            "std.js.Array[RestValue_2]"
        );
        assert_eq!(constructor["parameters"][0]["rest"], true);
        assert_eq!(constructor["return_type"], "RestValue");
    }
    let prefixed = member(module(&bindings, "fixture.sdk.Prefixed"), "new");
    assert_eq!(prefixed["arity"], 3);
    assert_eq!(prefixed["parameters"][0]["type"], "std.js.String.JsString");
    assert_eq!(prefixed["parameters"][1]["rest"], true);
    assert_eq!(prefixed["parameters"][1]["type"], "std.js.Array[RestValue]");
    assert_eq!(prefixed["return_type"], "fixture.sdk.Instance");
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|output| {
            output["module"] != "fixture.sdk.Abstract"
                || output["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|method| method["kind"] != "construct")
        }));
}

#[test]
fn variadic_factory_retains_its_callable_result_in_each_injection_form() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Dynamic = ReturnType<typeof JSON.parse>;
        export type Transform = (...args: Dynamic[]) => unknown;
        export type Annotated<F extends (...args: Dynamic[]) => unknown> = [...string[], F];
        type Injectable<F extends (...args: Dynamic[]) => unknown> = Annotated<F> | F;
        type Recursive = (...args: Dynamic[]) => Recursive;
        export interface Registry {
            register(factory: Injectable<(...args: Dynamic[]) => Transform>): this;
            count(factory: Injectable<(...args: Dynamic[]) => (...args: unknown[]) => number>): this;
            recursive(factory: Injectable<(...args: Dynamic[]) => Recursive>): this;
        }
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let factory = "std.js.Callable.VariadicFunction[std.js.Callable.AnyArguments, std.js.Callable.VariadicCallable[std.js.Callable.AnyArguments]]";
    assert_eq!(
        member(registry, "register")["parameters"][0]["type"],
        format!("fixture.sdk.Injectable[{factory}]")
    );
    assert_eq!(
        member(registry, "count")["parameters"][0]["type"],
        "fixture.sdk.Injectable[std.js.Callable.VariadicFunction[std.js.Callable.AnyArguments, std.js.Callable.VariadicFunction[std.js.Callable.UnknownArguments, std.js.Number.JsNumber]]]"
    );
    let injectable =
        std::fs::read_to_string(options.output.join("fixture/sdk/Injectable.terl")).unwrap();
    assert!(injectable.contains("pub type Injectable[F] = F | fixture.sdk.Annotated[F]."));
    assert!(!registry["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|member| member["name"] == "recursive"));
}

#[test]
fn variadic_call_bindings_preserve_open_typed_and_empty_argument_domains() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Dynamic = ReturnType<typeof JSON.parse>;
        export type Open = (...args: Dynamic[]) => unknown;
        export type FromOpen = Open;
        export type Typed = (...args: string[]) => boolean;
        export type FromTyped = Typed;
        export type Empty = (...args: never[]) => number;
        export type FromEmpty = Empty;
        export type Collect<RestValue> = (...args: unknown[]) => RestValue;
        export type FromCollect<RestValue> = Collect<RestValue>;
        "#,
    )]);
    for name in ["Open", "FromOpen"] {
        let call = member(module(&bindings, &format!("fixture.sdk.{name}")), "call");
        assert_eq!(call["kind"], "call");
        assert_eq!(call["arity"], 2);
        assert_eq!(call["parameters"][0]["rest"], true);
        assert_eq!(call["parameters"][0]["type"], "std.js.Array[RestValue]");
        assert_eq!(call["type_parameters"], serde_json::json!(["RestValue"]));
        assert_eq!(call["return_type"], "std.js.Unknown");
    }
    let typed = member(module(&bindings, "fixture.sdk.FromTyped"), "call");
    assert_eq!(
        typed["parameters"][0]["type"],
        "std.js.Array[std.js.String.JsString]"
    );
    assert_eq!(typed["parameters"][0]["rest"], true);
    assert_eq!(typed["type_parameters"], serde_json::json!([]));
    assert_eq!(typed["return_type"], "Bool");
    let empty = member(module(&bindings, "fixture.sdk.FromEmpty"), "call");
    assert_eq!(empty["arity"], 1);
    assert_eq!(empty["return_type"], "std.js.Number.JsNumber");
    let collect = member(module(&bindings, "fixture.sdk.FromCollect"), "call");
    assert_eq!(
        collect["parameters"][0]["type"],
        "std.js.Array[RestValue_2]"
    );
    assert_eq!(
        collect["type_parameters"],
        serde_json::json!(["RestValue_2"])
    );
    assert_eq!(collect["return_type"], "RestValue");
}

#[test]
fn generic_method_retains_the_string_keyed_record_bound() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type ObjectState = Record<string, unknown>;
        export interface Registry {
            install<T extends Record<string, unknown>>(state: T): this;
            forwarded<T extends ObjectState>(state: T): T;
            textOnly<T extends Record<string, string>>(state: T): this;
            numericKeys<T extends Record<number, unknown>>(state: T): this;
        }
        export type PublicRegistry = Registry;
        "#,
    )]);
    for name in ["Registry", "PublicRegistry"] {
        let registry = module(&bindings, &format!("fixture.sdk.{name}"));
        for operation in ["install", "forwarded"] {
            let member = member(registry, operation);
            assert_eq!(member["record_bounds"], serde_json::json!(["T"]));
            assert_eq!(member["parameters"][0]["type"], "T");
        }
        assert_eq!(member(registry, "forwarded")["return_type"], "T");
        let source =
            std::fs::read_to_string(options.output.join(registry["source"].as_str().unwrap()))
                .unwrap();
        assert!(source.contains("import type std.js.Record.{StringKeyed}."));
        assert!(source.contains("[StringKeyed[T]]"));
        assert!(!registry["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|member| {
                matches!(member["name"].as_str(), Some("text_only" | "numeric_keys"))
            }));
    }
}

#[test]
fn object_intersection_keeps_its_record_abi_in_constructor_and_undefined_results() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface EventData { code: number; }
         export type Model = object & { label: string; onStart?: () => void; onEvent?: (event: EventData) => void; };
         export type PublicModel = Model;
         export interface Consumer {
           accept(factory: (new (...args: any[]) => PublicModel) | ((...args: any[]) => PublicModel | undefined)): this;
         }",
    )]);
    let model = module(&bindings, "fixture.sdk.Model");
    let constructor = member(model, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["label", "onStart"])
    );
    assert_eq!(constructor["parameters"][1]["optional"], true);
    assert_eq!(constructor["partial"], true);
    assert_eq!(member(model, "on_start")["js_name"], "onStart");
    let accept = member(module(&bindings, "fixture.sdk.Consumer"), "accept");
    assert_eq!(
        accept["parameters"][0]["type"],
        "std.js.Callable.VariadicConstructorOf[std.js.Callable.AnyArguments, fixture.sdk.PublicModel] | std.js.Callable.VariadicFunction[std.js.Callable.AnyArguments, std.js.Callable.UndefinedOr[fixture.sdk.PublicModel]]"
    );
}

#[test]
fn record_union_input_constructors_preserve_exclusive_fields_and_required_values() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Base { name: string; }
         export interface Specific extends Base { code: number; }
         export interface Registry {
           add<T extends Base = Base>(name: string, options:
               { inlineText?: string; fileUrl?: never; render?: never; cssClass?: string; value?: T }
             | { inlineText?: never; fileUrl: string | (() => string); render?: never; cssClass?: string; value?: T }
             | { inlineText?: never; fileUrl?: never; render: () => string; cssClass?: string; value?: T }): this;
           subtypes<T extends Base = Specific>(options: { value: T } | { label: string }): void;
         }
         export type PublicRegistry = Registry;
         export type HTTP = Registry;
         export type Http = Registry;",
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let add = member(registry, "add");
    assert_eq!(add["partial"], true);
    assert_eq!(add["type_parameters"], serde_json::json!([]));
    assert_eq!(
        add["parameters"][1]["type"],
        "fixture.sdk.Registry.AddOptions"
    );
    assert!(!registry["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == "subtypes"));
    let options_module = module(&bindings, "fixture.sdk.Registry.AddOptions");
    let inline = member(options_module, "from_inline_text");
    assert_eq!(
        inline["js_names"],
        serde_json::json!(["inlineText", "cssClass"])
    );
    assert_eq!(inline["parameters"][0]["optional"], true);
    let file = member(options_module, "from_file_url");
    assert_eq!(file["js_names"], serde_json::json!(["fileUrl", "cssClass"]));
    assert_eq!(file["parameters"][0]["optional"], false);
    assert_eq!(file["partial"], true);
    let render = member(options_module, "from_render");
    assert_eq!(
        render["js_names"],
        serde_json::json!(["render", "cssClass"])
    );
    assert_eq!(render["parameters"][0]["optional"], false);
    assert_eq!(
        render["parameters"][0]["type"],
        "() -> std.js.String.JsString"
    );
    assert_eq!(render["partial"], true);
    assert_eq!(options_module["members"].as_array().unwrap().len(), 3);
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/registry/AddOptions.terl"))
            .unwrap();
    assert!(
        source.contains("from_inline_text(inline_text: Option[JsString]"),
        "{source}"
    );
    let public_registry = module(&bindings, "fixture.sdk.PublicRegistry");
    assert_eq!(
        member(public_registry, "add")["parameters"][1]["type"],
        "fixture.sdk.PublicRegistry.AddOptions"
    );
    let public_options = module(&bindings, "fixture.sdk.PublicRegistry.AddOptions");
    assert_eq!(public_options["members"], options_module["members"]);
    let public_source = std::fs::read_to_string(
        options
            .output
            .join("fixture/sdk/public_registry/AddOptions.terl"),
    )
    .unwrap();
    assert!(
        public_source.contains("fixture.sdk.Registry.AddOptions"),
        "{public_source}"
    );
    let sibling_options = ["fixture.sdk.HTTP", "fixture.sdk.Http"].map(|name| {
        let owner = module(&bindings, name);
        let options = member(owner, "add")["parameters"][1]["type"]
            .as_str()
            .unwrap();
        module(&bindings, options)
    });
    assert_ne!(sibling_options[0]["source"], sibling_options[1]["source"]);
    for options in sibling_options {
        member(options, "from_file_url");
    }
    let skipped: Value = serde_json::from_str(
        &std::fs::read_to_string(options.output.join("std/js/manifests/std_js_skipped.json"))
            .unwrap(),
    )
    .unwrap();
    assert!(skipped["skipped"].as_array().unwrap().iter().any(|entry| {
        entry["source"] == "Registry.add" && entry["reason"] == "ts_bindgen.partial_record_union"
    }));
}

#[test]
fn imported_class_alias_exposes_inherited_generic_callbacks_and_private_members_stay_private() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Widget as Remote } from './barrel.js'; declare global { namespace sdk { type Widget<T> = Remote<T>; } }",
        ),
        ("barrel.d.ts", "export * from './widget';"),
        (
            "widget.d.ts",
            "import { Base } from './base.ts'; export declare class Widget<T> extends Base<T> { own: boolean; private hidden: string; protected secret(): string; chain(): this; }",
        ),
        (
            "base.d.ts",
            "export declare class Base<T> { name: string; value: T; transform<U>(callback: (value: T) => U): U; }",
        ),
    ]);
    let widget = module(&bindings, "fixture.sdk.sdk.Widget");
    assert_eq!(
        member(widget, "name")["return_type"],
        "std.js.String.JsString"
    );
    assert_eq!(member(widget, "value")["return_type"], "T");
    assert_eq!(
        member(widget, "transform")["type_parameters"],
        serde_json::json!(["U"])
    );
    assert_eq!(
        member(widget, "transform")["parameters"][0]["type"],
        "(T) -> U"
    );
    assert!(!widget["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == "hidden" || entry["name"] == "secret"));
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/sdk/Widget.terl")).unwrap();
    assert!(!source.contains("= Dynamic"));
    assert!(source.contains("transform[U]"), "{source}");
    assert_eq!(bindings["inputs"].as_array().unwrap().len(), 4);
}

#[test]
fn merged_global_interfaces_and_method_generic_shadowing_keep_their_scopes() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import './globals'; export interface Pair { value: Shared; } export interface Box<T> { map<T>(value:T):T; } export interface Merged { left:string; } export interface Merged { right:number; }",
        ),
        ("globals.d.ts", "interface Shared { title:string; }"),
    ]);
    member(module(&bindings, "fixture.sdk.Pair"), "value");
    let merged = module(&bindings, "fixture.sdk.Merged");
    member(merged, "left");
    member(merged, "right");
    let source = std::fs::read_to_string(options.output.join("fixture/sdk/Box.terl")).unwrap();
    assert!(source.contains("map[TMethod]"), "{source}");
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Box"), "map")["return_type"],
        "TMethod"
    );
}

#[test]
fn missing_import_is_incomplete_and_never_a_dynamic_public_alias() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "import type { Missing } from './absent'; export type Public = Missing;",
    )]);
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["module"] == "fixture.sdk.Public"));
    assert_eq!(bindings["coverage"]["complete"], false);
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reason"] == "ts_bindgen.unresolved_type_reference"));
}

#[test]
fn distinct_sources_with_the_same_type_name_keep_distinct_identities() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { Item as Left } from './a-b'; import { Item as Right } from './a_b'; export interface Pair { left: Left; right: Right; }",
        ),
        ("a-b.d.ts", "export interface Item { left: string; }"),
        ("a_b.d.ts", "export interface Item { right: number; }"),
    ]);
    let pair = module(&bindings, "fixture.sdk.Pair");
    assert_ne!(
        member(pair, "left")["return_type"],
        member(pair, "right")["return_type"]
    );
}

#[test]
fn declaration_cycles_are_loadable_and_inheritance_cycles_are_explicit() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { B } from './B'; export interface A { peer?: B; } export interface Cycle extends Cycle {}",
        ),
        (
            "B.d.ts",
            "import { A } from './Root'; export interface B { peer?: A; }",
        ),
    ]);
    assert!(
        member(module(&bindings, "fixture.sdk.A"), "peer")["return_type"]
            .as_str()
            .unwrap()
            .contains("Option[")
    );
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reason"] == "ts_bindgen.unresolved_heritage"));
}

#[test]
fn transitive_input_hashes_are_pinned_and_checked_on_reuse() {
    let (root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { Item } from './Item'; export type Public = Item;",
        ),
        ("Item.d.ts", "export interface Item { title: string; }"),
    ]);
    assert_eq!(bindings["inputs"].as_array().unwrap().len(), 2);
    std::fs::write(
        root.path().join("Item.d.ts"),
        "export interface Item { changed: boolean; }",
    )
    .unwrap();
    let options = Options {
        input: options.output.join("typescript-inputs.json"),
        namespace: None,
        output: root.path().join("changed"),
    };
    assert!(generate(root.path(), &options)
        .unwrap_err()
        .contains("sha256_mismatch"));
    assert!(!options.output.exists());
}

#[test]
fn named_reexports_namespace_imports_and_defaults_resolve() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import * as bundle from './barrel'; import Default from './default'; export type First = bundle.Public; export type Second = Default;",
        ),
        ("barrel.d.ts", "export { Item as Public } from './item';"),
        ("item.d.ts", "export interface Item { name: string; }"),
        (
            "default.d.ts",
            "export default class Default { id: number; }",
        ),
    ]);
    member(module(&bindings, "fixture.sdk.First"), "name");
    member(module(&bindings, "fixture.sdk.Second"), "id");
}

#[test]
fn inline_import_types_resolve_exports_and_qualify_arguments_in_the_importer() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            export interface Model { own: boolean; }
            export interface Runtime {
                box: import('./barrel.js').sdk.Box<Model>;
                presets: import('./types').Box;
                readonly defaultValue: import('./types').default;
                hidden: import('./types').Private;
                external: import('some-package').External;
            }
        "#,
        ),
        ("barrel.d.ts", "export * as sdk from './types';"),
        (
            "types/index.d.ts",
            r#"
            export interface Box<T = string> { value: T; }
            export default interface DefaultValue { label: string; }
            interface Private { label: string; }
        "#,
        ),
    ]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    let box_type = member(runtime, "box")["return_type"].as_str().unwrap();
    assert!(
        box_type.ends_with(".types.index.Box[fixture.sdk.Model]"),
        "{box_type}"
    );
    assert!(member(runtime, "presets")["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".Box[std.js.String.JsString]"));
    assert!(member(runtime, "default_value")["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".DefaultValue"));
    assert_eq!(runtime["members"].as_array().unwrap().len(), 3);
    assert_eq!(bindings["inputs"].as_array().unwrap().len(), 3);
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|skip| skip["reason"] == "ts_bindgen.unresolved_import_type"));
}

#[test]
fn required_callable_value_queries_preserve_provider_types_and_overloads() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import * as commands from './barrel.js';
            export interface Entry { wrong: boolean; }
            export interface Runtime<Entry> {
                lookup: typeof commands.publicLookup;
                optional?: typeof commands.publicLookup;
                withThis: typeof commands.withThis;
            }
        "#,
        ),
        (
            "barrel.d.ts",
            "export { lookup as publicLookup, withThis } from './commands';",
        ),
        (
            "commands.d.ts",
            r#"
            export interface Entry { label: string; }
            export declare function lookup(key: string, field?: string): Entry | undefined;
            export declare function lookup(index: number): Entry;
            export declare function withThis(this: Entry): string;
        "#,
        ),
    ]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    let lookup = member(runtime, "lookup");
    assert_eq!(lookup["js_name"], "lookup");
    assert_eq!(lookup["parameters"][1]["optional"], true);
    let result = lookup["return_type"].as_str().unwrap();
    assert!(result.contains(".commands.Entry"), "{result}");
    assert_eq!(
        member(runtime, "lookup_overload_2")["parameters"][0]["type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(runtime["members"].as_array().unwrap().len(), 2);
}

#[test]
fn indexed_optional_listener_arguments_keep_their_raw_javascript_representation() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Listener = { receive(value?: unknown, source?: object): void }["receive"];
        export interface Source {
          watch(listener?: Listener): (() => void) | undefined;
          nested?: (source: object) => (() => void) | undefined;
        }
    "#,
    )]);
    let source = module(&bindings, "fixture.sdk.Source");
    let watch = member(source, "watch");
    assert_eq!(
        watch["parameters"][0]["type"],
        "(std.js.Unknown, std.js.Object | std.js.Undefined) -> std.core.Unit"
    );
    assert_eq!(watch["parameters"][0]["optional"], true);
    assert_eq!(watch["return_type"], "std.core.Option[() -> std.core.Unit]");
    assert_eq!(watch["undefined_only"], true);
    assert_eq!(
        member(source, "nested")["return_type"],
        "std.core.Option[(std.js.Object) -> ((() -> std.core.Unit) | std.js.Undefined)]"
    );
}

#[test]
fn indexed_rest_listener_preserves_unknown_arguments_and_cleanup() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Listener = { receive(...args: unknown[]): unknown }["receive"];
        export interface Source {
          on(name: string, listener: Listener): () => void;
        }
    "#,
    )]);
    let on = member(module(&bindings, "fixture.sdk.Source"), "on");
    assert_eq!(
        on["parameters"][1]["type"],
        "std.js.Callable.VariadicCallable[std.js.Callable.UnknownArguments]"
    );
    assert_eq!(on["return_type"], "() -> std.core.Unit");
}

#[test]
fn ambiguous_star_exports_do_not_resolve_by_file_order() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { Item } from './barrel'; export type Public = Item;",
        ),
        (
            "barrel.d.ts",
            "export * from './one'; export * from './two';",
        ),
        ("one.d.ts", "export interface Item { one: string; }"),
        ("two.d.ts", "export interface Item { two: string; }"),
    ]);
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["module"] == "fixture.sdk.Public"));
    assert_eq!(bindings["coverage"]["complete"], false);
}

#[test]
fn inherited_method_generics_do_not_capture_derived_type_arguments() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Base<T> { pair<U>(first:T, second:U):U; } export interface Derived<U> extends Base<U> {}",
    )]);
    let method = member(module(&bindings, "fixture.sdk.Derived"), "pair");
    assert_eq!(method["parameters"][0]["type"], "U");
    assert_eq!(method["parameters"][1]["type"], "UMethod");
    assert_eq!(method["return_type"], "UMethod");
}

#[test]
fn unapplied_generic_aliases_are_reported_instead_of_emitting_invalid_types() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Generic<T> { value:T; } export type Invalid = Generic;",
    )]);
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["module"] == "fixture.sdk.Invalid"));
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reason"] == "ts_bindgen.unresolved_generic_arguments"));
}

#[test]
fn public_generic_reexports_keep_their_type_parameters() {
    let (_, _, bindings) = fixture(&[
        ("Root.d.ts", "export * from './barrel';"),
        ("barrel.d.ts", "export { Item as Public } from './Item';"),
        ("Item.d.ts", "export interface Item<T> { value:T; }"),
    ]);
    let public = module(&bindings, "fixture.sdk.Public");
    assert_eq!(member(public, "value")["return_type"], "T");
    assert_eq!(bindings["coverage"]["complete"], true);
}

#[test]
fn methods_keep_key_prefixes_and_suffixed_paths_as_checked_arguments() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Keys<T> = Extract<keyof T, string>;
        type Head<S extends string> = S extends `${infer P}.${string}` ? P | Head<P> : never;
        type Prefix<T> = Keys<T> | Head<Keys<T>>;
        type Glob<T> = Prefix<T> extends infer K ? K extends string ? `${K}.**` : never : never;
        type Paths<T> = Prefix<T> | Glob<T>;
        export interface Registry<Shape> {
            register(key: Paths<Shape>, callback: () => boolean): this;
        }
        "#,
    )]);
    let output = module(&bindings, "fixture.sdk.Registry");
    let register = member(output, "register");
    assert_eq!(register["parameters"][0]["type"], "TKey");
    assert_eq!(register["return_type"], "fixture.sdk.Registry[Shape]");
    let source =
        std::fs::read_to_string(options.output.join(output["source"].as_str().unwrap())).unwrap();
    assert!(
        source.contains(r#"KeyPaths[Shape, Atom["."], Atom[".**"]], TKey]"#),
        "{source}"
    );
}

#[test]
fn named_dictionary_bounds_keep_result_type_arguments_and_record_evidence() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Entry = { params?: Record<string, unknown> };
        export type Entries = Record<string, Entry>;
        export interface Result<T> { readonly values: T; }
        export interface Factory { create<T extends Entries>(name: string): Result<T>; }
        "#,
    )]);
    let factory = module(&bindings, "fixture.sdk.Factory");
    let create = member(factory, "create");
    assert!(create["type_application"].is_null());
    assert_eq!(create["return_type"], "fixture.sdk.Result[T]");
    let shape = &module(&bindings, "fixture.sdk.Entry")["typescript_record_shape"];
    assert_eq!(shape[0]["key"], "params");
    assert_eq!(shape[0]["required"], false);
    let test =
        std::fs::read_to_string(options.output.join(factory["test"].as_str().unwrap())).unwrap();
    assert!(test.contains("Factory.create[T]("), "{test}");
}

#[test]
fn nominal_method_bounds_preserve_the_inferred_host_type() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export declare class Target { name(): string; }
        export type TargetAlias = Target;
        export interface Binding<T> { readonly target: T; }
        export interface Engine {
            bind<T extends TargetAlias>(target: T): Binding<T>;
        }
        "#,
    )]);
    let engine = module(&bindings, "fixture.sdk.Engine");
    let handle = member(engine, "bind");
    assert_eq!(handle["parameters"][0]["type"], "T");
    assert_eq!(handle["return_type"], "fixture.sdk.Binding[T]");
    let source =
        std::fs::read_to_string(options.output.join(engine["source"].as_str().unwrap())).unwrap();
    assert!(
        source.contains("bind[T => fixture.sdk.TargetAlias]"),
        "{source}"
    );
}

#[test]
fn unsupported_inherited_types_and_constraints_do_not_hide_independent_members() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface State { state: string; }
         export declare class Parent<T> { data:T; available(): boolean; }
         export declare class Child<T> extends Parent<T & { tag: string }> {
             combined: State & T;
             object: T & object;
             name: string;
             restricted<U extends string>(value: U): U;
         }",
    )]);
    let child = module(&bindings, "fixture.sdk.Child");
    member(child, "name");
    assert_eq!(member(child, "available")["return_type"], "Bool");
    assert_eq!(
        member(child, "combined")["return_type"],
        "std.js.Intersection[fixture.sdk.State, T]"
    );
    assert_eq!(
        member(child, "object")["return_type"],
        "std.js.Intersection[T, std.js.Object]"
    );
    assert!(!child["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == "restricted"));
    assert_eq!(bindings["coverage"]["complete"], false);
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "Child.data"
            && entry["reason"] == "ts_bindgen.unsupported_type"));
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["reason"] == "ts_bindgen.unsupported_generic_constraint"));
}

#[test]
fn computed_factory_defaults_keep_checked_callbacks_and_complete_records() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Options<C> { title?: string; controller?: C; scope?: boolean; }
        interface BaseController { debug?: boolean; }
        type Registration<C> = Omit<Options<C>, "scope"> & (
            BaseController extends C ? Pick<Options<C>, "scope"> : { scope: true }
        );
        type Link = (...args: [title: string, suffix?: string]) => void;
        type Checked<D> = D extends { controller: infer C } ? D & { controller: C } : D;
        type Result<C, D> = D & (Registration<C> | Link) & Checked<NoInfer<D>>;
        type Factory<C, D> = ((...args: never[]) => Result<C, D>)
            | (string | ((...args: never[]) => Result<C, D>))[];
        export interface Registry {
            register<C = unknown, const D = unknown>(name: string, factory: Factory<C, D>): this;
        }
        export type Copy = Omit<Options<string>, never>;
        "#,
    )]);
    let register = member(module(&bindings, "fixture.sdk.Registry"), "register");
    assert_eq!(register["partial"], true);
    let factory = "std.js.Callable.VariadicFunction[std.js.Callable.NeverArguments, ((std.js.String.JsString, std.js.String.JsString | std.js.Undefined) -> std.core.Unit) | fixture.sdk.Options[std.js.Unknown]]";
    assert_eq!(
        register["parameters"][1]["type"],
        format!("std.js.Array[{factory} | std.js.String.JsString] | {factory}")
    );
    let registry = module(&bindings, "fixture.sdk.Registry");
    let shape_factory = member(registry, "register_overload_2");
    assert_eq!(shape_factory["receiver_overload_of"], "register");
    assert_eq!(
        shape_factory["type_constraints"],
        serde_json::json!(["fixture.sdk.records.OptionsFactoryResult"]),
    );
    let copy = module(&bindings, "fixture.sdk.Copy");
    assert_eq!(
        member(copy, "controller")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
}

#[test]
fn bounded_registration_keeps_a_constructible_dictionary_of_records() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Definition = {
            initial: string;
            commands: Record<string, {
                pending: string | { to: string; priority?: number };
            }>;
        };
        export interface Registry {
            register<T extends Definition>(name: string, definition: T | (() => T)): this;
            identity<T extends Definition>(definition: T): T;
        }
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let register = member(registry, "register");
    assert!(register["partial"].is_null());
    assert_eq!(register["type_parameters"], serde_json::json!(["T"]));
    assert_eq!(
        register["type_constraints"],
        serde_json::json!(["fixture.sdk.Definition"])
    );
    assert_eq!(register["parameters"][1]["type"], "(() -> T) | T");
    assert!(registry["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| member["name"] != "identity"));
    let definition = member(
        module(&bindings, "fixture.sdk.records.Definition"),
        "construct",
    );
    assert_eq!(
        definition["parameters"][1]["type"],
        "std.js.Record[fixture.sdk.records.DefinitionCommands]"
    );
    let command = member(
        module(&bindings, "fixture.sdk.records.DefinitionCommands"),
        "construct",
    );
    assert!(command["partial"].is_null());
    assert_eq!(command["js_names"], serde_json::json!(["pending"]));
    assert_eq!(
        command["parameters"][0]["type"],
        "fixture.sdk.records.DefinitionCommandsPending | std.js.String.JsString"
    );
}

#[test]
fn correlated_lookup_projects_known_keys_in_inherited_intersections() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Services, Tokens } from './services';
             export declare class Injector<Custom extends object = object> extends Services<Tokens & Custom> {}
             export type DefaultInjector = Injector;
             export type Scoped<T extends object> = Injector<T>;
             type CustomServices = { customEnabled: boolean; customTitle?: string; };
             export type CustomInjector = Scoped<CustomServices>;
             export type ForwardedInjector = CustomInjector;",
        ),
        (
            "services.d.ts",
            "export interface Tokens<T = boolean> { $enabled: T; $title?: string; }
             export declare class Services<T> {
                 get<K extends Extract<keyof T, string>>(key: K): T[K];
                 get<R = unknown>(key: string): R;
             }",
        ),
    ]);
    let injector = module(&bindings, "fixture.sdk.DefaultInjector");
    let enabled = member(injector, "get_enabled");
    assert_eq!(enabled["fixed_key"], "$enabled");
    assert_eq!(enabled["js_name"], "get");
    assert_eq!(enabled["arity"], 1);
    assert_eq!(enabled["return_type"], "Bool");
    assert_eq!(enabled["partial"], true);
    let title = member(injector, "get_title");
    assert_eq!(title["fixed_key"], "$title");
    assert_eq!(
        title["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(title["undefined_only"], true);
    assert_eq!(member(injector, "get")["return_type"], "R");
    for name in [
        "fixture.sdk.CustomInjector",
        "fixture.sdk.ForwardedInjector",
    ] {
        let custom = module(&bindings, name);
        assert_eq!(member(custom, "get_enabled"), enabled);
        assert_eq!(member(custom, "get")["return_type"], "R");
        assert_eq!(
            member(custom, "get_custom_enabled")["fixed_key"],
            "customEnabled"
        );
        assert_eq!(member(custom, "get_custom_enabled")["return_type"], "Bool");
        assert_eq!(
            member(custom, "get_custom_title")["return_type"],
            "std.core.Option[std.js.String.JsString]"
        );
    }
    assert_eq!(bindings["coverage"]["complete"], false);
}

#[test]
fn indexed_union_properties_keep_their_array_shape_and_writes() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { state: string }
        export interface Message { output: unknown }
        export interface Command<C extends Contract, M extends Message> {
            from: C["state"] | readonly C["state"][];
            readonly fixed: C["state"] | readonly C["state"][];
        }
        export type PublicCommand<A extends Contract, B extends Message> = Command<A, B>;
        "#,
    )]);
    let binding = module(&bindings, "fixture.sdk.PublicCommand");
    let union = "TFieldValue | std.js.ReadonlyArray[TFieldValue]";
    assert_eq!(member(binding, "from_")["return_type"], union);
    assert_eq!(member(binding, "fixed")["return_type"], union);
    let setter = member(binding, "set_from_");
    assert_eq!(setter["kind"], "setter");
    assert_eq!(setter["parameters"][0]["type"], union);
    assert_eq!(
        setter["type_parameters"],
        serde_json::json!(["TFieldValue", "A", "B"])
    );
    assert!(binding["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "set_fixed"));
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/PublicCommand.terl")).unwrap();
    assert!(source.contains("B => {output: std.js.Unknown}"));
    assert!(source.contains("FieldType[A, Atom[\"state\"], TFieldValue]"));
}

#[test]
fn indexed_callback_aliases_keep_input_result_and_reexported_bounds() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { name: string }
        export interface Message { input: unknown; output: unknown }
        export interface Context<C, I> { readonly context: C; readonly input: I }
        export type Handler<C extends Contract, M extends Message> =
            (context: Context<C, M["input"]>) => M["output"] | Promise<M["output"]>;
        export type PublicHandler<A extends Contract, B extends Message> = Handler<A, B>;
        "#,
    )]);
    let binding = module(&bindings, "fixture.sdk.PublicHandler");
    let call = member(binding, "call");
    assert_eq!(call["kind"], "call");
    assert_eq!(
        call["type_parameters"],
        serde_json::json!(["TFieldValue", "TFieldValue_", "A", "B"])
    );
    assert_eq!(
        call["parameters"][0]["type"],
        "fixture.sdk.Context[A, TFieldValue]"
    );
    assert_eq!(
        call["return_type"],
        "TFieldValue_ | std.js.Promise[TFieldValue_]"
    );
    assert_eq!(
        call["type_constraints"][2],
        "{name: std.js.String.JsString}"
    );
    assert_eq!(
        call["type_constraints"][3],
        "{input: std.js.Unknown, output: std.js.Unknown}"
    );
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/PublicHandler.terl")).unwrap();
    assert!(source.contains("FieldType[B, Atom[\"input\"], TFieldValue]"));
    assert!(source.contains("FieldType[B, Atom[\"output\"], TFieldValue_]"));
}

#[test]
fn readonly_generic_property_keeps_the_declared_receiver_bounds() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context<Data extends object, Mode extends string> {
            readonly data: Readonly<Data>;
        }
        export type PublicContext<D extends object, M extends string> = Context<D, M>;
        "#,
    )]);
    for (name, parameters) in [("Context", ["Data", "Mode"]), ("PublicContext", ["D", "M"])] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        let data = member(output, "data");
        let [shape, mode] = parameters;
        assert_eq!(
            data["return_type"],
            format!("std.js.ReadonlyRecord[{shape}]")
        );
        assert_eq!(data["type_parameters"], serde_json::json!(parameters));
        let source = std::fs::read_to_string(
            options
                .output
                .join("fixture/sdk")
                .join(format!("{name}.terl")),
        )
        .unwrap();
        assert!(source.contains(&format!("{shape} => std.js.Object")));
        assert!(source.contains(&format!("{mode} => std.js.String.JsString")));
    }
}

#[test]
fn indexed_generic_properties_project_all_fields_through_reexports() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { data: object; events: object; state: string; }
        export interface Hook<D, E, S> { readonly data: D; readonly events: E; readonly state: S; }
        export interface Pair<A, B> { readonly first: A; readonly second: B; }
        export interface Config<C extends Contract> {
            readonly hooks?: Hook<C["data"], C["events"], C["state"]>;
            readonly pair: Pair<C["data"], C["data"]>;
        }
        export type PublicConfig<TFieldValue extends Contract> = Config<TFieldValue>;
        "#,
    )]);
    let direct = module(&bindings, "fixture.sdk.Config");
    let hooks = member(direct, "hooks");
    assert_eq!(
        hooks["type_parameters"],
        serde_json::json!(["TFieldValue", "TFieldValue_", "TFieldValue__", "C"])
    );
    assert_eq!(hooks["undefined_only"], true);
    assert_eq!(
        member(direct, "pair")["type_parameters"],
        serde_json::json!(["TFieldValue", "C"])
    );
    let alias = module(&bindings, "fixture.sdk.PublicConfig");
    let hooks = member(alias, "hooks");
    assert_eq!(
        hooks["return_type"],
        "std.core.Option[fixture.sdk.Hook[TFieldValue___, TFieldValue_, TFieldValue__]]"
    );
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/PublicConfig.terl")).unwrap();
    assert!(source.contains("FieldType[TFieldValue, Atom[\"data\"], TFieldValue___]"));
    assert!(source.contains("FieldType[TFieldValue, Atom[\"events\"], TFieldValue_]"));
    assert!(source.contains("FieldType[TFieldValue, Atom[\"state\"], TFieldValue__]"));
}

#[test]
fn open_record_intersections_keep_fields_that_agree_across_branches() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { data: object; state: string }
        type Extras<D extends object> = keyof D extends never
            ? { data?: D; common: boolean; mode: "empty" }
            : { data: D; common: boolean; mode: "provided" };
        export type Config<C extends Contract> = {
            id?: string;
            initial: C["state"];
        } & Extras<C["data"]>;
        "#,
    )]);
    let config = module(&bindings, "fixture.sdk.Config");
    assert_eq!(
        member(config, "id")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(member(config, "initial")["return_type"], "TFieldValue");
    assert_eq!(member(config, "common")["return_type"], "Bool");
    assert_eq!(member(config, "data")["return_type"], "TFieldValue");
    assert!(config["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| { !matches!(entry["name"].as_str(), Some("mode" | "construct")) }));
    let source = std::fs::read_to_string(options.output.join("fixture/sdk/Config.terl")).unwrap();
    assert!(source.contains("FieldType[C, Atom[\"state\"], TFieldValue]"));
    assert!(source.contains("KeyDependentFieldType[C, Atom[\"data\"], TFieldValue]"));
}

#[test]
fn partial_of_already_optional_properties_retains_the_named_record() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Options<T = string> {
            label?: T;
            ready?: (value: T) => boolean;
        }
        export interface Config {
            defaults?: Partial<Options>;
        }
        "#,
    )]);
    let config = module(&bindings, "fixture.sdk.Config");
    let options = "fixture.sdk.Options[std.js.String.JsString]";
    assert_eq!(
        member(config, "defaults")["return_type"],
        format!("std.core.Option[{options}]")
    );
    assert_eq!(
        member(config, "construct_2")["parameters"][0]["type"],
        options
    );
}

#[test]
fn generic_string_key_properties_keep_their_domain_and_mutability() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract<S> {
            from: Extract<keyof S, string>;
            readonly to: Extract<keyof S, string>;
        }
        export type Alias<S> = Contract<S>;
        "#,
    )]);
    for name in ["Contract", "Alias"] {
        let contract = module(&bindings, &format!("fixture.sdk.{name}"));
        for property in ["from_", "to"] {
            assert_eq!(
                member(contract, property)["return_type"],
                "std.js.StringKeys[S]"
            );
        }
        let setter = member(contract, "set_from_");
        assert_eq!(setter["kind"], "setter");
        assert_eq!(setter["parameters"][0]["type"], "TKey");
        assert!(!contract["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "set_to"));
        let source = std::fs::read_to_string(
            options
                .output
                .join("fixture/sdk")
                .join(format!("{name}.terl")),
        )
        .unwrap();
        assert!(source.lines().any(|line| {
            line.contains("set_from_[TKey](value: TKey)") && line.contains("StringKey[S, TKey]")
        }));
    }
}

#[test]
fn readonly_indexed_properties_preserve_the_projected_shape() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { data: object; }
        export interface Context<T extends Contract> {
            readonly data: Readonly<T["data"]>;
        }
        export type Settings = { data: { label: string; enabled: boolean; note?: string | null } };
        export type FixedContext = Context<Settings>;
        "#,
    )]);
    let open = member(module(&bindings, "fixture.sdk.Context"), "data");
    assert_eq!(open["return_type"], "std.js.ReadonlyRecord[TFieldValue]");
    let fixed = member(module(&bindings, "fixture.sdk.FixedContext"), "data");
    assert_eq!(
        fixed["return_type"],
        "std.js.ReadonlyRecord[{label: std.js.String.JsString, enabled: Bool, note: std.js.Null | std.js.String.JsString | std.js.Undefined}]"
    );
}

#[test]
fn closed_indexed_lookup_preserves_key_and_result_constraints() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Settings { enabled: boolean; mode: "view" | "edit"; }
        export interface OptionalSettings { title?: string; }
        export interface Source {
            read<K extends keyof Settings>(key: K): Settings[K];
            optional<K extends keyof OptionalSettings>(key: K): OptionalSettings[K];
        }
        "#,
    )]);
    let source = module(&bindings, "fixture.sdk.Source");
    let read = member(source, "read");
    assert_eq!(
        read["type_parameters"],
        serde_json::json!(["K", "TFieldValue"])
    );
    let generated =
        std::fs::read_to_string(options.output.join("fixture/sdk/Source.terl")).unwrap();
    assert!(
        generated.contains(
            "[std.js.Record.FieldType[Settings, K, TFieldValue], std.js.Record.StringKey[Settings, K]]"
        ),
        "{generated}"
    );
    assert_eq!(read["return_type"], "TFieldValue");
    assert!(read["partial"].is_null());
    assert_eq!(member(source, "read_enabled")["return_type"], "Bool");
    let mode = member(source, "read_mode");
    assert_eq!(mode["fixed_key"], "mode");
    assert!(mode["return_type"]
        .as_str()
        .unwrap()
        .starts_with("fixture.sdk.literals."));
    assert!(mode["partial"].is_null());
    assert_eq!(member(source, "optional_title")["partial"], true);
}

#[test]
fn indexed_projection_requires_the_same_key_domain_and_unshadowed_extract() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Extract<T, U> = U;
         interface Fields { title: string; }
         interface Other { different: boolean; }
         export interface Reader {
             shadowed<K extends Extract<keyof Fields, string>>(key: K): Fields[K];
             unrelated<K extends keyof Fields>(key: K): Other[K];
             exact<K extends keyof Fields>(key: K): Fields[K];
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    assert_eq!(member(reader, "exact_title")["fixed_key"], "title");
    assert!(reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "shadowed_title" && entry["name"] != "unrelated_title"));
}

#[test]
fn object_utilities_select_nested_fields_without_merging_rendering_alternatives() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Rendering } from './rendering';
             export type Name = NonNullable<Rendering['label']>;
             export type Template = NonNullable<Rendering['template']>;
             export type View = NonNullable<Rendering['view']>;
             export type Missing = Rendering['missing'];",
        ),
        (
            "rendering.d.ts",
            "interface Options<T = string> { label?: T; template?: string; view?: boolean; }
             type Frame = Pick<Options, 'label' | 'template'>;
             export type Rendering = Omit<Frame, 'template'> & (
                    {template: Options['template']; view?: never}
                  | {template?: never; view: boolean}
             );",
        ),
    ]);
    for (name, expected) in [
        ("Name", "std.js.String.JsString"),
        ("Template", "std.js.String.JsString"),
        ("View", "Bool"),
    ] {
        let alias = module(&bindings, &format!("fixture.sdk.{name}"));
        let file = options.output.join(alias["summary"].as_str().unwrap());
        let source = std::fs::read_to_string(file).unwrap();
        assert!(
            source
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains(&format!("pub type {name} = {expected}.")),
            "{source}"
        );
    }
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Missing"));
}

#[test]
fn method_bearing_object_aliases_project_members_without_changing_returns() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Base } from './base';
             type Removed = 'replace' | 'excluded';
             export type Projected<T extends { id: string }> = Omit<Base<T>, Removed> & {
                 replace(next: T): Projected<T>;
             };
             export type Picked = Pick<Base<number>, 'fluent' | 'name'> & {
                 finish(): boolean;
             };
             declare class Host {
                 static readonly category: string;
                 constructor();
                 read(): boolean;
             }
             export type Hosted = Omit<Host, 'unrelated'> & { done(): boolean; };
             export type Conflicting = Base<string> & { replace(fast: boolean): boolean; };",
        ),
        (
            "base.d.ts",
            "export interface Base<T> {
                 (): boolean;
                 readonly name: string;
                 fluent(value: T): this;
                 replace(value: number): number;
                 excluded<U extends string>(name: U): U;
             }",
        ),
    ]);
    let projected = module(&bindings, "fixture.sdk.Projected");
    let fluent = member(projected, "fluent");
    assert_eq!(fluent["parameters"][0]["type"], "T");
    let result = fluent["return_type"].as_str().unwrap();
    assert!(result.ends_with(".Base[T]"), "{result}");
    let replace = member(projected, "replace");
    assert_eq!(replace["parameters"][0]["type"], "T");
    assert_eq!(replace["return_type"], "fixture.sdk.Projected[T]");
    assert_eq!(projected["members"].as_array().unwrap().len(), 3);
    let source =
        std::fs::read_to_string(options.output.join(projected["source"].as_str().unwrap()))
            .unwrap();
    assert!(source.contains("pub opaque type Projected[T]."), "{source}");

    let picked = module(&bindings, "fixture.sdk.Picked");
    assert_eq!(picked["members"].as_array().unwrap().len(), 3);
    assert_eq!(
        member(picked, "fluent")["parameters"][0]["type"],
        "std.js.Number.JsNumber"
    );
    let hosted = module(&bindings, "fixture.sdk.Hosted");
    assert_eq!(hosted["members"].as_array().unwrap().len(), 2);
    assert!(bindings["skipped"].as_array().unwrap().iter().all(|entry| {
        entry["source"] != "Hosted.constructor" && entry["source"] != "Hosted.category"
    }));
    let conflict = module(&bindings, "fixture.sdk.Conflicting");
    assert!(conflict["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "replace"));
    assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
        entry["source"] == "Conflicting.replace"
            && entry["reason"] == "ts_bindgen.unsupported_intersected_member"
    }));
}

#[test]
fn computed_interface_fields_follow_local_and_imported_literal_constants() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { exportedKey as importedKey, symbolKey } from './public';
             import { hidden } from './keys';
             declare const localKey: '$local';
             declare const nestedKey: '$nested';
             export interface Nested { code: number; }
             export interface Config {
               [localKey]?: string;
               readonly [importedKey]: number;
               [nestedKey]?: Nested;
             }
             export interface UnsupportedConfig {
               [symbolKey]?: boolean;
               [hidden]?: boolean;
             }
             type Value<K extends keyof Config> = NonNullable<Config[K]>;
             export type Local = Value<'$local'>;
             export type Remote = Value<'$remote'>;
             export type NestedValue = Value<'$nested'>;",
        ),
        (
            "public.d.ts",
            "export { sourceKey as exportedKey, symbolKey } from './keys';",
        ),
        (
            "keys.d.ts",
            "export declare const sourceKey: '$remote';
             export declare const symbolKey: unique symbol;
             declare const hidden: '$hidden';",
        ),
    ]);
    let config = module(&bindings, "fixture.sdk.Config");
    assert_eq!(member(config, "local")["js_name"], "$local");
    assert_eq!(member(config, "remote")["js_name"], "$remote");
    assert_eq!(member(config, "set_local")["kind"], "setter");
    let nested = member(config, "set_nested");
    assert_eq!(nested["js_name"], "$nested");
    assert_eq!(
        nested["parameters"][0]["type"],
        "std.core.Option[fixture.sdk.Nested]"
    );
    let members = config["members"].as_array().unwrap();
    assert!(members.iter().all(|entry| entry["name"] != "set_remote"));
    let unsupported = module(&bindings, "fixture.sdk.UnsupportedConfig");
    assert!(unsupported["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["js_name"] != "$hidden"));
    for (name, ty) in [
        ("Local", "std.js.String.JsString"),
        ("Remote", "std.js.Number.JsNumber"),
        ("NestedValue", "fixture.sdk.Nested"),
    ] {
        let source =
            std::fs::read_to_string(options.output.join(format!("fixture/sdk/{name}.terl")))
                .unwrap();
        assert!(
            source.contains(&format!("pub type {name} = {ty}.")),
            "{source}"
        );
    }
    let skipped = bindings["skipped"].as_array().unwrap();
    assert_eq!(
        skipped
            .iter()
            .filter(|entry| entry["source"]
                .as_str()
                .unwrap()
                .starts_with("UnsupportedConfig.property")
                && entry["reason"] == "ts_bindgen.unsupported_property_key")
            .count(),
        2
    );
}

#[test]
fn indexed_members_resolve_nested_lookups_on_checked_concrete_aliases() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface Contract { state: string; data: object }
        export type Status = 'idle' | 'done';
        export interface Job<C extends Contract> {
            readonly state: C['state'];
            readonly data: C['data'];
            readonly label: C['data']['displayLabel'];
        }
        export type Concrete = { state: Status; data: { displayLabel: string } };
        export type Closed = Job<Concrete>;
        export type Invalid = Job<{ state: boolean; data: { displayLabel: string } }>;
        export type SelectedState = Closed['state'];
        export type SelectedLabel = Closed['label'];
        export interface Values {
            state(): SelectedState;
            label(): SelectedLabel;
        }
        "#,
    )]);
    let closed = module(&bindings, "fixture.sdk.Closed");
    assert_eq!(member(closed, "state")["return_type"], "fixture.sdk.Status");
    assert_eq!(
        member(closed, "data")["return_type"],
        "{displayLabel: std.js.String.JsString}"
    );
    assert_eq!(
        member(closed, "label")["return_type"],
        "std.js.String.JsString"
    );
    assert!(module(&bindings, "fixture.sdk.Invalid")["members"]
        .as_array()
        .unwrap()
        .is_empty());
    let values = module(&bindings, "fixture.sdk.Values");
    assert_eq!(member(values, "state")["return_type"], "fixture.sdk.Status");
    assert_eq!(
        member(values, "label")["return_type"],
        "std.js.String.JsString"
    );
}

#[test]
fn closed_mixed_transition_unions_keep_the_literal_and_optional_method() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type State = 'queued' | 'running' | 'done';
        export type Input = { label: string };
        export type UnmappedInput = { displayLabel: string };
        export interface Context<T> { readonly input: T }
        type Target<S extends string, T> = S | { to: S; update?(context: Context<T>): void };
        export type Valid = Target<State, Input>;
        export type Invalid = Target<number, Input>;
        export type Unmapped = Target<State, UnmappedInput>;
        type Branch = Exclude<Valid, string>;
        type Update = NonNullable<Branch['update']>;
        export type UpdateContext = Update extends (context: infer C) => void ? C : never;
        export interface Registry { register(transition: Valid): void }
        "#,
    )]);
    let register = member(module(&bindings, "fixture.sdk.Registry"), "register");
    assert_eq!(register["parameters"][0]["type"], "fixture.sdk.Valid");
    let record = module(&bindings, "fixture.sdk.records.Valid");
    let constructor = member(record, "construct");
    assert_eq!(constructor["js_names"], serde_json::json!(["to", "update"]));
    assert_eq!(constructor["parameters"][0]["type"], "fixture.sdk.State");
    assert_eq!(
        constructor["parameters"][1]["type"],
        "(fixture.sdk.Context[fixture.sdk.Input]) -> std.core.Unit"
    );
    assert_eq!(constructor["parameters"][1]["optional"], true);
    module(&bindings, "fixture.sdk.Valid");
    assert_eq!(
        member(module(&bindings, "fixture.sdk.UpdateContext"), "input")["return_type"],
        "fixture.sdk.Input"
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| !matches!(
            entry["module"].as_str(),
            Some(
                "fixture.sdk.Invalid"
                    | "fixture.sdk.Unmapped"
                    | "fixture.sdk.records.Invalid"
                    | "fixture.sdk.records.Unmapped"
            )
        )));
}

#[test]
fn conditional_policy_views_keep_the_shared_fields_and_keyed_payload() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context<Events extends object, Payload> {
            readonly type: string;
            readonly payload: Payload;
            readonly events: Events;
        }
        type Keys<Events> = Extract<keyof Events, string>;
        export type Policy<Events extends object> = (
            context: string extends keyof Events
                ? Context<Events, Events extends Record<string, infer Payload> ? Payload : unknown>
                : { [Key in Keys<Events>]: Context<Events, Events[Key]> & {
                    readonly type: Key
                  } }[Keys<Events>]
        ) => "allow" | "deny";
        export interface Config<Events extends object> {
            readonly policy?: Policy<Events>;
        }
        "#,
    )]);
    let policy = module(&bindings, "fixture.sdk.Policy");
    let source =
        std::fs::read_to_string(options.output.join(policy["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("Policy[Events => std.js.Object]"));
    assert!(source.contains("fixture.sdk.Policy.Context[Events]"));
    let context = module(&bindings, "fixture.sdk.Policy.Context");
    assert_eq!(member(context, "events")["return_type"], "Events");
    let narrow = member(context, "as_type");
    assert_eq!(narrow["kind"], "record_key_narrow");
    assert_eq!(narrow["js_name"], "type");
    let case = module(&bindings, "fixture.sdk.Policy.Context.Case");
    assert_eq!(member(case, "payload")["return_type"], "TPayload");
    let config = module(&bindings, "fixture.sdk.Config");
    assert_eq!(
        member(config, "policy")["return_type"],
        "std.core.Option[fixture.sdk.Policy[Events]]"
    );
}

#[test]
fn generic_mapped_records_bind_a_checked_view_for_each_string_key() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Envelope<Events extends object> = {
          [Event in Extract<keyof Events, string>]-?: {
            readonly type: Event;
            readonly payload: Events[Event];
            readonly origin: string;
          }
        }[Extract<keyof Events, string>];
        export type Handler<Events extends object> = (envelope: Envelope<Events>) => void;
        export interface Subscription<Events extends object> {
          readonly handler: Handler<Events>;
        }
        "#,
    )]);
    let envelope = module(&bindings, "fixture.sdk.Envelope");
    let narrow = member(envelope, "as_type");
    assert_eq!(narrow["kind"], "record_key_narrow");
    assert_eq!(narrow["js_name"], "type");
    assert_eq!(narrow["parameters"][0]["type"], "TKey");
    assert_eq!(
        narrow["return_type"],
        "std.core.Option[fixture.sdk.Envelope.Case[Events, TKey, TPayload]]"
    );
    let case = module(&bindings, "fixture.sdk.Envelope.Case");
    assert_eq!(member(case, "payload")["return_type"], "TPayload");
    for (name, module_path) in [
        ("Envelope", "fixture.sdk.Envelope"),
        ("Handler", "fixture.sdk.Handler"),
        ("Subscription", "fixture.sdk.Subscription"),
    ] {
        let file = module(&bindings, module_path)["source"].as_str().unwrap();
        let source = std::fs::read_to_string(options.output.join(file)).unwrap();
        assert!(source.contains(&format!("{name}[Events => std.js.Object]")));
    }
}

#[test]
fn specialized_callbacks_keep_discriminants_in_anonymous_record_parameters() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Decision = "allow" | "deny";
        export interface DecisionObject<T> { readonly decision: T }
        interface Context<Data extends object, Events extends object, Payload> {
            readonly data: Readonly<Data>;
            readonly payload: Payload;
            readonly events: Events;
        }
        type Keys<Events> = Extract<keyof Events, string>;
        type Policy<Data extends object, Events extends object> =
            (context: string extends keyof Events
                ? Context<Data, Events, Events extends Record<string, infer Payload> ? Payload : unknown>
                : {[Key in Keys<Events>]: Context<Data, Events, Events[Key]> & {readonly type: Key}}[Keys<Events>]
            ) => DecisionObject<Decision> | "allow" | "deny";
        export type Closed = Policy<{count: number}, {increment: number; rename: string}>;
        "#,
    )]);
    let closed = module(&bindings, "fixture.sdk.Closed");
    let source =
        std::fs::read_to_string(options.output.join(closed["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("(fixture.sdk.ClosedArgument1) ->"));
    assert!(source.contains("fixture.sdk.DecisionObject[fixture.sdk.Decision]"));
    assert!(source.contains("fixture.sdk.literals.ClosedResult"));
    let context = module(&bindings, "fixture.sdk.ClosedArgument1");
    assert_eq!(
        member(context, "data")["return_type"],
        "fixture.sdk.ClosedArgument1Data"
    );
    for (operation, case, payload) in [
        (
            "as_type_increment",
            "TypeIncrement",
            "std.js.Number.JsNumber",
        ),
        ("as_type_rename", "TypeRename", "std.js.String.JsString"),
    ] {
        let case = format!("fixture.sdk.ClosedArgument1.{case}");
        assert_eq!(
            member(context, operation)["return_type"],
            format!("std.core.Option[{case}]")
        );
        assert_eq!(
            member(module(&bindings, &case), "payload")["return_type"],
            payload
        );
    }
}

#[test]
fn open_optional_record_unions_keep_scalar_bounds_and_dependent_properties() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { state: string }
        export interface Context<Shape extends Contract, Input> {
            readonly state: Shape["state"];
            readonly input: Input;
        }
        export type Target<State extends string, C> = State | {
            to: State;
            update?(context: C): void;
        };
        export interface Command<Shape extends Contract, Input> {
            pending: Target<Shape["state"], Context<Shape, Input>>;
            cancelled?: Target<Shape["state"], Context<Shape, Input>>;
        }
        "#,
    )]);
    let target = module(&bindings, "fixture.sdk.Target");
    let source =
        std::fs::read_to_string(options.output.join(target["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("pub type Target[State => std.js.String.JsString, C]"));
    let record = module(&bindings, "fixture.sdk.records.Target");
    let source =
        std::fs::read_to_string(options.output.join(record["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("pub construct[State => std.js.String.JsString, C]"));
    let construct = member(record, "construct");
    assert_eq!(construct["parameters"][0]["type"], "State");
    assert_eq!(construct["parameters"][1]["type"], "(C) -> std.core.Unit");
    assert_eq!(construct["parameters"][1]["optional"], true);
    let command = module(&bindings, "fixture.sdk.Command");
    let target = "fixture.sdk.Target[TFieldValue, fixture.sdk.Context[Shape, Input]]";
    assert_eq!(member(command, "pending")["return_type"], target);
    assert_eq!(
        member(command, "set_pending")["parameters"][0]["type"],
        target
    );
    assert_eq!(
        member(command, "cancelled")["return_type"],
        format!("std.core.Option[{target}]")
    );
    let cancelled = member(command, "set_cancelled");
    assert_eq!(
        cancelled["parameters"][0]["type"],
        format!("std.core.Option[{target}]")
    );
    assert_eq!(cancelled["parameters"][0]["undefined_only"], true);
}

#[test]
fn mixed_unions_generate_optional_host_record_constructors() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Destination = string | { routeName?: string; retryCount?: number } | undefined;
        export interface Router { choose(select: () => Destination): Destination }
        "#,
    )]);
    let choose = member(module(&bindings, "fixture.sdk.Router"), "choose");
    assert_eq!(
        choose["parameters"][0]["type"],
        "() -> fixture.sdk.Destination"
    );
    assert_eq!(choose["return_type"], "fixture.sdk.Destination");
    let destination = module(&bindings, "fixture.sdk.records.Destination");
    let constructor = member(destination, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["routeName", "retryCount"])
    );
    assert_eq!(constructor["parameters"][0]["optional"], true);
    assert_eq!(constructor["parameters"][1]["optional"], true);
    let alias = std::fs::read_to_string(
        options.output.join(
            module(&bindings, "fixture.sdk.Destination")["source"]
                .as_str()
                .unwrap(),
        ),
    )
    .unwrap();
    assert!(alias
        .contains("fixture.sdk.records.Destination | std.js.String.JsString | std.js.Undefined"));
}

#[test]
fn inline_optional_record_unions_keep_referenced_record_types() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Decision = string | { routeName?: string; retryCount?: number } | undefined;
        export interface Settings {
          policy?: string | { routeName?: string; retryCount?: number } | Decision;
        }
        export interface Envelope<Message> {
          result: Message;
          error?: string | { code: string; details?: unknown };
          retry?: string | { context?: Message };
        }
        "#,
    )]);
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Settings"), "policy")["return_type"],
        "std.core.Option[fixture.sdk.Decision | std.js.String.JsString]"
    );
    let envelope = module(&bindings, "fixture.sdk.Envelope");
    assert_eq!(
        member(envelope, "error")["return_type"],
        "std.core.Option[fixture.sdk.records.EnvelopeError | std.js.String.JsString]"
    );
    assert_eq!(
        member(envelope, "retry")["return_type"],
        "std.core.Option[fixture.sdk.records.EnvelopeRetry[Message] | std.js.String.JsString]"
    );
    let error = module(&bindings, "fixture.sdk.records.EnvelopeError");
    let constructor = member(error, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["code", "details"])
    );
    assert_eq!(constructor["parameters"][1]["optional"], true);
    let retry = module(&bindings, "fixture.sdk.records.EnvelopeRetry");
    assert_eq!(
        member(retry, "context")["return_type"],
        "std.core.Option[Message]"
    );
}

#[test]
fn closed_computed_interfaces_construct_all_required_fields() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type State = 'idle' | 'done';
        export interface Options { states?: readonly State[]; name: string }
        interface Contract { state: string }
        export type ConcreteContract = { state: State };
        interface Context<C extends Contract, Input> { state: C['state']; input: Input }
        type Target<S extends string, C> = S | { to: S; update?(context: C): void };
        type Outcome<V> = V | Promise<V>;
        type Handler<C extends Contract, Input> = (context: Context<C, Input>) => Outcome<Input>;
        interface Command<C extends Contract, Input> {
          from: C['state'] | readonly C['state'][];
          target: Target<C['state'], Context<C, Input>>;
          execute?: Handler<C, Input>;
        }
        export type Concrete = Command<ConcreteContract, string>;
        export type ConcreteTarget = Concrete['target'];
        type Execute = NonNullable<Concrete['execute']>;
        export type ExecuteContext = Execute extends (context: infer C) => void ? C : never;
        export type Invalid = Command<{state: boolean}, string>;
        "#,
    )]);
    let concrete = module(&bindings, "fixture.sdk.Concrete");
    let options = module(&bindings, "fixture.sdk.Options");
    assert_eq!(
        member(options, "states")["return_type"],
        "std.core.Option[std.js.ReadonlyArray[fixture.sdk.State]]"
    );
    assert_eq!(
        member(options, "construct")["js_names"],
        serde_json::json!(["name"])
    );
    assert_eq!(
        member(options, "construct_2")["js_names"],
        serde_json::json!(["states", "name"])
    );
    let constructor = member(concrete, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["from", "target", "execute"])
    );
    assert_eq!(
        constructor["parameters"][0]["type"],
        "fixture.sdk.State | std.js.ReadonlyArray[fixture.sdk.State]"
    );
    assert_eq!(
        constructor["parameters"][1]["type"],
        "fixture.sdk.ConcreteTarget"
    );
    assert_eq!(
        constructor["parameters"][2]["type"],
        "(fixture.sdk.Context[fixture.sdk.ConcreteContract, std.js.String.JsString]) -> (std.js.Promise[std.js.String.JsString] | std.js.String.JsString)"
    );
    assert_eq!(constructor["parameters"][2]["optional"], true);
    assert!(concrete["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| { !member["name"].as_str().unwrap().starts_with("with_") }));
    assert_eq!(
        member(module(&bindings, "fixture.sdk.ExecuteContext"), "state")["return_type"],
        "fixture.sdk.State"
    );
    assert!(bindings["outputs"].as_array().unwrap().iter().all(|entry| {
        entry["module"] != "fixture.sdk.Invalid"
            || entry["members"]
                .as_array()
                .unwrap()
                .iter()
                .all(|member| member["kind"] != "record")
    }));
}

#[test]
fn dependent_records_preserve_contract_identity_and_optional_field_relaxation() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Contract { state: string; data: object }
        export type Config<C extends Contract> = { id: string; initial: C['state']; data: C['data'] };
        type Named<C extends Contract> = Omit<Config<C>, 'id'> & { id?: string };
        type Changed<C extends Contract> = Omit<Config<C>, 'id'> & { id?: boolean };
        export type Annotated<F> = [...string[], F];
        export interface Registry {
          register<C extends Contract>(name: string, config: Named<C>): this;
          factory<C extends Contract>(config: () => Named<C>): this;
          annotated<C extends Contract>(config: Annotated<() => Named<C>>): this;
          replace<C extends Contract>(name: string, config: Changed<C>): this;
        }
        export type Scope = { state: string; data: { label: string } };
        export type Concrete = Config<Scope>;
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let registration = member(registry, "register");
    assert_eq!(
        registration["type_constraints"],
        serde_json::json!(["{state: std.js.String.JsString, data: std.js.Object}"])
    );
    assert_eq!(
        registration["parameters"][1]["type"],
        "fixture.sdk.Config[C] | fixture.sdk.Named[C]"
    );
    assert_eq!(
        member(registry, "replace")["parameters"][1]["type"],
        "fixture.sdk.Changed[C]"
    );
    assert_eq!(
        member(registry, "factory")["parameters"][0]["type"],
        "(() -> fixture.sdk.Config[C]) | (() -> fixture.sdk.Named[C])"
    );
    assert_eq!(
        member(registry, "annotated")["parameters"][0]["type"],
        "fixture.sdk.Annotated[() -> fixture.sdk.Config[C]] | fixture.sdk.Annotated[() -> fixture.sdk.Named[C]]"
    );
    let concrete = module(&bindings, "fixture.sdk.Concrete");
    assert_eq!(
        member(concrete, "construct")["js_names"],
        serde_json::json!(["id", "initial", "data"])
    );
    assert_eq!(
        member(concrete, "data")["return_type"],
        "fixture.sdk.records.ConcreteData"
    );
    let source =
        std::fs::read_to_string(options.output.join(concrete["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("pub type Concrete = fixture.sdk.Config[fixture.sdk.Scope]."));
}

#[test]
fn scalar_bounded_intersections_keep_readable_discriminated_results() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Text = string;
        type Base<Value extends Text> = { value: Value };
        type PositiveStatus = 'changed' | 'stayed';
        export type Result<Value extends Text> = Base<Value> & (
            { ok: true; status: PositiveStatus } |
            { ok: false; status: 'denied'; reason?: string }
        );
        export type Invalid<Value extends number> = Base<Value> & (
            { ok: true; status: 'changed' } | { ok: false; status: 'denied' }
        );
        export type State = 'ready' | 'ended';
        export type Closed = Result<State>;
        export type InvalidArgument = Result<number>;
        export interface Reader { result(): Result<State>; }
        export interface InvalidReader { result(): Result<number>; }
        "#,
    )]);
    let result = module(&bindings, "fixture.sdk.Result");
    assert_eq!(member(result, "value")["return_type"], "Value");
    assert_eq!(member(result, "ok")["return_type"], "Bool");
    let status = "fixture.sdk.literals.ResultStatus";
    assert_eq!(member(result, "status")["return_type"], status);
    let status = module(&bindings, status);
    for value in ["changed", "stayed", "denied"] {
        member(status, value);
    }
    assert_eq!(
        member(result, "as_ok_false")["return_type"],
        "std.core.Option[fixture.sdk.Result.OkFalse[Value]]"
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Result.OkFalse"), "reason")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert!(result["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| member["kind"] != "shape_construct"));
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Closed"), "value")["return_type"],
        "fixture.sdk.State"
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Reader"), "result")["return_type"],
        "fixture.sdk.Result[fixture.sdk.State]"
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Invalid"
            && entry["module"] != "fixture.sdk.InvalidArgument"));
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "InvalidReader.result return"
            && entry["reason"] == "ts_bindgen.unsupported_generic_constraint"));
}

#[test]
fn closed_read_views_keep_selected_methods_and_readonly_fields() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Fields { label: string }
        interface Contract { data: object; mode: string }
        interface Reader<D extends object> { value(): D; reset(): void }
        type Report<D extends object> = Pick<Reader<D>, "value"> & { readonly data: Readonly<D> };
        type Setup<C extends Contract> = { mode: C["mode"]; check: (view: Report<C["data"]>) => boolean };
        export type Mode = "on" | "off";
        export type Bound = Setup<{data: Fields; mode: Mode}>;
        "#,
    )]);
    let view = module(&bindings, "fixture.sdk.bindings.BoundCheckArgument1");
    assert_eq!(member(view, "value")["return_type"], "fixture.sdk.Fields");
    assert!(view["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["name"] != "reset"));
    let data = module(&bindings, "fixture.sdk.bindings.BoundCheckArgument1Data");
    assert_eq!(
        member(data, "label")["return_type"],
        "std.js.String.JsString"
    );
    assert!(data["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["name"] != "set_label"));
    let bound = module(&bindings, "fixture.sdk.Bound");
    assert_eq!(
        member(bound, "construct")["parameters"][1]["type"],
        "(fixture.sdk.bindings.BoundCheckArgument1) -> Bool"
    );
    assert_eq!(module(&bindings, "fixture.sdk.Fields")["object_type"], true);
    assert!(module(&bindings, "fixture.sdk.Mode")["object_type"].is_null());
}

#[test]
fn indexed_bounds_resolve_the_selected_named_type() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type State = "idle" | "done";
        export type Contract = { state: State };
        type Bound = { state: string };
        type Wrapper<T extends Bound, K extends T["state"]> = { value: K };
        export type Valid = Wrapper<Contract, "idle">["value"];
        export type Invalid = Wrapper<Contract, "extra">["value"];
        "#,
    )]);
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Valid"), "idle")["kind"],
        "shape_construct"
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Invalid"));
}

#[test]
fn closed_record_key_methods_project_receiver_calls_with_native_payloads() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Contract = { events: object };
        type Args<E extends object, K extends keyof E> = undefined extends E[K]
            ? [payload?: E[K]] : [payload: E[K]];
        export interface Signals<C extends Contract> {
            send<K extends Extract<keyof C["events"], string>>(
                event: K, ...args: Args<C["events"], K>
            ): boolean;
        }
        export type Ready = Signals<{ events: { finish: string; reset?: boolean } }>;
        "#,
    )]);
    let ready = module(&bindings, "fixture.sdk.Ready");
    let send = member(ready, "send_finish");
    assert_eq!(send["fixed_key"], "finish");
    assert_eq!(send["js_name"], "send");
    assert_eq!(send["parameters"][0]["type"], "std.js.String.JsString");
    assert_eq!(send["parameters"][0]["optional"], false);
    assert_eq!(send["return_type"], "Bool");
    let reset = member(ready, "send_reset");
    assert_eq!(reset["fixed_key"], "reset");
    assert_eq!(reset["parameters"][0]["type"], "Bool");
    assert_eq!(reset["parameters"][0]["optional"], true);
}

#[test]
fn private_optional_record_keys_preserve_inference_and_stay_private_at_runtime() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        declare const marker: unique symbol;
        export declare const publicMarker: unique symbol;

        type Tagged<T> = { readonly [marker]?: T; id: string; marker: boolean };
        type MarkerOnly = Omit<Tagged<number>, 'id' | 'marker'>;
        export type Config = Omit<Tagged<number>, 'id'>;
        type Resolve<T> = T extends { readonly [marker]?: infer V } ? V : string;
        type Visible = Extract<keyof Config, string>;

        export interface Reader {
            inherited(): Resolve<Config>;
            visible(): Config[Visible];
            hidden(): keyof MarkerOnly extends never ? number : boolean;
            checked(input: Config): void;
            unsupported(input: { readonly [publicMarker]?: number; value: string }): void;
        }
        "#,
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    assert_eq!(
        member(reader, "inherited")["return_type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(member(reader, "visible")["return_type"], "Bool");
    assert_eq!(member(reader, "hidden")["return_type"], "Bool");
    assert_eq!(
        member(reader, "checked")["parameters"][0]["type"],
        "fixture.sdk.Config"
    );
    assert!(reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| member["name"] != "unsupported"));
    let config = module(&bindings, "fixture.sdk.records.Config");
    assert_eq!(
        member(config, "construct")["js_names"],
        serde_json::json!(["marker"])
    );
    let alias = std::fs::read_to_string(options.output.join("fixture/sdk/Config.terl")).unwrap();
    assert!(alias.contains("fixture.sdk.records.Config"), "{alias}");
}

#[test]
fn method_queries_expand_checked_tuple_rest_arguments() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Input<T> = undefined extends T ? [input?: T] : [input: T];
        export interface Registry<Commands> {
            run<Key extends Extract<keyof Commands, string>>(
                key: Key,
                ...input: Input<Commands[Key]>
            ): Key extends 'save' ? string : boolean;
            repeat<T>(...values: T[]): T;
        }
        type Flag = boolean | undefined;
        type Commands = { save: string; clear: Flag };
        type ResetNames = { reset: boolean };
        export interface ResetRegistry {
            readonly id: string;
            run<Key extends Extract<keyof ResetNames, string>>(
                key: Key, ...input: Input<undefined>
            ): boolean;
        }
        declare const registry: Registry<Commands>;
        export type Save = typeof registry.run<'save'>;
        export type Clear = typeof registry.run<'clear'>;
        declare const resetRegistry: ResetRegistry;
        export type Reset = typeof resetRegistry.run<'reset'>;
        export type Missing = typeof registry.run<'missing'>;
        export type Repeat = typeof registry.repeat<string>;
        "#,
    )]);
    for (name, optional, input_type, result) in [
        (
            "Save",
            false,
            "std.js.String.JsString",
            "std.js.String.JsString",
        ),
        ("Clear", true, "Bool", "Bool"),
        ("Reset", true, "std.js.Undefined", "Bool"),
    ] {
        let query = member(module(&bindings, &format!("fixture.sdk.{name}")), "invoke");
        assert_eq!(query["js_name"], "run");
        assert_eq!(query["arity"], 3);
        assert_eq!(query["return_type"], result);
        let params = query["parameters"].as_array().unwrap();
        assert_eq!(params[0]["type"], format!("fixture.sdk.literals.{name}Key"));
        assert_eq!(params[1]["optional"], optional);
        assert_eq!(params[1]["type"], input_type);
    }
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Missing"
            && entry["module"] != "fixture.sdk.Repeat"));
}

#[test]
fn exact_records_and_tuples_construct_literal_shapes_with_checked_inputs() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Tree = readonly [{name: 'root'; children: readonly [
           { name: 'child'; active: true; priority: 10; score: () => Promise<number> }
         ]}];
         type Empty = object & Partial<Record<never, never>>;
         export interface ShapeReader { empty(): keyof Empty extends never ? boolean : number; }",
    )]);
    let tree = module(&bindings, "fixture.sdk.Tree");
    let constructor = member(tree, "construct");
    assert_eq!(constructor["kind"], "shape_construct");
    assert_eq!(constructor["arity"], 1);
    assert_eq!(
        constructor["parameters"][0]["type"],
        "() -> std.js.Promise[std.js.Number.JsNumber]"
    );
    let fields = &constructor["shape"]["value"][0]["value"];
    assert_eq!(
        fields[0],
        serde_json::json!(["name", {"kind":"literal", "value":"root"}])
    );
    let child = &fields[1][1]["value"][0]["value"];
    assert_eq!(
        child[1],
        serde_json::json!(["active", {"kind":"literal", "value":true}])
    );
    assert_eq!(
        child[2],
        serde_json::json!(["priority", {"kind":"literal", "value":10}])
    );
    assert_eq!(
        child[3],
        serde_json::json!(["score", {"kind":"argument", "value":0}])
    );
    let source =
        std::fs::read_to_string(options.output.join(tree["source"].as_str().unwrap())).unwrap();
    assert!(source.contains("pub opaque type Tree."), "{source}");
    assert_eq!(
        member(module(&bindings, "fixture.sdk.ShapeReader"), "empty")["return_type"],
        "Bool"
    );
}

#[test]
fn method_queries_prove_explicit_arguments_and_keep_the_declared_result() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Store, Result } from './store';
             declare const store: Store<boolean>;
             type Good = { id: 'item' };
             export type Put = typeof store.put<Good>;
             export type RequiresContext = typeof store.requiresContext<number>;
             type ExtractResult<T> = T extends Result<infer Content> ? Content : never;
             export type Value = ExtractResult<ReturnType<Put>>;
             export interface Reader {
               own(): Value['context'];
               id(): Value['id'] extends 'item' ? boolean : number;
               defaulted(): ReturnType<typeof store.defaulted<number>>;
               invalid(): ReturnType<typeof store.put<{ id: number }>>;
               overload(): ReturnType<typeof store.overloaded<Good>>;
               missing(): ReturnType<typeof external.put<Good>>;
             }",
        ),
        (
            "store.d.ts",
            "interface Entry { id: string; }
             export interface Result<T> { read(): T; }
             type Copy<T> = { [K in keyof T]: T[K] };
             export interface Store<Context> {
               put<const T extends Entry>(entry: T): Result<Copy<{ id: T['id']; context: Context }>>;
               defaulted<T, U = T>(item: T): U;
               requiresContext<T>(this: { count: number }, item: T): T;
               overloaded<T extends Entry>(entry: T): number;
               overloaded<T extends string>(entry: T): boolean;
             }",
        ),
    ]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    assert_eq!(member(reader, "own")["return_type"], "Bool");
    assert_eq!(member(reader, "id")["return_type"], "Bool");
    assert_eq!(
        member(reader, "defaulted")["return_type"],
        "std.js.Number.JsNumber"
    );
    let members = reader["members"].as_array().unwrap();
    for name in ["invalid", "overload", "missing"] {
        assert!(members.iter().all(|entry| entry["name"] != name));
    }
    let put = member(module(&bindings, "fixture.sdk.Put"), "invoke");
    assert_eq!(put["kind"], "method");
    assert_eq!(put["js_name"], "put");
    assert_eq!(put["arity"], 2);
    assert!(put["receiver_type"]
        .as_str()
        .unwrap()
        .ends_with(".Store[Bool]"));
    assert_eq!(put["parameters"][0]["type"], "fixture.sdk.Good");
    assert!(put["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".Result[fixture.sdk.Value]"));
    assert!(module(&bindings, "fixture.sdk.Value")["members"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|output| output["module"] != "fixture.sdk.RequiresContext"));
}

#[test]
fn literal_method_overloads_keep_computed_returns_and_omission() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Fields { previous: string; current: number; }
         export interface Reader<T extends Fields> {
             select(key?: 'current'): T['current'];
             select(key: 'previous'): T['previous'];
             select(key: string): unknown;
         }
         export type PublicReader<T extends Fields> = Reader<T>;",
    )]);
    let programs = bindings["typescript_literal_method_programs"]
        .as_object()
        .unwrap();
    assert_eq!(programs.len(), 2);
    for owner in ["fixture.sdk.Reader", "fixture.sdk.PublicReader"] {
        let output = module(&bindings, owner);
        let current = member(output, "select_current");
        assert_eq!(current["fixed_key"], "current");
        let previous = member(output, "select_previous");
        assert_eq!(previous["fixed_key"], "previous");
        assert_ne!(current["return_type"], previous["return_type"]);
        let omitted = member(output, "select_without_key");
        assert_eq!(omitted["receiver_alias_of"], "select");
        assert!(omitted["fixed_key"].is_null());
        assert_eq!(omitted["return_type"], current["return_type"]);
        assert_eq!(member(output, "select")["return_type"], "std.js.Unknown");
    }
}

#[test]
fn literal_aliases_infer_method_applications_from_the_declaration_graph() {
    use crate::commands::bind::ts_dom_module_mapping::record_shapes;
    use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField, TsTypeRef};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Named { name: string; }
         export interface Result<T> { value: T; }
         type Fields<T> = { [K in keyof T]: boolean };
         export interface Factory {
             create<const T extends Named>(value: T): Result<Fields<T>>;
         }
         export type Valid = { name: 'valid'; priority: 1 };
         export type Invalid = { name: 3 };",
    )]);
    let method = member(module(&bindings, "fixture.sdk.Factory"), "create");
    assert_eq!(method["type_application"], "fixture.sdk.Factory.create");
    let encoded = &bindings["typescript_method_programs"]["fixture.sdk.Factory.create"];
    assert_eq!(encoded["const_input"], true);
    let program: super::super::ts_parser_adapter::MethodProgram =
        serde_json::from_value(encoded.clone()).unwrap();
    let receiver = TsTypeRef::Named("fixture.sdk.Factory".into());
    let field = |name: &str, kind| TsRecordField {
        name: name.into(),
        private_symbol: false,
        optional: false,
        readonly: false,
        ty: TsTypeRef::Primitive(kind),
    };
    let actual = TsTypeRef::Record(vec![
        field("name", TsPrimitiveType::String),
        field("priority", TsPrimitiveType::Number),
    ]);
    let replayed = program.clone().evaluate(receiver.clone(), actual).unwrap();
    assert!(matches!(
        record_shapes::value(&replayed),
        Some(crate::support::js_binding_registry::TypeScriptValueShape::Application {
            constructor, arguments,
        }) if constructor == "fixture.sdk.Result" && arguments.len() == 1
    ));
    assert!(program
        .evaluate(receiver, TsTypeRef::Primitive(TsPrimitiveType::Boolean))
        .is_none());
    let [entry] = bindings["method_applications"]
        .as_array()
        .unwrap()
        .as_slice()
    else {
        panic!(
            "unexpected method applications: {}",
            bindings["method_applications"]
        );
    };
    assert_eq!(entry["receiver"], "fixture.sdk.Factory");
    assert_eq!(entry["input"], "fixture.sdk.Valid");
    let result = entry["output"].as_str().unwrap();
    let computed = result
        .strip_prefix("fixture.sdk.Result[")
        .and_then(|value| value.strip_suffix(']'))
        .unwrap();
    assert!(computed.starts_with("fixture.sdk.ComputedType"));
    assert!(module(&bindings, computed)["typescript_type"].is_null());
}

#[test]
fn method_applications_preserve_a_widened_index_across_object_intersection() {
    use crate::commands::bind::ts_dom_module_mapping::record_shapes;
    use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField, TsTypeRef};
    use crate::support::js_binding_registry::TypeScriptValueShape;

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Named = { name: string };
        type Lookup<T extends Named> = { [Key in T["name"]]: boolean } & object;
        type StringLookup<T extends Named> = {
            [Key in Extract<keyof Lookup<T>, string>]: Lookup<T>[Key];
        };
        export interface Result<T> { value: T; }
        export interface Factory {
            create<const T extends Named>(value: T): Result<StringLookup<T>>;
        }
        "#,
    )]);
    let program: super::super::ts_parser_adapter::MethodProgram = serde_json::from_value(
        bindings["typescript_method_programs"]["fixture.sdk.Factory.create"].clone(),
    )
    .unwrap();
    let input = TsTypeRef::Record(vec![TsRecordField {
        name: "name".into(),
        private_symbol: false,
        optional: false,
        readonly: false,
        ty: TsTypeRef::Primitive(TsPrimitiveType::String),
    }]);
    let result = program.evaluate(TsTypeRef::Named("fixture.sdk.Factory".into()), input);
    assert_eq!(
        result.as_ref().and_then(record_shapes::value),
        Some(TypeScriptValueShape::Type(
            "fixture.sdk.Result[std.js.Record[Bool]]".into(),
        )),
        "{result:?}",
    );
}

#[test]
fn method_applications_project_shared_string_keys_from_open_records() {
    use crate::commands::bind::ts_dom_module_mapping::record_shapes;
    use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField, TsTypeRef};
    use crate::support::js_binding_registry::TypeScriptValueShape;

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Named = { name: string };
        type Names<T extends Named> = { [Key in T["name"]]: boolean };
        type Other = Record<string, number>;
        type Shared<T> = Extract<keyof T & keyof Other, string>;
        type WithoutDot<T extends string> = T extends `${infer Prefix}.${string}` ? never : T;
        type Visible<T> = { [Key in WithoutDot<Shared<T>>]: boolean };
        export interface Result<T> { value: T; }
        export interface Factory {
            create<const T extends Named>(value: T): Result<Visible<Names<T>>>;
        }
        "#,
    )]);
    let program: super::super::ts_parser_adapter::MethodProgram = serde_json::from_value(
        bindings["typescript_method_programs"]["fixture.sdk.Factory.create"].clone(),
    )
    .unwrap();
    let evaluate = |ty| {
        program.clone().evaluate(
            TsTypeRef::Named("fixture.sdk.Factory".into()),
            TsTypeRef::Record(vec![TsRecordField {
                name: "name".into(),
                private_symbol: false,
                optional: false,
                readonly: false,
                ty,
            }]),
        )
    };
    let open = evaluate(TsTypeRef::Primitive(TsPrimitiveType::String));
    assert_eq!(
        open.as_ref().and_then(record_shapes::value),
        Some(TypeScriptValueShape::Type(
            "fixture.sdk.Result[std.js.Record[Bool]]".into(),
        )),
        "{open:?}",
    );
    for (name, expected) in [("visible", vec!["visible"]), ("prefix.hidden", vec![])] {
        let result = evaluate(TsTypeRef::StringLiteral(name.into()));
        let Some(TsTypeRef::Generic { args, .. }) = result else {
            panic!("expected a result for {name}: {result:?}");
        };
        let names = args[0]
            .record_fields()
            .unwrap()
            .iter()
            .map(|field| field.string_name().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, expected);
    }
}

#[test]
fn record_argument_programs_validate_inferred_properties() {
    use super::super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TypeProgram};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Checked<Model extends object, Fields extends Record<string, string>> = {
            [K in keyof Fields]: K extends keyof Model ? Fields[K] : never;
        };
        export interface Registry {
            register<const Model extends object, const Fields extends Record<string, string>>(
                name: string,
                options: { model: Model; fields?: Fields & Checked<Model, Fields> } & { render: string },
            ): this;
        }
        "#,
    )]);
    let binding = module(&bindings, "fixture.sdk.Registry");
    let register = member(binding, "register");
    assert_eq!(
        register["type_parameters"],
        serde_json::json!(["TArgument"])
    );
    let check = module(&bindings, "fixture.sdk.Registry.CheckRegister");
    assert_eq!(check["typescript_type_program"]["const_argument"], true);
    let program: TypeProgram =
        serde_json::from_value(check["typescript_type_program"].clone()).unwrap();
    for (fields, expected) in [
        ("fields: { label: '@title' }", true),
        ("fields: { unknown: '@title' }", false),
        ("", true),
    ] {
        let text = format!(
            "export type Options = {{ model: {{ label: string }}; render: string; {fields} }}"
        );
        let parsed = parse_ts_declaration_file(&text).unwrap();
        let TsDeclaration::TypeAlias(alias) = &parsed.declarations[0] else {
            panic!("expected an argument type");
        };
        assert_eq!(
            program
                .clone()
                .proves_argument("TArgument", alias.ty.clone(), vec![alias.ty.clone()]),
            Some(expected),
            "{fields}",
        );
    }
}

#[test]
fn record_argument_programs_follow_aliased_fields_with_mixed_const_inference() {
    use super::super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TypeProgram};
    use super::super::ts_type_mapping::{TsPrimitiveType, TsTupleElement, TsTypeRef};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type DataField<D extends object> = keyof D extends never ? { data?: D } : { data: D };
        type Envelope<D> = { item: D };
        type Config<D extends object, S extends object> =
            Omit<{ reserved: string } & DataField<Envelope<D>["item"]>, "reserved"> &
            { states: S; initial: Extract<keyof S, string> };
        type Factory<F> = F | [...string[], F];
        export interface Registry {
            install<D extends object = Record<never, never>, const S extends object = object>(
                name: string, options: Config<D, S> | Factory<() => Config<D, S>>,
            ): this;
        }
        "#,
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    assert_eq!(
        member(registry, "install_overload_2")["type_parameters"],
        serde_json::json!(["TArgument"]),
    );
    let check = &module(&bindings, "fixture.sdk.Registry.CheckInstall")["typescript_type_program"];
    assert_eq!(check["const_argument"], true);
    assert_eq!(
        check["widened_argument_fields"],
        serde_json::json!(["data"])
    );
    let program: TypeProgram = serde_json::from_value(check.clone()).unwrap();
    let factory =
        &module(&bindings, "fixture.sdk.Registry.CheckFactoryInstall")["typescript_type_program"];
    let factory: TypeProgram = serde_json::from_value(factory.clone()).unwrap();
    for (data, initial, expected) in [
        ("data: { label: string };", "idle", true),
        ("", "idle", true),
        ("data: { label: string };", "missing", false),
    ] {
        let text = format!(
            "export type Options = {{ {data} states: {{ idle: {{}} }}; initial: '{initial}' }}"
        );
        let parsed = parse_ts_declaration_file(&text).unwrap();
        let TsDeclaration::TypeAlias(alias) = &parsed.declarations[0] else {
            panic!("expected an argument type");
        };
        assert_eq!(
            program
                .clone()
                .proves_argument("TArgument", alias.ty.clone(), vec![alias.ty.clone()]),
            Some(expected),
            "{text}",
        );
        let result = TsTypeRef::Callback {
            params: Vec::new(),
            return_type: Box::new(alias.ty.clone()),
        };
        assert_eq!(
            factory
                .clone()
                .proves_argument("TArgument", result.clone(), vec![result.clone()]),
            Some(expected),
            "{text}",
        );
        let packed = TsTypeRef::Tuple(vec![
            TsTupleElement {
                label: None,
                ty: TsTypeRef::Array(Box::new(TsTypeRef::Primitive(TsPrimitiveType::String))),
                optional: false,
                rest: true,
            },
            TsTupleElement {
                label: None,
                ty: result,
                optional: false,
                rest: false,
            },
        ]);
        assert_eq!(
            factory
                .clone()
                .proves_argument("TArgument", packed.clone(), vec![packed]),
            Some(expected),
            "{text}",
        );
    }
}

#[test]
fn callable_record_overloads_project_their_distinct_inferred_results() {
    use super::super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TypeProgram};
    use super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Config<S extends object> = { states: S; initial: Extract<keyof S, string> };
        type Result<State, Data> = { state: State; data: Data };
        export interface Builder {
            <D extends object, const S extends object>(
                input: Config<S> & { data: D },
            ): Result<Extract<keyof S, string>, D>;
            <const S extends object>(
                input: Config<S> & { data?: undefined },
            ): Result<Extract<keyof S, string>, Record<never, never>>;
        }
        "#,
    )]);
    let owner = "fixture.sdk.Builder";
    let builder = module(&bindings, owner);
    for (index, (data, other_data)) in [
        ("data: { label: string };", ""),
        ("", "data: { label: string };"),
    ]
    .into_iter()
    .enumerate()
    {
        let check = format!("{owner}.CheckCallSignature{}", index + 1);
        let binding = if index == 0 {
            "call"
        } else {
            "call_overload_2"
        };
        let operation = member(builder, binding);
        assert!(operation["return_type"]
            .as_str()
            .unwrap()
            .contains(&format!("std.js.TypeScript.Evaluate[Atom[\"{check}\"]")));
        if index > 0 {
            assert_eq!(operation["receiver_overload_of"], "call");
        }
        let program: TypeProgram =
            serde_json::from_value(module(&bindings, &check)["typescript_type_program"].clone())
                .unwrap();
        let input = |data, initial| {
            let text = format!(
                "export type Input = {{ {data} states: {{ idle: {{}} }}; initial: '{initial}' }}"
            );
            let parsed = parse_ts_declaration_file(&text).unwrap();
            let TsDeclaration::TypeAlias(alias) = &parsed.declarations[0] else {
                panic!("expected an argument type");
            };
            alias.ty.clone()
        };
        for (argument, expected) in [
            (input(data, "idle"), true),
            (input(other_data, "idle"), false),
            (input(data, "unknown"), false),
        ] {
            assert_eq!(
                program
                    .clone()
                    .proves_argument("TArgument", argument.clone(), vec![argument]),
                Some(expected),
            );
        }
        let result = program.evaluate(vec![input(data, "idle")]).unwrap();
        let fields = result.record_fields().unwrap();
        assert_eq!(
            fields
                .iter()
                .find(|field| field.name == "state")
                .unwrap()
                .ty,
            TsTypeRef::StringLiteral("idle".into())
        );
        let data = &fields.iter().find(|field| field.name == "data").unwrap().ty;
        let data_fields = data.record_fields().unwrap();
        if index == 0 {
            assert_eq!(data_fields.len(), 1);
            assert_eq!(data_fields[0].name, "label");
            assert_eq!(
                data_fields[0].ty,
                TsTypeRef::Primitive(TsPrimitiveType::String)
            );
        } else {
            assert!(data_fields.is_empty());
        }
    }
}

#[test]
fn callable_const_record_bounds_flow_into_inferred_results() {
    use super::super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TypeProgram};
    use super::super::ts_type_mapping::TsTypeRef;

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Definition = { label: string };
        type LabelOf<T> = T extends { label: infer Label }
            ? Label extends readonly (infer Item)[] ? Item : Label
            : never;
        export interface Builder {
            <const Input extends Definition>(input: Input): { value: LabelOf<Input> };
        }
        "#,
    )]);
    let builder = module(&bindings, "fixture.sdk.Builder");
    assert!(member(builder, "call")["return_type"]
        .as_str()
        .unwrap()
        .contains("std.js.TypeScript.Evaluate[Atom[\"fixture.sdk.Builder.CheckCallSignature1\"]"));
    let check =
        &module(&bindings, "fixture.sdk.Builder.CheckCallSignature1")["typescript_type_program"];
    assert_eq!(check["const_argument"], true);
    assert_eq!(check["runtime_result"], true);
    let program: TypeProgram = serde_json::from_value(check.clone()).unwrap();
    let argument = |text: &str| {
        let parsed = parse_ts_declaration_file(text).unwrap();
        let TsDeclaration::TypeAlias(alias) = &parsed.declarations[0] else {
            panic!("expected an argument type");
        };
        alias.ty.clone()
    };
    let input = argument("export type Input = { label: 'ready' }");
    assert_eq!(
        program
            .clone()
            .proves_argument("TArgument", input.clone(), vec![input.clone()]),
        Some(true),
    );
    let invalid = argument("export type Input = { label: false }");
    assert_eq!(
        program
            .clone()
            .proves_argument("TArgument", invalid.clone(), vec![invalid]),
        Some(false),
    );
    let result = program.evaluate(vec![input]).unwrap();
    let fields = result.record_fields().unwrap();
    assert_eq!(fields[0].name, "value");
    assert_eq!(fields[0].ty, TsTypeRef::StringLiteral("ready".into()));
}

#[test]
fn receiver_argument_programs_select_the_declared_conditional_branch() {
    use super::super::ts_parser_adapter::TypeProgram;
    use super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Entry { getId(): number; }
        type Input = string | Entry;
        export interface Catalog<T> {
            open(entry: T extends string ? Input : Exclude<Input, string>, label?: string): string;
            dependent(entry: T extends string ? T : number): string;
        }
        "#,
    )]);
    let catalog = module(&bindings, "fixture.sdk.Catalog");
    let open = member(catalog, "open");
    assert_eq!(open["type_parameters"], serde_json::json!(["TArgument"]));
    let check = module(&bindings, "fixture.sdk.Catalog.CheckOpen");
    let program: TypeProgram =
        serde_json::from_value(check["typescript_type_program"].clone()).unwrap();
    let string = TsTypeRef::Primitive(TsPrimitiveType::String);
    let number = TsTypeRef::Primitive(TsPrimitiveType::Number);
    let entry = TsTypeRef::Named("fixture.sdk.Entry".into());
    for (receiver, argument, expected) in [
        (&string, &string, true),
        (&string, &number, false),
        (&string, &entry, true),
        (&number, &entry, true),
        (&number, &string, false),
    ] {
        assert_eq!(
            program.clone().proves_argument(
                "TArgument",
                argument.clone(),
                vec![receiver.clone(), argument.clone()],
            ),
            Some(expected),
        );
    }
    assert_eq!(
        program
            .clone()
            .proves_argument_for_open_receiver("TArgument", entry, 2),
        Some(true),
    );
    assert_eq!(
        program.proves_argument_for_open_receiver("TArgument", string, 2),
        Some(false),
    );
    let dependent = module(&bindings, "fixture.sdk.Catalog.CheckDependent");
    let dependent: TypeProgram =
        serde_json::from_value(dependent["typescript_type_program"].clone()).unwrap();
    assert_eq!(
        dependent.proves_argument_for_open_receiver("TArgument", number, 2),
        None,
    );
}

#[test]
fn same_arity_receiver_overloads_keep_their_source_method_name() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Formatter {
            format(value: string): number;
            format(value: number): string;
            format(value: boolean, verbose: boolean): string;
        }
        "#,
    )]);
    let formatter = module(&bindings, "fixture.sdk.Formatter");
    let overload = member(formatter, "format_overload_2");
    assert_eq!(overload["receiver_overload_of"], "format");
    assert_eq!(overload["parameters"][0]["type"], "std.js.Number.JsNumber");
    assert!(member(formatter, "format_overload_3")["receiver_overload_of"].is_null());
}

#[test]
fn method_applications_preserve_explicit_type_arguments_on_overloads() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Result<T> { value: T; }
         export interface Factory {
             create(name: string): number;
             create<T extends Record<string, number>>(name: string, flag?: boolean): Result<T>;
         }
         type Fields<T> = { [K in keyof T]: T[K] };
         export type Valid = Fields<{ value: number }>;
         export type Invalid = Fields<{ value: string }>;",
    )]);
    let factory = module(&bindings, "fixture.sdk.Factory");
    assert_eq!(
        member(factory, "create")["return_type"],
        "std.js.Number.JsNumber"
    );
    let typed = member(factory, "create_overload_2");
    assert_eq!(typed["application_argument"], "type");
    assert_eq!(typed["parameters"][1]["optional"], true);
    assert_eq!(typed["return_type"], "fixture.sdk.Result[T]");
    let [entry] = bindings["method_applications"]
        .as_array()
        .unwrap()
        .as_slice()
    else {
        panic!(
            "unexpected method applications: {}",
            bindings["method_applications"]
        );
    };
    assert_eq!(entry["operation"], "fixture.sdk.Factory.create");
    assert_eq!(entry["input"], "fixture.sdk.Valid");
    assert_eq!(entry["output"], "fixture.sdk.Result[fixture.sdk.Valid]");
    module(&bindings, "fixture.sdk.Valid");
}

#[test]
fn annotated_callbacks_infer_results_and_check_homogeneous_rest_domains() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Resolved<T> = T extends readonly [...unknown[], infer Callback]
             ? Callback extends (...args: never[]) => infer Output ? Awaited<Output> : unknown
             : unknown;
         type FromHost<T> = T extends (...args: unknown[]) => unknown ? boolean : number;
         export interface Reader {
             annotated(): Resolved<['label', (value: unknown) => Promise<number>]>;
             noFactory(): Resolved<readonly ['label', 'other']>;
             compatible(): FromHost<(value: unknown) => Promise<number>>;
             narrow(): FromHost<(value: string) => Promise<number>>;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    assert_eq!(
        member(reader, "annotated")["return_type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(
        member(reader, "no_factory")["return_type"],
        "std.js.Unknown"
    );
    assert_eq!(member(reader, "compatible")["return_type"], "Bool");
    assert_eq!(
        member(reader, "narrow")["return_type"],
        "std.js.Number.JsNumber"
    );
}

#[test]
fn method_queries_select_a_unique_type_arity_and_keep_optional_arguments() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Result<T> { read(): T; }
         interface Factory {
             create(name: string): number;
             create<T>(name: string, defaults?: T): Result<T>;
             match<T>(value: T): T;
             match<T>(left: T, right: T): T;
         }
         declare const factory: Factory;
         export type Create = typeof factory.create<boolean>;
         export type Ambiguous = typeof factory.match<boolean>;
         type Bounded<S extends { key: string }> = Omit<Factory, 'create'> & {
             create<T>(value: T): Result<S>;
         };
         declare const sound: Bounded<{ key: string }>;
         export type ValidReceiver = typeof sound.create<boolean>;
         declare const bounded: Bounded<number>;
         export type InvalidReceiver = typeof bounded.create<boolean>;",
    )]);
    let create = member(module(&bindings, "fixture.sdk.Create"), "invoke");
    assert_eq!(create["js_name"], "create");
    assert_eq!(create["arity"], 3);
    assert_eq!(create["parameters"][1]["type"], "Bool");
    assert_eq!(create["parameters"][1]["optional"], true);
    assert_eq!(create["return_type"], "fixture.sdk.Result[Bool]");
    member(module(&bindings, "fixture.sdk.ValidReceiver"), "invoke");
    for name in ["fixture.sdk.Ambiguous", "fixture.sdk.InvalidReceiver"] {
        assert!(bindings["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["source"] == name));
    }
}

#[test]
fn call_signature_queries_bind_unique_checked_overloads() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Result<T> { readonly value: T; }
         interface Factory {
             <T extends { label: string }>(input: T, enabled?: boolean): Result<T>;
             <T, Mode>(input: T, mode: Mode): Result<T>;
             call_signature<T>(input: T): number;
         }
         declare const factory: Factory;
         type Input = { label: string };
         export type Create = typeof factory<Input>;
         export type ResultOfCreate = ReturnType<Create>;
         type Match<T> = T extends (input: Input, enabled: infer Flag) => unknown ? Flag : never;
         export type OptionOfCreate = Match<Create>;
         type WrongInput<T> = T extends (input: { label: boolean }, enabled: infer Flag) => unknown ? Flag : 'rejected';
         export type Wrong = WrongInput<Create>;
         export type NamedMethod = typeof factory.call_signature<Input>;
         export type Invalid = typeof factory<{ label: boolean }>;
         interface Ambiguous {
             <T>(input: T): T;
             <T>(left: T, right: T): T;
         }
         declare const ambiguous: Ambiguous;
         export type AmbiguousCall = typeof ambiguous<string>;",
    )]);
    let create = member(module(&bindings, "fixture.sdk.Create"), "invoke");
    assert_eq!(create["kind"], "call");
    assert_eq!(create["arity"], 3);
    assert_eq!(create["parameters"][1]["type"], "Bool");
    assert_eq!(create["parameters"][1]["optional"], true);
    assert_eq!(
        create["return_type"],
        "fixture.sdk.Result[fixture.sdk.Input]"
    );
    let named = member(module(&bindings, "fixture.sdk.NamedMethod"), "invoke");
    assert_eq!(named["kind"], "method");
    assert_eq!(named["js_name"], "call_signature");
    assert_eq!(
        member(module(&bindings, "fixture.sdk.ResultOfCreate"), "value")["return_type"],
        "fixture.sdk.Input"
    );
    module(&bindings, "fixture.sdk.OptionOfCreate");
    member(module(&bindings, "fixture.sdk.Wrong"), "rejected");
    for name in ["fixture.sdk.Invalid", "fixture.sdk.AmbiguousCall"] {
        assert!(bindings["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["source"] == name));
    }
}

#[test]
fn type_queries_construct_dependent_records_with_defaulted_bounds() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface Transition<Key = string> { next?: Key }
        type Names<S> = Extract<keyof S, string>;
        type Closed<S extends Record<string, Transition>> = {
            states: S & { [K in keyof S]: { next?: Names<S> } };
            initial: Names<S>;
            option?: boolean;
        };
        export type State = "idle" | "done";
        export type States = { idle: { next: "done" }; done: {} };
        export type InvalidStates = { idle: { next: "missing" }; done: {} };
        interface Registry {
            add<S extends Record<string, Transition>>(name: string, input: Closed<S> | (() => Closed<S>)): void;
        }
        interface Builder {
            <S extends Record<string, Transition>>(input: { label: string } & Closed<S>): void;
        }
        declare const registry: Registry;
        declare const builder: Builder;
        export type Register = typeof registry.add<States>;
        export type Build = typeof builder<States>;
        export type InvalidRegister = typeof registry.add<InvalidStates>;
        export type InvalidBuild = typeof builder<InvalidStates>;
        "#,
    )]);
    let register = member(module(&bindings, "fixture.sdk.Register"), "invoke");
    assert_eq!(register["js_name"], "add");
    assert_eq!(
        register["parameters"][1]["type"],
        "(() -> fixture.sdk.Closed[fixture.sdk.States]) | fixture.sdk.Closed[fixture.sdk.States]"
    );
    let build = member(module(&bindings, "fixture.sdk.Build"), "invoke");
    assert_eq!(build["kind"], "call");
    assert_eq!(build["parameters"][0]["type"], "fixture.sdk.BuildInput");
    assert_eq!(build["partial"], true);
    for (owner, offset) in [("RegisterInput", 0), ("BuildInput", 1)] {
        let constructor = member(
            module(&bindings, &format!("fixture.sdk.{owner}")),
            "construct",
        );
        assert_eq!(constructor["partial"], true);
        assert_eq!(constructor["js_names"][offset], "states");
        assert_eq!(
            constructor["parameters"][offset]["type"],
            "fixture.sdk.States"
        );
        assert_eq!(
            constructor["parameters"][offset + 1]["type"],
            "fixture.sdk.State"
        );
        assert_eq!(constructor["parameters"][offset + 1]["optional"], false);
        assert_eq!(constructor["parameters"][offset + 2]["optional"], true);
    }
    for name in [
        "fixture.sdk.InvalidRegisterInput",
        "fixture.sdk.InvalidBuildInput",
    ] {
        assert!(!bindings["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["module"] == name));
    }
}

#[test]
fn string_record_queries_preserve_dynamic_keys_and_payload_types() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Item<T> = T extends Record<string, infer Value> ? Value : never;
        type Event<E> = Extract<keyof E, string>;
        type Payload<E, K extends Event<E>> = undefined extends E[K] ? [value?: E[K]] : [value: E[K]];
        interface Receiver<E extends object> {
            send<K extends Event<E>>(event: K, ...payload: Payload<E, K>): Item<E>;
        }
        export type Required = Receiver<Record<string, boolean>>;
        export type Optional = Receiver<Record<string, boolean | undefined>>;
        export interface Collection {
            read(): Item<Record<string, number>>;
        }
        "#,
    )]);
    for (name, optional, result) in [
        ("Required", false, "Bool"),
        ("Optional", true, "std.core.Option[Bool]"),
    ] {
        let send = member(module(&bindings, &format!("fixture.sdk.{name}")), "send");
        assert_eq!(send["js_name"], "send");
        assert!(send.get("fixed_key").is_none());
        assert_eq!(send["parameters"][0]["type"], "std.js.String.JsString");
        assert_eq!(send["parameters"][1]["type"], "Bool");
        assert_eq!(send["parameters"][1]["optional"], optional);
        assert_eq!(send["return_type"], result);
    }
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Collection"), "read")["return_type"],
        "std.js.Number.JsNumber"
    );
}

#[test]
fn inferred_optional_objects_keep_exact_keys_and_string_indexes() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Keys<S> = S extends { on?: infer On } ? Extract<keyof On, string> : never;
         type AllKeys<States> = { [K in keyof States]: Keys<States[K]> }[keyof States];
         type States = { idle: { on: { finish: boolean } }; done: {} };
         type Index = Partial<Record<string, { label: string }>>;
         export type Events = AllKeys<States>;
         export type Empty = Keys<States['done']> extends never ? 'yes' : 'no';
         export type Open = string extends Keys<{ on: Index }> ? 'yes' : 'no';
         export type Optional = undefined extends Index['name'] ? 'yes' : 'no';
         export interface Value {
             read(): NonNullable<Index['name']>['label'];
         }",
    )]);
    member(module(&bindings, "fixture.sdk.Events"), "finish");
    for name in ["Empty", "Open", "Optional"] {
        member(module(&bindings, &format!("fixture.sdk.{name}")), "yes");
    }
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Value"), "read")["return_type"],
        "std.js.String.JsString"
    );
}

#[test]
fn method_queries_filter_concrete_keys_and_validate_their_contract() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Shared<A, B> = Extract<keyof A & keyof B, string>;
         type Conflicts<A, B> = {
             [K in Shared<A, B>]: A[K] extends B[K] ? never : K;
         }[Shared<A, B>];
         type Validate<A, B> = Exclude<keyof A, keyof B> extends never
             ? Conflicts<A, B> extends never ? A : never
             : never;
         interface Receiver<Spec> {
             register<T extends { name: string }>(value: T & Validate<T, Spec>): Receiver<Spec>;
         }
         type Spec = { name: string; enabled: boolean };
         declare const receiver: Receiver<Spec>;
         type Valid = { name: 'known'; enabled: true };
         type Extra = { name: 'known'; extra: true };
         type Mismatch = { name: 'known'; enabled: 'yes' };
         export type Accept = typeof receiver.register<Valid>;
         export type RejectExtra = typeof receiver.register<Extra>;
         export type RejectMismatch = typeof receiver.register<Mismatch>;
         type IndexValues<T> = {
             [K in keyof T]: T[K] extends never ? boolean : number;
         }[keyof T];
         export interface Checks {
             empty(): IndexValues<Record<string, never>>;
             populated(): IndexValues<Record<string, string>>;
             values(): Extract<'yes' | number, number>;
         }",
    )]);
    let invoke = member(module(&bindings, "fixture.sdk.Accept"), "invoke");
    assert_eq!(invoke["parameters"][0]["type"], "fixture.sdk.Valid");
    assert_eq!(
        invoke["return_type"],
        "fixture.sdk.Receiver[fixture.sdk.Spec]"
    );
    for name in ["fixture.sdk.RejectExtra", "fixture.sdk.RejectMismatch"] {
        assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
            entry["source"] == name && entry["reason"] == "ts_bindgen.uninhabited_method_parameter"
        }));
        assert!(module(&bindings, name)["members"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    let checks = module(&bindings, "fixture.sdk.Checks");
    assert_eq!(member(checks, "empty")["return_type"], "Bool");
    for name in ["populated", "values"] {
        assert_eq!(
            member(checks, name)["return_type"],
            "std.js.Number.JsNumber"
        );
    }
}

#[test]
fn literal_records_prove_inherited_recursive_interface_constraints() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Named<T> { name: T; }
         interface Node extends Named<string> {
           children?: readonly Node[];
           template?: (() => string) | string;
         }
         declare class PrivateNode {
           private marker: boolean;
           name: string;
         }
         type Valid = { name: 'root'; template: '<p/>'; children: readonly [{ name: 'nested' }] };
         type Invalid = { name: 'root'; children: readonly [{ name: 1 }] };
         type Recursive = { name: 'root'; children: readonly [Recursive] };
         type Register<T extends Node | readonly Node[]> = T extends readonly Node[] ? number : boolean;
         export interface Reader {
           valid(): Register<Valid>;
           forest(): Register<readonly [Valid, { name: 'other' }]>;
           wrong(): Invalid extends Node ? number : boolean;
           invalid(): Register<Invalid>;
           cyclic(): Register<Recursive>;
           nominal(): { name: string } extends PrivateNode ? number : boolean;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    assert_eq!(member(reader, "valid")["return_type"], "Bool");
    assert_eq!(
        member(reader, "forest")["return_type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(member(reader, "wrong")["return_type"], "Bool");
    let members = reader["members"].as_array().unwrap();
    for name in ["invalid", "cyclic", "nominal"] {
        assert!(members.iter().all(|member| member["name"] != name));
    }
}

#[test]
fn readonly_tuples_of_distinct_records_satisfy_array_constraints() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Entry = { name: string };
         type Names<T extends readonly Entry[]> =
           T extends readonly [infer First extends Entry, ...infer Rest extends readonly Entry[]]
             ? First['name'] | Names<Rest>
             : never;
         type Forest = readonly [{ name: 'root' }, { name: 'other'; url: string }];
         type PublicForest = Forest;
         export interface Reader {
             first(): 'root' extends Names<PublicForest> ? boolean : number;
             second(): 'other' extends Names<PublicForest> ? boolean : number;
             absent(): 'missing' extends Names<PublicForest> ? number : boolean;
             invalid(): readonly [{ name: 'root' }, { url: string }] extends readonly Entry[]
                 ? number : boolean;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for name in ["first", "second", "absent", "invalid"] {
        assert_eq!(member(reader, name)["return_type"], "Bool", "{name}");
    }
}

#[test]
fn readonly_unique_symbols_keep_primitive_brands_nominal() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Label, OtherLabel } from './brands';
          export type { Label as PublicLabel } from './brands';
          type Narrow<F> = F extends (value: unknown) => value is infer T ? T : never;
          export type FromPredicate = Narrow<(value: unknown) => value is Label>;
          export interface Reader {
              widened(): Label extends string ? boolean : number;
              unbranded(): string extends Label ? number : boolean;
              distinct(): OtherLabel extends Label ? number : boolean;
              selected(label: FromPredicate): boolean;
          }",
        ),
        (
            "brands.d.ts",
            "export type Label = string & { readonly marker: unique symbol };
          export type OtherLabel = string & { readonly marker: unique symbol };
          export type Count = { readonly marker: unique symbol } & number;
          export type Active = (boolean & { readonly marker: unique symbol });
          export type Structural = string & { readonly length: number };",
        ),
    ]);
    for (name, operation, result) in [
        ("Label", "as_string", "std.js.String.JsString"),
        ("OtherLabel", "as_string", "std.js.String.JsString"),
        ("Count", "as_number", "std.js.Number.JsNumber"),
        ("Active", "as_bool", "Bool"),
    ] {
        let plan = bindings["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| {
                entry["module"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!(".{name}"))
            })
            .unwrap();
        let projection = member(plan, operation);
        assert_eq!(projection["kind"], "identity");
        assert_eq!(projection["arity"], 1);
        assert_eq!(projection["return_type"], result);
        let source =
            std::fs::read_to_string(options.output.join(plan["source"].as_str().unwrap())).unwrap();
        assert!(
            source.contains(&format!("pub opaque type {name}.")),
            "{source}"
        );
        assert_eq!(plan["members"].as_array().unwrap().len(), 1);
    }
    let reader = module(&bindings, "fixture.sdk.Reader");
    for name in ["widened", "unbranded", "distinct"] {
        assert_eq!(member(reader, name)["return_type"], "Bool");
    }
    let selected = member(reader, "selected")["parameters"][0]["type"]
        .as_str()
        .unwrap();
    assert!(selected.ends_with(".Label"), "{selected}");
    assert_eq!(
        member(module(&bindings, "fixture.sdk.PublicLabel"), "as_string")["kind"],
        "identity"
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| !entry["module"].as_str().unwrap().ends_with(".Structural")));
}

#[test]
fn type_predicate_inference_checks_the_input_domain_and_subject_position() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Narrow<F> = F extends (value: unknown, ...args: never[]) => value is infer T ? T : number;
         type Second<F> = F extends (first: unknown, second: unknown) => first is infer T ? T : number;
         type Definition = { is(raw: unknown): raw is boolean };
         type Return<F> = F extends (...args: never[]) => infer T ? T : number;
         export interface Reader {
             arrow(): Narrow<(raw: unknown) => raw is string>;
             methodSyntax(): Narrow<Definition['is']>;
             wrongDomain(): Narrow<(raw: string) => raw is 'yes'>;
             wrongSubject(): Second<(left: unknown, right: unknown) => right is string>;
             booleanCallback(): Narrow<(raw: unknown) => boolean>;
             actualReturn(): Return<Definition['is']>;
             directPredicate(): (raw: unknown) => raw is string;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("arrow", "std.js.String.JsString"),
        ("method_syntax", "Bool"),
        ("wrong_domain", "std.js.Number.JsNumber"),
        ("wrong_subject", "std.js.Number.JsNumber"),
        ("boolean_callback", "std.js.Number.JsNumber"),
        ("actual_return", "Bool"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "Reader.directPredicate return"
            && entry["reason"] == "ts_bindgen.type_predicate_requires_binding"));
}

#[test]
fn callback_result_patterns_await_promises_and_check_tuple_prefixes() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "interface Decoder { (input: string): boolean; }
         type Result<T> = T extends (...args: never[]) => infer R ? Awaited<R> : string;
         type Last<T> = T extends readonly [...never[], infer R] ? Result<R> : boolean;
         type Constrained<T> = T extends ((...args: never[]) => infer R extends boolean) ? R : string;
         type Union = ((input: string) => Promise<number>) | (() => boolean);
         type AllResults = [Union] extends [(...args: never[]) => infer R] ? Awaited<R> : string;
         export interface Reader {
             direct(): Result<(input: string) => number>;
             interfaceDecoder(): Result<Decoder>;
             asyncValue(): Result<() => Promise<PromiseLike<boolean>>>;
             nullable(): Result<() => Promise<number> | undefined>;
             data(): Result<() => { enabled: boolean }>['enabled'];
             combined(): AllResults;
             onlyCallback(): Last<readonly [() => Promise<number>]>;
             withToken(): Last<readonly ['token', () => number]>;
             badBound(): Constrained<() => number>;
             nonCallable(): Result<{ data: boolean }>;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("direct", "std.js.Number.JsNumber"),
        ("interface_decoder", "Bool"),
        ("async_value", "Bool"),
        ("nullable", "std.core.Option[std.js.Number.JsNumber]"),
        ("data", "Bool"),
        ("combined", "Bool | std.js.Number.JsNumber"),
        ("only_callback", "std.js.Number.JsNumber"),
        ("with_token", "Bool"),
        ("bad_bound", "std.js.String.JsString"),
        ("non_callable", "std.js.String.JsString"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
}

#[test]
fn mapped_keys_evaluate_their_own_values_and_string_indexes_check_bounds() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type PickValue<K> = K extends 'left' ? boolean : number;
         type Shadow<K> = { [K in 'left' | 'right']: PickValue<K> };
         type Change<T> = { [K in Extract<keyof T, string>]: T[K] extends boolean ? number : string };
         type Changed = Change<{ year: boolean; name: string }>;
         type Nested<T extends Record<string, Record<string, unknown>>> = T['entry'];
         type OptionalCopy<T> = { [K in keyof T]: NonNullable<T[K]> };
         type Conflicting = Record<string, boolean> extends Record<string, number> ? string : boolean;
         type Cleared = Omit<{ first: string }, 'first'>;
         type Empty = 'first' extends keyof Cleared ? number : boolean;
         export interface Reader {
             left(): Shadow<string>['left'];
             right(): Shadow<string>['right'];
             year(): Changed['year'];
             name(): Changed['name'];
             nested(): Nested<{ entry: Record<string, never> }>['absent'];
             indexed(): Record<string, number>[keyof Record<string, number>];
             optional(): OptionalCopy<{ on?: boolean }>['on'];
             conflict(): Conflicting;
             empty(): Empty;
             base(): (Partial<object> & { id: number })['id'];
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("left", "Bool"),
        ("right", "std.js.Number.JsNumber"),
        ("year", "std.js.Number.JsNumber"),
        ("name", "std.js.String.JsString"),
        ("nested", "Never"),
        ("indexed", "std.js.Number.JsNumber"),
        ("optional", "std.core.Option[Bool]"),
        ("conflict", "Bool"),
        ("empty", "Bool"),
        ("base", "std.js.Number.JsNumber"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
}

#[test]
fn recursive_structural_types_reduce_smaller_inputs_and_merge_callback_candidates() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Deep<T> = T extends { child: infer Child } ? Deep<Child>
             : T extends { value: infer Value } ? Value : never;
         type Last<T> = T extends readonly [infer Head, infer Next, ...infer Tail]
             ? LastTail<T> : T extends readonly [infer Single] ? Single : never;
         type LastTail<T> = T extends readonly [infer Head, ...infer Tail] ? Last<Tail> : never;
         type Meet<T> = (T extends unknown ? (value: T) => void : never) extends
             (value: infer Value) => void ? Value : never;
         type Both = Meet<{ title: string } | { visible: boolean }>;
         type Always<T> = T extends unknown ? boolean : never;
         type Growing<T> = T extends { child: unknown } ? Growing<{ child: T }> : never;
         export interface Reader {
             deep(): Deep<{ child: { child: { value: boolean } } }>;
             last(): Last<readonly [string, number, boolean]>;
             left(): Both['title'];
             right(): Both['visible'];
             bottom(): Meet<never>;
             unchecked(): Meet<boolean>;
             growing(): Growing<{ child: string }>;
             unavailable(): Always<Missing>;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("deep", "Bool"),
        ("last", "Bool"),
        ("left", "std.js.String.JsString"),
        ("right", "Bool"),
        ("bottom", "std.js.Unknown"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
    assert!(reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| !matches!(
            member["name"].as_str(),
            Some("growing" | "unchecked" | "unavailable")
        )));
}

#[test]
fn conditional_patterns_infer_known_record_and_readonly_tuple_shapes() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Route = { name: string };
         type Entry<T> = T extends { readonly name: infer Name extends string }
             ? { [Key in Name]: { active: boolean } } : never;
         type First<T> = T extends readonly [infer Head extends Route, ...infer Rest extends readonly Route[]]
             ? Head : never;
         type Tail<T> = T extends readonly [infer Head, ...infer Rest] ? Rest : never;
         type Element<T> = T extends readonly (infer Item)[] ? Item : number;
         type Optional<T> = T extends { value?: infer Value } ? Value : string;
         type Requires<T> = T extends { value: infer Value } ? Value : string;
         type Mutable<T> = T extends [infer Head] ? Head : boolean;
         type Wrap<T> = T extends infer Value ? Value : never;
         type Routes = readonly [{name: 'root'}, {name: 'child'}];
         export interface Reader {
             root(): Entry<First<Routes>>['root']['active'];
             child(): Entry<First<Tail<Routes>>>['child']['active'];
             element(): Element<readonly boolean[]>;
             empty(): Element<readonly []>;
             optional(): Optional<{ value?: boolean | undefined }>;
             weak(): Optional<{ unrelated: number }>;
             missingRequired(): Requires<{ value?: boolean }>;
             immutable(): Mutable<readonly [string]>;
             wrapped(): Wrap<string>;
         }",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("root", "Bool"),
        ("child", "Bool"),
        ("element", "Bool"),
        ("empty", "Never"),
        ("optional", "Bool"),
        ("weak", "std.js.String.JsString"),
        ("missing_required", "std.js.String.JsString"),
        ("immutable", "Bool"),
        ("wrapped", "std.js.String.JsString"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
}

#[test]
fn concrete_snapshot_maps_preserve_bounded_methods_and_alias_inference() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        declare const marker: unique symbol;
        declare const hidden: unique symbol;
        export type State = 'idle' | 'done';
        export interface AnyContract { state: unknown; value: unknown; }
        export interface TextContract { state: string; value: unknown; }
        export type Contract = { state: State; value: number };
        export interface Snapshot<T extends AnyContract = TextContract> {
            readonly state: T['state'];
            readonly value: T['value'];
        }
        export interface Source<T extends AnyContract> { snapshot(): Snapshot<T> }
        export type Live = Source<Contract>;
        export type Definition<T extends AnyContract> =
            { readonly [marker]?: T; readonly value: T['value'] } &
            (T['state'] extends string ? { initial: T['state'] } : {});
        export type ConcreteDefinition = Definition<Contract>;
        export type Entries = {
            live: Live;
            definition: ConcreteDefinition;
        } & { readonly [hidden]?: boolean };
        type Capture<T> = T extends { snapshot(): infer Result extends Snapshot }
            ? Result : boolean;
        type InferDefinition<T> = T extends Definition<infer Shape> ? Shape : boolean;
        type SnapshotMap<T extends object> = { [K in keyof T & string]:
            T[K] extends { snapshot(): infer Result extends Snapshot } ? Result :
            T[K] extends Definition<infer Shape> ? Snapshot<Shape> : boolean
        };
        export type Selected = SnapshotMap<Entries>;
        export interface Reader {
            keys(): keyof Selected extends "live" | "definition" ? string : boolean;
            directLive(): Capture<Live>;
            directDefinition(): InferDefinition<ConcreteDefinition>;
            live(): Selected['live'];
            definition(): Selected['definition'];
            wrongMethod(): Capture<Source<{ state: number; value: string }>>;
            wrongDefinition(): InferDefinition<{ readonly [marker]?: Contract; value: string; initial: 'idle' }>;
        }
        export interface Envelope<T> { readonly entries: T; }
        type FromEntry<T> = T extends Source<infer Shape> ? Source<Shape> :
            T extends Definition<infer Shape> ? Source<Shape> : boolean;
        export interface Container<T extends object> {
            readonly ready: Promise<Envelope<SnapshotMap<T>> | undefined>;
            snapshot(): Envelope<SnapshotMap<T>>;
            lookup<K extends Extract<keyof T, string>>(key: K): FromEntry<T[K]>;
        }
        export type ConcreteContainer = Container<{ live: Live; definition: ConcreteDefinition }>;
        export type ConcreteEnvelope = Envelope<Selected>;
        export type OptionalValue = string | undefined;
        type Copy<T extends object> = { [K in keyof T]: T[K] };
        export type OptionalEnvelope = Envelope<Copy<{ value: OptionalValue }>>;
        "#,
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    let snapshot = "fixture.sdk.Snapshot[fixture.sdk.Contract]";
    for (name, expected) in [
        ("keys", "std.js.String.JsString"),
        ("direct_live", snapshot),
        ("direct_definition", "fixture.sdk.Contract"),
        ("live", snapshot),
        ("definition", snapshot),
        ("wrong_method", "Bool"),
        ("wrong_definition", "Bool"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected, "{name}");
    }
    let fields = format!("{{definition: {snapshot}, live: {snapshot}}}");
    let envelope = format!("fixture.sdk.Envelope[{fields}]");
    let container = module(&bindings, "fixture.sdk.ConcreteContainer");
    assert_eq!(member(container, "snapshot")["return_type"], envelope);
    for (method, key) in [("lookup_definition", "definition"), ("lookup_live", "live")] {
        let lookup = member(container, method);
        assert_eq!(lookup["fixed_key"], key);
        assert_eq!(
            lookup["return_type"],
            "fixture.sdk.Source[fixture.sdk.Contract]"
        );
    }
    assert_eq!(
        member(container, "ready")["return_type"],
        format!("std.js.Promise[{envelope} | std.js.Undefined]")
    );
    let result = module(&bindings, "fixture.sdk.ConcreteEnvelope");
    assert_eq!(member(result, "entries")["return_type"], fields);
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|output| output["module"] != "fixture.sdk.OptionalEnvelope"));
}

#[test]
fn template_literals_compute_route_names_and_infer_concrete_fields() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type RouteName<P extends string | undefined, N extends string> =
             P extends string ? N extends `${string}.${string}` ? N : `${P}.${N}` : N;
         type Routes = { 'app.details': boolean; 'other.details': string; 'root': number };
         type Reordered<T extends string> = T extends `${infer Head}.${infer Tail}`
             ? `${Tail}.${Head}` : T;
         type Trim<T extends string> = T extends `${' ' | '\\t'}${infer Rest}` ? Trim<Rest> : T;
         type Cycle<T extends string> = T extends `${infer Same}` ? Cycle<Same> : boolean;
         type Scoped<Part extends string, Input extends string> =
             Input extends `field:${infer Part extends string}` ? Part extends 'active' ? boolean : number
                 : Part extends 'fallback' ? string : number;
         type Heads<T extends string> = T extends `${infer First}${infer Rest}` ? First : never;
         type Field<T extends string> = T extends `arg:${infer Key}` | `query:${infer Key}` ? Key : never;
         export interface Router {
             child(): Routes[RouteName<'app', 'details'>];
             absolute(): Routes[RouteName<'app', 'other.details'>];
             root(): Routes[RouteName<undefined, 'root'>];
             split(): { 'details.section.app': string }[Reordered<'app.details.section'>];
             trim(): { active: boolean }[Trim<'\\t  active'>];
             all(): Routes[`${'app' | 'other'}.details`];
             captured(): Scoped<'fallback', 'field:active'>;
             uncaptured(): Scoped<'fallback', 'none'>;
             head(): { a: boolean }[Heads<'abc'>];
             query(): { page: number }[Field<'query:page'>];
             unresolved(): Cycle<'loop'>;
         }",
    )]);
    let router = module(&bindings, "fixture.sdk.Router");
    for (name, expected) in [
        ("child", "Bool"),
        ("absolute", "std.js.String.JsString"),
        ("root", "std.js.Number.JsNumber"),
        ("split", "std.js.String.JsString"),
        ("trim", "Bool"),
        ("all", "Bool | std.js.String.JsString"),
        ("captured", "Bool"),
        ("uncaptured", "std.js.String.JsString"),
        ("head", "Bool"),
        ("query", "std.js.Number.JsNumber"),
    ] {
        assert_eq!(member(router, name)["return_type"], expected, "{name}");
    }
    assert!(router["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| member["name"] != "unresolved"));
}

#[test]
fn mapped_field_copies_resolve_concrete_keys_and_preserve_presence() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Copy<T> = { [Key in keyof T]: T[Key] };
         type StringCopy<T> = { [Key in Extract<keyof T, string>]: T[Key] };
         type Source = { route: string; pending?: boolean; omitted: number };
         type AddedFields = Record<'checked' | 'enabled', boolean>;
         type Selected = Copy<Omit<Source, keyof { omitted: number }> & AddedFields>;
         export interface Reader {
             route(): Selected['route'];
             flags(): AddedFields[keyof AddedFields];
             pending(): Selected['pending'];
             omitted(): Selected['omitted'];
             optionallyChecked(): Partial<AddedFields>['checked'];
             empty(): Record<never, number>[keyof Record<never, number>];
             struct(): Partial<AddedFields>;
             add(options: Selected | { redirect: string }): this;
             require(options: StringCopy<Selected> | { redirect: string }): this;
         }
         export type Open<T> = Copy<T>;",
    )]);
    let reader = module(&bindings, "fixture.sdk.Reader");
    for (name, expected) in [
        ("route", "std.js.String.JsString"),
        ("flags", "Bool"),
        ("pending", "std.core.Option[Bool]"),
        ("optionally_checked", "std.core.Option[Bool]"),
        ("empty", "Never"),
    ] {
        assert_eq!(member(reader, name)["return_type"], expected);
    }
    assert!(reader["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "omitted" && entry["name"] != "struct"));
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "Reader.struct return"
            && entry["reason"] == "ts_bindgen.record_requires_binding"));
    for (binding, optional) in [("AddOptions", true), ("RequireOptions", false)] {
        let options = module(&bindings, &format!("fixture.sdk.Reader.{binding}"));
        let variant = member(options, "construct");
        let index = variant["js_names"]
            .as_array()
            .unwrap()
            .iter()
            .position(|name| name == "pending")
            .unwrap();
        assert_eq!(variant["parameters"][index]["optional"], optional);
    }
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Open"));
}

#[test]
fn local_utility_aliases_are_preserved_and_open_operands_stay_unresolved() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "type Pick<T, K> = boolean;
         interface Fields { value: string; }
         export type Local = Pick<Fields, string>;
         export type Open<T> = Omit<T, 'value'>;
         export type UnknownValue = NonNullable<unknown>; ",
    )]);
    let local = module(&bindings, "fixture.sdk.Local");
    let source =
        std::fs::read_to_string(options.output.join(local["summary"].as_str().unwrap())).unwrap();
    assert!(
        source
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains(
                "pub type Local = fixture.sdk.Pick[fixture.sdk.Fields, std.js.String.JsString]."
            ),
        "{source}"
    );
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.Open"
            && entry["module"] != "fixture.sdk.UnknownValue"));
}

#[test]
fn unavailable_optional_suffix_keeps_callable_prefix_and_reports_incomplete_coverage() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "import { Missing } from './absent';
         export interface Runtime {
           create(name: string, dependencies?: string[], options?: Missing, extra?: boolean): Runtime;
           configure(name: string, options?: string | { flag?: boolean }): Runtime;
           createWithRest(name: string, options?: string | { flag?: boolean }, ...flags: boolean[]): Runtime;
           requires(value: Missing, fallback?: string): void;
           returns(name?: Missing): Missing;
         }
         export interface Callback { invoke(name: string, options?: Missing): void; }",
    )]);
    let create = member(module(&bindings, "fixture.sdk.Runtime"), "create");
    assert_eq!(create["partial"], true);
    let params = create["parameters"].as_array().unwrap();
    assert_eq!(params.len(), 2);
    assert_eq!(params[0]["type"], "std.js.String.JsString");
    assert_eq!(params[1]["optional"], true);
    let configure = member(module(&bindings, "fixture.sdk.Runtime"), "configure");
    assert_eq!(configure["partial"], true);
    assert_eq!(configure["parameters"].as_array().unwrap().len(), 1);
    for name in ["requires", "returns", "create_with_rest"] {
        assert!(!module(&bindings, "fixture.sdk.Runtime")["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == name));
    }
    let callback = module(&bindings, "fixture.sdk.Callback");
    member(callback, "invoke");
    assert!(!callback["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["kind"] == "mixin"));
    assert_eq!(bindings["coverage"]["complete"], false);
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "Runtime.create"
            && entry["reason"] == "ts_bindgen.unresolved_type_reference"));
}

#[test]
fn fills_generic_defaults_for_imported_aliases_heritage_and_nested_signatures() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import { Base, Pair, Unsupported, Recursive } from './types';
        export type Public = Pair<number>;
        export interface Derived extends Base { items: string[]; }
        export interface Usage {
          load(): Promise<Pair<boolean>>;
          explicit(): Unsupported<string>;
          missing(): Unsupported;
          recursive(): Recursive;
        }",
        ),
        (
            "types.d.ts",
            "export interface Base<T = boolean> { value: T; }
        export type Pair<T = string, U = T[]> = PairRecord<T, U>;
        interface PairRecord<T, U> { first: T; second: U; }
        export interface Unsupported<T = keyof Pair> { value: T; }
        export interface Recursive<T = Recursive> { value: T; }",
        ),
    ]);
    let public = module(&bindings, "fixture.sdk.Public");
    assert_eq!(
        member(public, "first")["return_type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(
        member(public, "second")["return_type"],
        "std.js.Array[std.js.Number.JsNumber]"
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Derived"), "value")["return_type"],
        "Bool"
    );
    let usage = module(&bindings, "fixture.sdk.Usage");
    assert!(member(usage, "load")["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".Pair[Bool, std.js.Array[Bool]]]"));
    member(usage, "explicit");
    for (name, reason) in [
        ("missing", "ts_bindgen.unsupported_type"),
        ("recursive", "ts_bindgen.unresolved_generic_arguments"),
    ] {
        assert!(!usage["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == name));
        assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
            entry["source"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Usage.{name}"))
                && entry["reason"] == reason
        }));
    }
}

#[test]
fn bundled_browser_types_resolve_without_overriding_package_bindings() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { HTMLElement } from './absent';
        import type { Target as EventTarget } from './local';
        type Document = keyof Event;
        export interface Host {
          root: Element;
          listen(callback: (event: Event) => void): void;
          receiver: EventTarget;
          unavailableRoot: HTMLElement;
          unavailableDocument: Document;
        }",
        ),
        ("local.d.ts", "export interface Target { name: string; }"),
    ]);
    let host = module(&bindings, "fixture.sdk.Host");
    assert_eq!(member(host, "root")["return_type"], "std.js.Dom.Element");
    assert_eq!(
        member(host, "listen")["parameters"][0]["type"],
        "(std.js.Dom.Event) -> std.core.Unit"
    );
    assert!(member(host, "receiver")["return_type"]
        .as_str()
        .unwrap()
        .starts_with("fixture.sdk."));
    for name in ["unavailable_root", "unavailable_document"] {
        assert!(!host["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == name));
    }
}

#[test]
fn references_to_global_literals_and_dates_keep_their_declared_types() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import type { LocalCredentials } from './local';
            export interface Settings {
                mode?: RequestCredentials;
                expires?: Date | string | number;
                local?: LocalCredentials;
            }
            export interface Session {
                authorize(mode: RequestCredentials): Date;
            }
            "#,
        ),
        (
            "local.d.ts",
            "interface RequestCredentials { local: boolean; }
             export type LocalCredentials = RequestCredentials;",
        ),
    ]);
    let settings = module(&bindings, "fixture.sdk.Settings");
    assert_eq!(
        member(settings, "mode")["return_type"],
        "std.core.Option[std.js.Dom.RequestCredentials]"
    );
    assert_eq!(
        member(settings, "expires")["return_type"],
        "std.core.Option[std.js.Date | std.js.Number.JsNumber | std.js.String.JsString]"
    );
    assert!(member(settings, "local")["return_type"]
        .as_str()
        .unwrap()
        .ends_with(".LocalCredentials]"));
    let credentials = module(&bindings, "std.js.Dom.RequestCredentials");
    for name in ["include", "omit", "same_origin"] {
        member(credentials, name);
    }
    let authorize = member(module(&bindings, "fixture.sdk.Session"), "authorize");
    assert_eq!(
        authorize["parameters"][0]["type"],
        "std.js.Dom.RequestCredentials"
    );
    assert_eq!(authorize["return_type"], "std.js.Date");
}

#[test]
fn no_infer_arguments_keep_an_independent_type_source() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Catalogue {
            choose<T>(hint: NoInfer<T>, value: T): T;
            listen<T>(receive: (value: NoInfer<T>) => void, source: T): void;
            unanchored<T>(hint: NoInfer<T>): T;
            mixed<T, U>(receive: (value: NoInfer<T>) => U, source: T): U;
         }",
    )]);
    let catalogue = module(&bindings, "fixture.sdk.Catalogue");
    for (name, parameter) in [("choose", "T"), ("listen", "(T) -> std.core.Unit")] {
        let args = member(catalogue, name)["parameters"].as_array().unwrap();
        assert_eq!(args[0]["type"], parameter);
        assert_eq!(args[0]["skip_inference"], true);
        assert!(args[1].get("skip_inference").is_none());
    }
    assert!(!catalogue["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| { matches!(entry["name"].as_str(), Some("unanchored" | "mixed")) }));
}

#[test]
fn variadic_callbacks_keep_the_receiver_and_argument_element_type() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Handler<Context = unknown> = (this: Context, ...args: boolean[]) => string;
         export type Observer = (this: boolean, ...args: string[]) => void;
         export interface Publisher { listen(handler: Handler): void; observe(handler: Observer): void; }",
    )]);
    let handler = module(&bindings, "fixture.sdk.Handler");
    let wrap = member(handler, "from_function");
    assert_eq!(wrap["kind"], "receiver_variadic_function");
    assert_eq!(
        wrap["parameters"][0]["type"],
        "(Context, std.js.Array[Bool]) -> std.js.String.JsString"
    );
    let call = member(handler, "call_with_receiver");
    assert_eq!(call["kind"], "receiver_variadic_call");
    assert_eq!(call["parameters"][0]["type"], "Context");
    assert_eq!(call["parameters"][1]["type"], "std.js.Array[Bool]");
    let observer = module(&bindings, "fixture.sdk.Observer");
    assert_eq!(
        member(observer, "from_function")["kind"],
        "receiver_variadic_procedure"
    );
    let publisher = module(&bindings, "fixture.sdk.Publisher");
    assert_eq!(
        member(publisher, "listen")["parameters"][0]["type"],
        "fixture.sdk.Handler[std.js.Unknown]"
    );
    assert_eq!(
        member(publisher, "observe")["parameters"][0]["type"],
        "fixture.sdk.Observer"
    );
}

#[test]
fn callback_argument_literal_unions_stay_checked() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Listeners {
             add(listener: (event: 'opened' | 'closed', state: string) => void): () => void;
         }",
    )]);
    let events = "fixture.sdk.literals.ListenersAddListenerArgument1";
    let listener = member(module(&bindings, "fixture.sdk.Listeners"), "add");
    assert_eq!(
        listener["parameters"][0]["type"],
        format!("({events}, std.js.String.JsString) -> std.core.Unit")
    );
    assert_eq!(listener["return_type"], "() -> std.core.Unit");
    let literals = module(&bindings, events);
    member(literals, "opened");
    member(literals, "closed");
}

#[test]
fn remapped_fields_make_checked_constructors_for_concrete_optional_objects() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface Events { click: PointerEvent; change: Event }
        type Handlers = Partial<{
          [Name in keyof Events as `on${Name}`]: (event: Events[Name]) => unknown
        }>;
        export type Properties<T extends Element> = Partial<{
          [Name in keyof T as Name extends keyof Handlers ? never :
              T[Name] extends (...args: never[]) => unknown ? never : Name]: T[Name]
        }> & Handlers & Partial<Record<`data-${string}`, number>> & { role?: string };
        export type Button = Properties<HTMLButtonElement>;
        export type DefaultElement = Properties<Element>;
        export type PublicButton = Button;
        export interface TemplateIndexes {
          readonly [key: `row-${string}-label`]: string;
          [key: `data-${string}`]: number;
        }
        export type Overlapping<T extends Element> = Partial<{
          [Name in keyof T as Name extends keyof Handlers ? never : Name]: T[Name]
        }> & Handlers & Partial<Record<`data-${string}`, number>> & { "data-count"?: string };
        export type OverlappingButton = Overlapping<HTMLButtonElement>;
        export type MatchingRole<T extends Element> = Partial<{
          [Name in keyof T as Name extends keyof Handlers ? never :
              T[Name] extends (...args: never[]) => unknown ? never : Name]: T[Name]
        }> & Handlers & { role?: null | string };
        export type RoleElement = MatchingRole<Element>;
        export type Invalid = Properties<string>;
        export type Selected = Properties<HTMLButtonElement> &
          Pick<Properties<HTMLButtonElement>, "data-count" | "onclick" | "title">;
        export type UnknownKey = Properties<HTMLButtonElement> &
          Pick<Properties<HTMLButtonElement>, "bogus-count">;
        export type MethodKey = Properties<HTMLButtonElement> &
          Pick<Properties<HTMLButtonElement>, "click">;
        export type Conflicting<T extends Element> =
          Handlers & Partial<{ [Name in keyof T as "onclick"]: boolean }>;
        export type Capturing<T extends Element> = Handlers & Partial<{
          [Name in keyof T as Name extends `${infer Name}X` ? Name : never]: boolean
        }>;
        "#,
    )]);
    let properties = module(&bindings, "fixture.sdk.Properties");
    assert_eq!(
        member(properties, "onclick")["return_type"],
        "std.core.Option[(std.js.Dom.PointerEvent) -> std.js.Unknown]"
    );
    let button = module(&bindings, "fixture.sdk.Button");
    assert_eq!(
        member(button, "get_data_index")["index_template"],
        serde_json::json!(["data-", ""])
    );
    assert_eq!(
        member(button, "set_data_index")["parameters"][1]["type"],
        "std.js.Number.JsNumber | std.js.Undefined"
    );
    assert_eq!(
        member(button, "empty")["shape"]["value"],
        serde_json::json!([])
    );
    let template_indexes = module(&bindings, "fixture.sdk.TemplateIndexes");
    let readonly_index = member(template_indexes, "get_row_index_ending_label");
    assert_eq!(
        readonly_index["index_template"],
        serde_json::json!(["row-", "-label"])
    );
    assert_eq!(readonly_index["kind"], "index");
    assert_eq!(
        member(template_indexes, "set_data_index")["kind"],
        "index_set"
    );
    assert!(template_indexes["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|member| member["name"] != "set_row_index_ending_label"));
    let onclick = member(button, "with_onclick");
    assert_eq!(onclick["kind"], "shape_construct");
    assert_eq!(
        onclick["parameters"][0]["type"],
        "(std.js.Dom.PointerEvent) -> std.js.Unknown"
    );
    assert_eq!(onclick["shape"]["value"][0][0], "onclick");
    member(button, "with_onchange");
    assert_eq!(
        member(button, "title")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(button, "with_disabled")["parameters"][0]["type"],
        "Bool"
    );
    assert_eq!(
        member(button, "disabled")["return_type"],
        "std.core.Option[Bool]"
    );
    assert_eq!(
        member(button, "onclick")["return_type"],
        member(properties, "onclick")["return_type"]
    );
    let element = module(&bindings, "fixture.sdk.DefaultElement");
    assert_eq!(
        member(element, "id")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(element, "text_content")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        member(element, "class_list")["return_type"],
        "std.core.Option[std.js.Dom.DOMTokenList]"
    );
    assert_eq!(
        member(element, "child_nodes")["return_type"],
        "std.core.Option[std.js.Dom.NodeListOf[std.js.Dom.ChildNode]]"
    );
    let role = module(&bindings, "fixture.sdk.RoleElement");
    assert_eq!(
        member(role, "with_role")["parameters"][0]["type"],
        "std.js.Null | std.js.String.JsString"
    );
    assert!(member(element, "aria_controls_elements")["return_type"]
        .as_str()
        .unwrap()
        .contains("std.js.ReadonlyArray[std.js.Dom.Element]"));
    member(module(&bindings, "fixture.sdk.PublicButton"), "disabled");
    let selected = module(&bindings, "fixture.sdk.Selected");
    let construct = member(selected, "construct");
    assert_eq!(
        construct["js_names"],
        serde_json::json!(["data-count", "onclick", "title"])
    );
    assert_eq!(construct["parameters"][0]["type"], "std.js.Number.JsNumber");
    assert_eq!(construct["parameters"][2]["type"], "std.js.String.JsString");
    assert!(construct["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .all(|parameter| parameter["optional"] == true));
    assert!(button["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "with_role"));
    for (name, unavailable) in [
        ("fixture.sdk.Invalid", "with_onclick"),
        ("fixture.sdk.Properties", "with_disabled"),
        ("fixture.sdk.DefaultElement", "with_disabled"),
        ("fixture.sdk.Button", "with_click"),
        ("fixture.sdk.Properties", "get_data_index"),
        ("fixture.sdk.OverlappingButton", "get_data_index"),
        ("fixture.sdk.Conflicting", "onclick"),
        ("fixture.sdk.Capturing", "onclick"),
        ("fixture.sdk.UnknownKey", "construct"),
        ("fixture.sdk.MethodKey", "construct"),
    ] {
        assert!(
            !bindings["outputs"].as_array().unwrap().iter().any(|entry| {
                entry["module"] == name
                    && entry["members"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|member| member["name"] == unavailable)
            })
        );
    }
}

#[test]
fn readonly_mapped_callable_objects_keep_concrete_properties_and_literal_overloads() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        interface Shapes { picture: number; label: string }
        export type Leaf<T> = { value: T };
        export type Table = Readonly<{ [Key in keyof Shapes]: Leaf<Shapes[Key]> }>
          & ((namespace: "vector") => Readonly<{ line: Leaf<number> }>)
          & ((namespace: string) => Readonly<Record<string, Leaf<string>>>);
        export type PublicTable = Table;
        export type Child = number | readonly Child[];
        export type Render = (first?: Child | Missing, ...children: readonly Child[]) => boolean;
        "#,
    )]);
    let table = module(&bindings, "fixture.sdk.PublicTable");
    assert_eq!(
        member(table, "picture")["return_type"],
        "{value: std.js.Number.JsNumber}"
    );
    let vector = member(table, "call");
    assert_eq!(vector["fixed_key"], "vector");
    assert_ne!(vector["partial"], true);
    let vector = module(&bindings, vector["return_type"].as_str().unwrap());
    assert_eq!(
        member(vector, "line")["return_type"],
        "fixture.sdk.Leaf[std.js.Number.JsNumber]"
    );
    let open = member(table, "call_overload_2");
    assert_eq!(open["parameters"][0]["type"], "std.js.String.JsString");
    let open = module(&bindings, open["return_type"].as_str().unwrap());
    let lookup = member(open, "get_string_index");
    assert_eq!(lookup["kind"], "index");
    assert!(open["members"].as_array().unwrap().iter().all(|item| {
        !matches!(
            item["kind"].as_str(),
            Some("record" | "setter" | "index_set")
        )
    }));
    let render = member(module(&bindings, "fixture.sdk.Render"), "call");
    assert_eq!(render["partial"], true);
    assert_eq!(render["parameters"][0]["type"], "fixture.sdk.Child");
    assert_eq!(render["parameters"][1]["rest"], true);
    assert_eq!(
        render["parameters"][1]["type"],
        "std.js.ReadonlyArray[fixture.sdk.Child]"
    );
}

#[test]
fn qualified_browser_types_keep_record_inputs_and_respect_namespace_shadowing() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            r#"
            import type { Shadowed } from "./shadowed";
            export type Source = WebAssembly.Module | string;
            export interface Options {
                source: Source;
                diagnostic?: boolean;
                unsupported?: Shadowed;
            }
            export type PublicOptions = Options;
            export interface Resource {
                module: WebAssembly.Module;
                instance: WebAssembly.Instance;
            }
            "#,
        ),
        (
            "shadowed.d.ts",
            r#"
            import type * as WebAssembly from "./override";
            export type Shadowed = WebAssembly.Module;
            "#,
        ),
        ("override.d.ts", "export type Other = boolean;"),
    ]);
    let resource = module(&bindings, "fixture.sdk.Resource");
    assert_eq!(
        member(resource, "module_")["return_type"],
        "std.js.Dom.WebAssembly.Module"
    );
    assert_eq!(
        member(resource, "instance")["return_type"],
        "std.js.Dom.WebAssembly.Instance"
    );
    let options = module(&bindings, "fixture.sdk.PublicOptions");
    let constructor = member(options, "construct");
    assert_eq!(
        constructor["js_names"],
        serde_json::json!(["source", "diagnostic"])
    );
    assert_eq!(constructor["partial"], true);
    assert_eq!(constructor["parameters"][0]["type"], "fixture.sdk.Source");
    assert!(bindings["skipped"].as_array().unwrap().iter().any(|entry| {
        entry["source"].as_str().unwrap().ends_with(".Shadowed")
            && entry["detail"]
                .as_str()
                .unwrap()
                .contains("unresolved.WebAssembly.Module")
    }));
}

#[test]
fn callable_interfaces_and_aliases_preserve_optional_parameters_and_named_call_methods() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Callable {
            <T>(value: T, separator?: string): T;
            call(count: number): boolean;
         }
         export type OptionalCallback = (name: string, flag?: boolean) => number;
         export type PublicCallback = OptionalCallback;
         export interface ExplicitContext { (this: { count: number }): number; }
         export interface Restricted { <T extends string>(value: T): T; }",
    )]);
    let callable = module(&bindings, "fixture.sdk.Callable");
    let call = member(callable, "call");
    assert_eq!(call["kind"], "call");
    assert_eq!(call["return_type"], "T");
    assert_eq!(call["parameters"][1]["optional"], true);
    let named = member(callable, "call_overload_2");
    assert_eq!(named["kind"], "method");
    assert_eq!(named["js_name"], "call");
    let callback = module(&bindings, "fixture.sdk.PublicCallback");
    assert_eq!(member(callback, "call")["kind"], "call");
    assert_eq!(callback["callable_alias"], true);
    let definition = module(&bindings, "fixture.sdk.OptionalCallback");
    let source =
        std::fs::read_to_string(options.output.join(definition["source"].as_str().unwrap()))
            .unwrap();
    assert!(
        source.contains("(JsString, Bool | std.js.Undefined) -> JsNumber"),
        "{source}"
    );
    for name in ["ExplicitContext", "Restricted"] {
        assert!(module(&bindings, &format!("fixture.sdk.{name}"))["members"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}

#[test]
fn closed_method_constraints_survive_inheritance_and_alias_specialization() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Base<T> {
            declare_value<U extends { key: T }>(value: U): U;
            optional<U extends { key?: T }>(value: U): U;
            camel_case<U extends { theKey: T }>(value: U): U;
         }
         export interface Derived extends Base<string> {}
         export type Public = Derived;",
    )]);
    let public = module(&bindings, "fixture.sdk.Public");
    let declaration = member(public, "declare_value");
    assert_eq!(
        declaration["type_constraints"],
        serde_json::json!(["{key: std.js.String.JsString}"])
    );
    assert_eq!(declaration["parameters"][0]["type"], "U");
    assert_eq!(declaration["return_type"], "U");
    let source = std::fs::read_to_string(
        options
            .output
            .join(public["source"].as_str().expect("generated source path")),
    )
    .unwrap();
    assert!(
        source.contains("declare_value[U => {key: std.js.String.JsString}]"),
        "{source}"
    );
    assert!(public["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "optional" && entry["name"] != "camel_case"));
}

#[test]
fn constructor_signatures_remain_distinct_from_calls_and_skip_abstract_construction() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "export interface Instance { readonly name: string; }
         export interface Hybrid { new (name: string): Instance; (x: number): string; }
         export type Constructor<T = Instance> = new (name: string, ...flags: boolean[]) => T;
         export type Public = Constructor;
         export type Abstract = abstract new (name: string) => Instance;",
    )]);
    let hybrid = module(&bindings, "fixture.sdk.Hybrid");
    assert_eq!(member(hybrid, "call")["kind"], "call");
    assert_eq!(member(hybrid, "new")["kind"], "construct");
    let constructor = member(module(&bindings, "fixture.sdk.Public"), "new");
    assert_eq!(constructor["kind"], "construct");
    assert_eq!(constructor["parameters"][1]["rest"], true);
    assert_eq!(constructor["return_type"], "fixture.sdk.Instance");
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["module"] == "fixture.sdk.Abstract"));
}

#[test]
fn conditional_specialization_preserves_callable_branch_and_distributes_named_unions() {
    let (_root, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { FactoryFunction, ResultFor, Bounded } from './types';
        type Argument = string | boolean;
        export interface Runtime {
          factory(): FactoryFunction<(value: string) => boolean>;
          label(): ResultFor<'hit'>;
          outcomes(): ResultFor<Argument>;
          impossible(): ResultFor<never>;
          generic<T>(value: T): ResultFor<T>;
          constraint(): Bounded<number>;
        }",
        ),
        (
            "types.d.ts",
            "export type FactoryFunction<T> = T extends abstract new (...args: any[]) => unknown
            ? (...args: ConstructorParameters<T>) => InstanceType<T> : T;
         export type ResultFor<T> = T extends string ? number : boolean;
         export type Bounded<T extends string> = T extends string ? number : boolean;",
        ),
    ]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    assert_eq!(
        member(runtime, "factory")["return_type"],
        "(std.js.String.JsString) -> Bool"
    );
    assert_eq!(
        member(runtime, "label")["return_type"],
        "std.js.Number.JsNumber"
    );
    assert_eq!(
        member(runtime, "outcomes")["return_type"],
        "Bool | std.js.Number.JsNumber"
    );
    assert_eq!(member(runtime, "impossible")["return_type"], "Never");
    assert!(runtime["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "generic" && entry["name"] != "constraint"));
    assert_eq!(bindings["coverage"]["complete"], false);
}

#[test]
fn constructor_utilities_preserve_arguments_instance_and_abstractness() {
    let (_root, options, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { Concrete, Abstract, Tokens } from './constructors';
             type Factory<T> = T extends abstract new (...args: any[]) => unknown
                 ? (...args: ConstructorParameters<T>) => InstanceType<T> : T;
             type Kind<T> = T extends new (...args: any[]) => unknown ? string : boolean;
             export interface Runtime {
                concrete(): Factory<Concrete>;
                abstracted(): Factory<Abstract>;
                inline(): Factory<new (flag: boolean) => string>;
                kind(): Kind<Abstract>;
             }
             export type Arguments = ConstructorParameters<Tokens>;
             export type Parameters<T> = ConstructorParameters<T>;
             export type Fixed = Parameters<Concrete>;",
        ),
        (
            "constructors.d.ts",
            "export type Concrete<T = boolean> = new (input: string, flag: T) => number;
             export type Abstract = abstract new (code: number) => boolean;
             export type Tokens = new (...tokens: [name: string, enabled: boolean]) => boolean;",
        ),
    ]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    assert_eq!(
        member(runtime, "concrete")["return_type"],
        "(std.js.String.JsString, Bool) -> std.js.Number.JsNumber"
    );
    assert_eq!(
        member(runtime, "abstracted")["return_type"],
        "(std.js.Number.JsNumber) -> Bool"
    );
    assert_eq!(
        member(runtime, "inline")["return_type"],
        "(Bool) -> std.js.String.JsString"
    );
    assert_eq!(member(runtime, "kind")["return_type"], "Bool");
    for name in ["Arguments", "Fixed"] {
        let path = module(&bindings, &format!("fixture.sdk.{name}"))["source"]
            .as_str()
            .unwrap();
        let source = std::fs::read_to_string(options.output.join(path)).unwrap();
        assert!(
            source.contains("{std.js.String.JsString, Bool}"),
            "{source}"
        );
    }
}

#[test]
fn constructor_utility_names_resolve_to_local_aliases_when_shadowed() {
    let (_root, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type InstanceType<T> = boolean;
         type ConstructorParameters<T> = number;
         type Ctor = new (a: string) => string;
         export interface Runtime {
           instance(): InstanceType<Ctor>;
           parameters(): ConstructorParameters<Ctor>;
         }",
    )]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    assert_eq!(
        member(runtime, "instance")["return_type"],
        "fixture.sdk.InstanceType[fixture.sdk.Ctor]"
    );
    assert_eq!(
        member(runtime, "parameters")["return_type"],
        "fixture.sdk.ConstructorParameters[fixture.sdk.Ctor]"
    );
}

#[test]
fn computed_alias_expansion_checks_constructor_and_callback_bounds() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        "type Domain = ((...args: any[]) => unknown) | (abstract new (...args: any[]) => unknown);
         type Computed<T extends Domain> =
             boolean | (T extends abstract new (...args: any[]) => unknown ? InstanceType<T> : never);
         type Ctor = new (value: string) => number;
         export interface Runtime {
             constructable(): Computed<Ctor>;
             callable(): Computed<(...args: never[]) => unknown>;
             invalid(): Computed<number>;
         }",
    )]);
    let runtime = module(&bindings, "fixture.sdk.Runtime");
    assert!(
        runtime["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "constructable"),
        "computed constructor member was skipped: {}",
        bindings["skipped"]
    );
    assert_eq!(
        member(runtime, "constructable")["return_type"],
        "Bool | std.js.Number.JsNumber"
    );
    assert_eq!(member(runtime, "callable")["return_type"], "Bool");
    assert!(runtime["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "invalid"));
}

#[test]
fn bounded_method_callbacks_preserve_checked_open_and_closed_receivers() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Base = object & { title?: string; onDone?: () => void };
        export interface Detailed extends Base { readonly tag: string }
        export interface Unrelated { readonly tag: string }
        export interface Context<C extends Base = Base> { readonly controller: C }
        export type Output = string | Node | null | undefined | (() => Output) | readonly Output[];
        export type Render<C extends Base = Base> = { accept(context: Context<C>): Output }["accept"];
        export interface Options<C extends Base = Base> {
            readonly render?: Render<C> | undefined;
        }
        export type PublicOptions<C extends Base = Base> = Options<C>;
        export type { Options as ReexportedOptions };
        export type UnconstrainedOptions<C> = Options<C>;
        export type DefaultOptions = Options;
        export type DetailedOptions = Options<Detailed>;
        export type UnrelatedOptions = Options<Unrelated>;
        export type UnrelatedPublicOptions = PublicOptions<Unrelated>;
        export type DetailedRender = Render<Detailed>;
        export type UnrelatedRender = Render<Unrelated>;
        "#,
    )]);

    for (name, controller) in [
        ("DefaultOptions", "Base"),
        ("PublicOptionsDefault", "Base"),
        ("DetailedOptions", "Detailed"),
    ] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(
            member(output, "render")["return_type"],
            format!(
                "std.core.Option[((fixture.sdk.Context[fixture.sdk.{controller}]) -> fixture.sdk.Output)]"
            )
        );
    }
    let detailed = module(&bindings, "fixture.sdk.Detailed");
    assert_eq!(
        detailed["typescript_heritage"]["parents"],
        serde_json::json!(["fixture.sdk.Base"])
    );
    assert_eq!(
        member(detailed, "title")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
    assert_eq!(
        module(&bindings, "fixture.sdk.DetailedRender")["callable_alias"],
        true
    );
    for owner in ["PublicOptions", "ReexportedOptions"] {
        assert_eq!(
            member(module(&bindings, &format!("fixture.sdk.{owner}")), "render")["return_type"],
            "std.core.Option[((fixture.sdk.Context[C]) -> fixture.sdk.Output)]"
        );
    }
    assert!(bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["module"] != "fixture.sdk.UnrelatedRender"
            && entry["module"] != "fixture.sdk.UnrelatedOptions"
            && entry["module"] != "fixture.sdk.UnrelatedPublicOptions"
            && entry["module"] != "fixture.sdk.UnconstrainedOptions"));
    assert_eq!(
        module(&bindings, "fixture.sdk.Render")["callable_alias"],
        true
    );
}

#[test]
fn exclusive_record_cases_keep_checked_constructors_and_optional_reads() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context { readonly label: string }
        export type Annotation<F extends (...args: any[]) => unknown> = [...string[], F];
        export type Injectable<F extends (...args: any[]) => unknown> = F | Annotation<F>;
        export interface RenderingOptions {
            readonly url?: string | Injectable<() => string> | undefined;
        }
        export type Settings<C extends Context = Context> = { readonly id: number } & (
          { draw: (context: C) => string; inline?: never; url?: never }
          | { draw?: never; inline?: string; url?: never }
          | { draw?: never; inline?: never; url: NonNullable<RenderingOptions["url"]> }
        );
        export type DefaultSettings = Settings;
        export type InvalidSettings = Settings<number>;
        export interface Client {
            accept(settings: DefaultSettings): boolean;
            read(): DefaultSettings;
        }
        "#,
    )]);
    for name in ["SettingsDefault", "DefaultSettings"] {
        let output = module(&bindings, &format!("fixture.sdk.{name}"));
        assert_eq!(
            member(output, "from_draw")["js_names"],
            serde_json::json!(["id", "draw"])
        );
        assert_eq!(
            member(output, "from_inline")["js_names"],
            serde_json::json!(["id", "inline"])
        );
        assert_eq!(
            member(output, "from_url")["js_names"],
            serde_json::json!(["id", "url"])
        );
        assert_eq!(
            member(output, "draw")["return_type"],
            "std.core.Option[(fixture.sdk.Context) -> std.js.String.JsString]"
        );
        assert_eq!(member(output, "url")["undefined_only"], true);
        assert!(member(output, "url")["return_type"]
            .as_str()
            .unwrap()
            .contains("fixture.sdk.Annotation"));
        assert_eq!(
            member(output, "id")["return_type"],
            "std.js.Number.JsNumber"
        );
    }
    let client = module(&bindings, "fixture.sdk.Client");
    assert_eq!(
        member(client, "accept")["parameters"][0]["type"],
        "fixture.sdk.DefaultSettings"
    );
    assert_eq!(
        member(client, "read")["return_type"],
        "fixture.sdk.DefaultSettings"
    );
    let invalid = module(&bindings, "fixture.sdk.InvalidSettings");
    assert!(invalid["members"].as_array().unwrap().is_empty());
}

#[test]
fn inline_variadic_tuples_keep_their_element_and_tail_types() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Context { readonly label: string }
        export interface Client {
            readonly forms?: string | [...string[], Context];
            readonly readonlyForms?: readonly [...number[], Context];
            set(options: { forms: [...string[], Context]; url?: never }
                | { forms?: never; url: string }): void;
        }
        "#,
    )]);
    let client = module(&bindings, "fixture.sdk.Client");
    assert_eq!(
        member(client, "forms")["return_type"],
        "std.core.Option[fixture.sdk.tuples.RestTail[std.js.String.JsString, fixture.sdk.Context] | std.js.String.JsString]"
    );
    assert_eq!(
        member(client, "readonly_forms")["return_type"],
        "std.core.Option[fixture.sdk.tuples.ReadonlyRestTail[std.js.Number.JsNumber, fixture.sdk.Context]]"
    );
    let tuple = module(&bindings, "fixture.sdk.tuples.RestTail");
    let pack = member(tuple, "pack");
    assert_eq!(pack["parameters"][0]["type"], "std.js.Array[Item]");
    assert_eq!(pack["parameters"][0]["rest"], true);
    assert_eq!(pack["parameters"][1]["type"], "Tail");
    let set = member(client, "set");
    let options = module(&bindings, set["parameters"][0]["type"].as_str().unwrap());
    let from_forms = member(options, "from_forms");
    assert_eq!(
        from_forms["parameters"][0]["type"],
        "fixture.sdk.tuples.RestTail[std.js.String.JsString, fixture.sdk.Context]"
    );
}

#[test]
fn callable_record_views_preserve_literal_overloads_and_optional_initializer_inputs() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export type Instance = Record<string, unknown> & {
            constructor?: { scopeName?: string };
        };
        export type Initializer = ((override?: Instance) => Instance) & {
            _instance: Instance;
        };
        export interface Factory {
            (name: string, instance: Instance | undefined, later: true): Initializer;
            (name: string, instance?: Instance, later?: boolean): unknown;
        }
        "#,
    )]);
    let factory = module(&bindings, "fixture.sdk.Factory");
    assert_eq!(member(factory, "call")["return_type"], "std.js.Unknown");
    let deferred = member(factory, "call_with_later");
    assert_eq!(deferred["return_type"], "fixture.sdk.Initializer");
    assert_eq!(
        deferred["parameters"][1]["type"],
        "fixture.sdk.Instance | std.js.Undefined"
    );
    assert_eq!(
        deferred["parameters"][2]["type"],
        "fixture.sdk.literals.BooleanTrue"
    );
    let initializer = module(&bindings, "fixture.sdk.Initializer");
    assert_eq!(
        member(initializer, "instance")["return_type"],
        "fixture.sdk.Instance"
    );
    let call = member(initializer, "call");
    assert_eq!(call["parameters"][0]["type"], "fixture.sdk.Instance");
    assert_eq!(call["parameters"][0]["optional"], true);
    assert_eq!(call["return_type"], "fixture.sdk.Instance");
    let instance = module(&bindings, "fixture.sdk.Instance");
    assert_eq!(
        member(instance, "get_string_index")["return_type"],
        "std.js.Unknown"
    );
    assert!(instance["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "set_string_index"));
    let constructor = member(instance, "constructor_")["return_type"]
        .as_str()
        .unwrap()
        .strip_prefix("std.core.Option[")
        .unwrap()
        .strip_suffix(']')
        .unwrap();
    assert_eq!(
        member(module(&bindings, constructor), "scope_name")["return_type"],
        "std.core.Option[std.js.String.JsString]"
    );
}

#[test]
fn injectable_properties_preserve_controller_intersections() {
    let (_, _, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        type Base = object & { readonly name?: string; onReady?: () => void };
        type Class<T> = new (...args: any[]) => T;
        type Candidates<T extends Base> = Class<T> | ((...args: any[]) => T | undefined);
        type Annotation<F extends (...args: any[]) => unknown> = [...string[], F];
        type Factory<T> = T extends abstract new (...args: any[]) => unknown
            ? (...args: ConstructorParameters<T>) => InstanceType<T> : T;
        type Injectable<T extends ((...args: any[]) => unknown) | (abstract new (...args: any[]) => unknown)> =
            Annotation<Factory<T>> | (T extends abstract new (...args: any[]) => unknown ? Class<InstanceType<T>> : never) | T;
        export interface Definition<T = unknown> {
            readonly controller?: string | Injectable<Candidates<T & Base>> | [...string[], Candidates<T & Base>];
        }
        export type DefaultDefinition = Definition<unknown>;
        export interface Invalid {
            readonly controller?: Injectable<Candidates<string>>;
        }
        "#,
    )]);
    let definition = module(&bindings, "fixture.sdk.Definition");
    let controller = member(definition, "controller");
    let result = controller["return_type"].as_str().unwrap();
    let instance = "std.js.Intersection[T, fixture.sdk.Base]";
    assert!(result.starts_with("std.core.Option["), "{result}");
    for branch in [
        "std.js.String.JsString".into(),
        format!("std.js.Callable.VariadicConstructorOf[std.js.Callable.AnyArguments, {instance}]"),
        format!("std.js.Callable.UndefinedOr[{instance}]"),
        "fixture.sdk.Annotation[".into(),
        "fixture.sdk.tuples.RestTail[".into(),
    ] {
        assert!(result.contains(&branch), "missing {branch} in {result}");
    }
    assert_eq!(controller["undefined_only"], true);
    let defaults = member(
        module(&bindings, "fixture.sdk.DefaultDefinition"),
        "controller",
    );
    assert!(defaults["return_type"]
        .as_str()
        .unwrap()
        .contains("fixture.sdk.Base"));
    let invalid = module(&bindings, "fixture.sdk.Invalid");
    assert!(invalid["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| { entry["name"] != "controller" }));
}

#[test]
fn variadic_union_preserves_callable_domains_and_constructor_identity() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "type Ctor<T = unknown> = new (...args: any[]) => T;
         type Annotation<T extends (...args: any[]) => unknown> = [...string[], T];
         type Allowed = Ctor | Annotation<(...args: never[]) => unknown> | ((...args: any[]) => unknown);
         export interface Registry {
             register(name: string, value: Allowed): this;
             restricted(name: string, value: Annotation<(...args: string[]) => unknown>): this;
         }",
    )]);
    let registry = module(&bindings, "fixture.sdk.Registry");
    let registration = member(registry, "register");
    assert_eq!(registration["arity"], 3);
    assert_eq!(registration["parameters"][1]["type"], "fixture.sdk.Allowed");
    let allowed = module(&bindings, "fixture.sdk.Allowed");
    let source =
        std::fs::read_to_string(options.output.join(allowed["summary"].as_str().unwrap())).unwrap();
    for alternative in [
        "fixture.sdk.Annotation[std.js.Callable.VariadicCallable[std.js.Callable.NeverArguments]]",
        "std.js.Callable.VariadicCallable[std.js.Callable.AnyArguments]",
        "std.js.Callable.VariadicConstructor[std.js.Callable.AnyArguments]",
    ] {
        assert!(source.contains(alternative), "{source}");
    }
    assert_eq!(registration["return_type"], "fixture.sdk.Registry");
    assert!(registry["members"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["name"] != "restricted"));
}

#[test]
fn named_rest_signatures_specialize_inside_module_lists_and_object_defaults() {
    let (_, _, bindings) = fixture(&[
        (
            "Root.d.ts",
            "import type { ModuleList } from './modules';
             export interface Services<Custom extends object = object> { has(name: string): boolean; }
             export interface Runtime {
                 start(modules?: ModuleList[]): Services;
             }",
        ),
        (
            "modules.d.ts",
            "type Callback = (...args: any[]) => unknown;
             type Annotation<F extends (...args: any[]) => unknown> = [...string[], F];
             type Injectable<F extends (...args: any[]) => unknown> =
                 (F extends abstract new (...args: any[]) => unknown ? never : F) | Annotation<F>;
             export type ModuleList = string | Injectable<Callback>;",
        ),
    ]);
    let start = member(module(&bindings, "fixture.sdk.Runtime"), "start");
    assert_eq!(start["return_type"], "fixture.sdk.Services[std.js.Object]");
    let modules = start["parameters"][0]["type"].as_str().unwrap();
    assert!(modules.starts_with("std.js.Array["), "{modules}");
    for alternative in ["JsString", "VariadicCallable", "Annotation"] {
        assert!(modules.contains(alternative), "{modules}");
    }
    assert_eq!(start["parameters"][0]["optional"], true);
    assert_eq!(start["partial"], Value::Null);
}

#[test]
fn variadic_tuple_aliases_pack_checked_slots_and_reexports_specialize_them() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "export type Recipe<T> = readonly [id: number, ...tokens: string[], factory: (data: T) => boolean];
         export type StringRecipe = Recipe<string>;
         export type Fixed = [x: string, y: boolean];
         export type Empty = [];
         export type Optional = [x?: string];
         export type Unresolved<T extends unknown[]> = [...T, boolean];",
    )]);
    let pack = member(module(&bindings, "fixture.sdk.Recipe"), "pack");
    assert_eq!(pack["kind"], "tuple_pack");
    assert_eq!(pack["arity"], 3);
    assert_eq!(pack["type_parameters"], serde_json::json!(["T"]));
    assert_eq!(pack["parameters"][1]["rest"], true);
    assert_eq!(
        pack["parameters"][1]["type"],
        "std.js.Array[std.js.String.JsString]"
    );
    let string_pack = member(module(&bindings, "fixture.sdk.StringRecipe"), "pack");
    assert_eq!(
        string_pack["parameters"][2]["type"],
        "(std.js.String.JsString) -> Bool"
    );
    assert_eq!(
        member(module(&bindings, "fixture.sdk.Empty"), "pack")["arity"],
        0
    );
    let fixed = std::fs::read_to_string(options.output.join("fixture/sdk/Fixed.terl")).unwrap();
    assert!(
        fixed.contains("{std.js.String.JsString, Bool}") || fixed.contains("{JsString, Bool}"),
        "{fixed}"
    );
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "fixture.sdk.Unresolved"
            && entry["reason"] == "ts_bindgen.unsupported_tuple_shape"));
    assert!(!bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["module"] == "fixture.sdk.Optional"));
}

#[test]
fn callable_tuple_bounds_are_preserved_through_alias_specialization() {
    let (_root, options, bindings) = fixture(&[(
        "Root.d.ts",
        "type JsonValue = ReturnType<typeof JSON.parse>;
         export type Annotation<T extends (...args: JsonValue[]) => unknown> = [...string[], T];
         export type Fixed = Annotation<(value: string) => boolean>;
         export type StringsOnly<T extends (...args: string[]) => unknown> = [...string[], T];",
    )]);
    let pack = member(module(&bindings, "fixture.sdk.Annotation"), "pack");
    assert_eq!(pack["callable_bounds"], serde_json::json!(["T"]));
    let source =
        std::fs::read_to_string(options.output.join("fixture/sdk/Annotation.terl")).unwrap();
    assert!(
        source.contains("pub opaque type Annotation[+ T]"),
        "{source}"
    );
    assert!(source.contains("[std.js.Callable.Callable[T]]"), "{source}");
    let fixed = member(module(&bindings, "fixture.sdk.Fixed"), "pack");
    assert_eq!(
        fixed["callable_bounds"],
        serde_json::json!(["(std.js.String.JsString) -> Bool"])
    );
    assert_eq!(fixed["parameters"][1]["type"], fixed["callable_bounds"][0]);
    assert!(bindings["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["source"] == "fixture.sdk.StringsOnly"));
}

#[test]
fn shadowed_json_utility_does_not_prove_callable_bounds() {
    for declarations in [
        "declare const JSON: { parse(text: string): string };",
        "type ReturnType<T> = string;",
        "declare global { interface JSON { parse(text: string): string; } }",
    ] {
        let source = format!(
            "{declarations}
             type JsonValue = ReturnType<typeof JSON.parse>;
             export type Annotation<T extends (...args: JsonValue[]) => unknown> = [...string[], T];"
        );
        let (_, _, bindings) = fixture(&[("Root.d.ts", &source)]);
        assert!(bindings["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["source"] == "fixture.sdk.Annotation"));
    }
}
