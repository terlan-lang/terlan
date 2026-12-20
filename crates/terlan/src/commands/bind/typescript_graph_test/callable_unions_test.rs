use super::*;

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
        for operation in ["install", "forwarded"] {
            assert_generated_bounds(&source, operation, &["std.js.Record.StringKeyed[T]"]);
        }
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
        assert_generated_bounds(&source, "set_from_", &["std.js.Record.StringKey[S, TKey]"]);
        let setter = generated_function(&source, "set_from_");
        assert_eq!(setter.generic_params, ["TKey"]);
        assert_eq!(setter.params.last().unwrap().annotation, "TKey");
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
    assert_generated_bounds(
        &generated,
        "read",
        &[
            "std.js.Record.FieldType[fixture.sdk.Settings, K, TFieldValue]",
            "std.js.Record.StringKey[fixture.sdk.Settings, K]",
        ],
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
        let file = options.output.join(alias["source"].as_str().unwrap());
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
