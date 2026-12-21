use super::*;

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
    use super::super::super::ts_parser_adapter::MethodProgram;
    use super::super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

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
    use super::super::super::ts_parser_adapter::{
        parse_ts_declaration_file, TsDeclaration, TypeProgram,
    };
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
        .push(super::super::super::ts_input_manifest::TsModuleExport {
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
    {
        let path = "fixture/sdk/Exports.terl";
        let source = std::fs::read_to_string(options.output.join(path)).unwrap();
        assert!(
            source.contains(concat!(
                " * Package export name.\n *\n",
                " * Parses a label.\n * @param label Optional input.\n */\n@compiler.intrinsic\npub interpret("
            )),
            "{path}"
        );
        assert!(
            source.contains(concat!(
                " * Compatibility name.\n *\n",
                " * Parses a label.\n * @param label Optional input.\n */\n@compiler.intrinsic\npub interpret_again("
            )),
            "{path}"
        );
        assert!(
            source.contains(" * The current snapshot.\n */\n@compiler.intrinsic\npub current("),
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
    assert!(snapshot
        .contains(" * Display text.\n */\n@compiler.intrinsic\npub (receiver: Snapshot) label("));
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
    let shape =
        super::super::super::ts_dom_module_mapping::record_shapes::runtime_value(&result).unwrap();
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
    for name in ["call", "call_without_options"] {
        assert_generated_bounds(
            &source,
            name,
            &[
                "std.js.Record.PropertyKeyed[T]",
                "std.js.Record.RawValue[T]",
            ],
        );
    }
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
