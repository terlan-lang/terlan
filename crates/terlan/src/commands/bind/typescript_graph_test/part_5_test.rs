use super::*;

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
        std::fs::read_to_string(options.output.join(local["source"].as_str().unwrap())).unwrap();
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
        std::fs::read_to_string(options.output.join(allowed["source"].as_str().unwrap())).unwrap();
    for alternative in [
        "import std.js.Callable.{AnyArguments, VariadicCallable}.",
        "fixture.sdk.Annotation[VariadicCallable[std.js.Callable.NeverArguments]]",
        "VariadicCallable[AnyArguments]",
        "std.js.Callable.VariadicConstructor[AnyArguments]",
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
    let interface = generated_interface(&source);
    assert!(interface.opaque_types.contains("Annotation"));
    assert_eq!(interface.type_params["Annotation"].len(), 1);
    assert_eq!(
        interface.type_params["Annotation"][0]
            .split_whitespace()
            .collect::<String>(),
        "+T"
    );
    assert_generated_bounds(&source, "pack", &["std.js.Callable[T]"]);
    let fixed = member(module(&bindings, "fixture.sdk.Fixed"), "pack");
    assert_eq!(
        fixed["callable_bounds"],
        serde_json::json!(["(std.js.String.JsString) -> Bool"])
    );
    assert_eq!(fixed["parameters"][1]["type"], fixed["callable_bounds"][0]);
    let fixed_source =
        std::fs::read_to_string(options.output.join("fixture/sdk/Fixed.terl")).unwrap();
    let declaration = generated_function(&fixed_source, "pack");
    assert!(declaration.generic_params.is_empty());
    assert_generated_bounds(&fixed_source, "pack", &[]);
    assert_eq!(
        crate::terlan_typeck::core_type_from_text(&declaration.params[1].annotation),
        crate::terlan_typeck::core_type_from_text("(std.js.String.JsString) -> Bool"),
    );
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
