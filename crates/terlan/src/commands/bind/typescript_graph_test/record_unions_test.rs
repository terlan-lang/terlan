use super::*;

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
        for operation in ["from_kind_snapshot", "from_kind_subscribe"] {
            assert_generated_bounds(
                &source,
                operation,
                &["std.js.Record.StringKeyed[T]", "std.js.Record.RawValue[T]"],
            );
        }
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
        std::fs::read_to_string(options.output.join(cache["source"].as_str().unwrap())).unwrap();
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
            std::fs::read_to_string(options.output.join(output["source"].as_str().unwrap()))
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
