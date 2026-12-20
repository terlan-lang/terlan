use super::*;

#[test]
fn concrete_record_alias_preserves_object_evidence_without_a_type_binder() {
    let (_directory, options, bindings) = fixture(&[(
        "Root.d.ts",
        r#"
        export interface Options<T extends object> { component: T; }
        export type Fixed = Options<Record<string, unknown>>;
        "#,
    )]);
    for (name, subject, expected) in [
        (
            "fixture.sdk.Options",
            "T",
            &["std.js.Record.ObjectLike[T]"][..],
        ),
        (
            "fixture.sdk.Fixed",
            "std.js.Record[std.js.Unknown]",
            &[][..],
        ),
    ] {
        let output = module(&bindings, name);
        let constructor = member(output, "construct");
        assert_eq!(constructor["object_bounds"], serde_json::json!([subject]));
        assert_eq!(constructor["parameters"][0]["type"], subject);
        for (file, function) in [("source", "construct"), ("test", "construct_typechecks")] {
            let source =
                std::fs::read_to_string(options.output.join(output[file].as_str().unwrap()))
                    .unwrap();
            assert_generated_bounds(&source, function, expected);
            if expected.is_empty() {
                assert!(generated_function(&source, function)
                    .generic_params
                    .is_empty());
            }
        }
    }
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
    let program: super::super::super::ts_parser_adapter::MethodProgram =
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
    let program: super::super::super::ts_parser_adapter::MethodProgram = serde_json::from_value(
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
    let program: super::super::super::ts_parser_adapter::MethodProgram = serde_json::from_value(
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
    use super::super::super::ts_parser_adapter::{
        parse_ts_declaration_file, TsDeclaration, TypeProgram,
    };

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
    use super::super::super::ts_parser_adapter::{
        parse_ts_declaration_file, TsDeclaration, TypeProgram,
    };
    use super::super::super::ts_type_mapping::{TsPrimitiveType, TsTupleElement, TsTypeRef};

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
    use super::super::super::ts_parser_adapter::{
        parse_ts_declaration_file, TsDeclaration, TypeProgram,
    };
    use super::super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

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
    use super::super::super::ts_parser_adapter::{
        parse_ts_declaration_file, TsDeclaration, TypeProgram,
    };
    use super::super::super::ts_type_mapping::TsTypeRef;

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
    use super::super::super::ts_parser_adapter::TypeProgram;
    use super::super::super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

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
