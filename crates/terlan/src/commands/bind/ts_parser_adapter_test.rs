use super::ts_parser_adapter::*;

#[test]
fn rest_and_optional_parameters_preserve_their_call_shape() {
    let parsed = parse_ts_declaration_file("interface Tokens { add(...tokens: string[]): void; toggle(token: string, force?: boolean): boolean; }").unwrap();
    let TsDeclaration::Interface(interface) = &parsed.declarations[0] else {
        panic!("interface")
    };
    let TsInterfaceMember::Method(add) = &interface.members[0] else {
        panic!("method")
    };
    assert_eq!(add.params.len(), 1);
    assert!(add.params[0].rest);
    assert_eq!(add.params[0].name, "tokens");
    let TsInterfaceMember::Method(toggle) = &interface.members[1] else {
        panic!("method")
    };
    assert_eq!(toggle.params.len(), 2);
    assert!(toggle.params[1].optional);
    assert!(!toggle.params[1].rest);
}
use super::ts_type_mapping::{TsPrimitiveType, TsTypeRef};

/// Verifies the committed DOM fixture parses into the neutral declaration model.
///
/// Inputs:
/// - `std/js/dom/fixtures/document.d.ts`.
///
/// Output:
/// - Test passes when Oxc accepts the fixture and the adapter extracts
///   `Document` plus `HTMLElement` interfaces.
///
/// Transformation:
/// - Pins T0.2 to real `.d.ts` parsing without introducing the public generator
///   command before T0.5.
#[test]
fn parses_committed_dom_fixture_interfaces() {
    let source = include_str!("../../../../../std/js/dom/fixtures/document.d.ts");

    let declarations = parse_ts_declaration_file(source).expect("fixture should parse");

    assert_eq!(declarations.declarations.len(), 2);
    assert_eq!(
        interface_names(&declarations),
        vec!["Document", "HTMLElement"]
    );
}

/// Verifies readonly properties are preserved by the adapter.
///
/// Inputs:
/// - `Document.title` from the committed DOM fixture.
///
/// Output:
/// - Test passes when `title` is readonly, non-optional, and typed as string.
///
/// Transformation:
/// - Proves interface property metadata survives the Oxc-to-neutral conversion.
#[test]
fn parses_dom_fixture_readonly_property() {
    let declarations = parse_ts_declaration_file(include_str!(
        "../../../../../std/js/dom/fixtures/document.d.ts"
    ))
    .expect("fixture should parse");
    let document = interface(&declarations, "Document");

    let property = property(document, "title");

    assert!(property.readonly);
    assert!(!property.optional);
    assert_eq!(property.ty, TsTypeRef::Primitive(TsPrimitiveType::String));
}

/// Verifies method parameters and nullable return types are preserved.
///
/// Inputs:
/// - `Document.getElementById` from the committed DOM fixture.
///
/// Output:
/// - Test passes when the parameter and `HTMLElement | null` return shape are
///   represented in the neutral model.
///
/// Transformation:
/// - Pins the first DOM method-contract shape before wrapper emission is added.
#[test]
fn parses_dom_fixture_method_signature() {
    let declarations = parse_ts_declaration_file(include_str!(
        "../../../../../std/js/dom/fixtures/document.d.ts"
    ))
    .expect("fixture should parse");
    let document = interface(&declarations, "Document");

    let method = method(document, "getElementById");

    assert_eq!(method.params.len(), 1);
    assert_eq!(method.params[0].name, "elementId");
    assert_eq!(
        method.params[0].ty,
        TsTypeRef::Primitive(TsPrimitiveType::String)
    );
    assert_eq!(
        method.return_type,
        TsTypeRef::Union(vec![
            TsTypeRef::Named("HTMLElement".to_string()),
            TsTypeRef::Null
        ])
    );
}

/// Verifies nullable mutable properties are preserved by the adapter.
///
/// Inputs:
/// - `HTMLElement.textContent` from the committed DOM fixture.
///
/// Output:
/// - Test passes when `textContent` is mutable and typed as `string | null`.
///
/// Transformation:
/// - Confirms nullable property typing is represented before Terlan `Option`
///   mapping is applied.
#[test]
fn parses_dom_fixture_nullable_property() {
    let declarations = parse_ts_declaration_file(include_str!(
        "../../../../../std/js/dom/fixtures/document.d.ts"
    ))
    .expect("fixture should parse");
    let element = interface(&declarations, "HTMLElement");

    let property = property(element, "textContent");

    assert!(!property.readonly);
    assert_eq!(
        property.ty,
        TsTypeRef::Union(vec![
            TsTypeRef::Primitive(TsPrimitiveType::String),
            TsTypeRef::Null
        ])
    );
}

/// Verifies Oxc parser diagnostics become stable adapter errors.
///
/// Inputs:
/// - Invalid TypeScript declaration text.
///
/// Output:
/// - Test passes when the adapter reports `ts_bindgen.parse_failed`.
///
/// Transformation:
/// - Keeps syntax failures distinct from supported-Oxc but unsupported-generator
///   shapes.
#[test]
fn reports_parse_failure_with_stable_reason() {
    let err = parse_ts_declaration_file("interface Broken { title: }")
        .expect_err("invalid TypeScript should fail");

    assert_eq!(err.reason, "ts_bindgen.parse_failed");
    assert!(!err.message.is_empty());
}

/// Verifies parser support for generic, callback, and record type shapes.
///
/// Inputs:
/// - Inline `.d.ts` source containing `Promise<string>`, a callback field, and
///   an object type literal.
///
/// Output:
/// - Test passes when all three shapes lower into the neutral mapper model.
///
/// Transformation:
/// - Pins the parser side of the T0.3 mapping contract without running the
///   public binding generator command.
#[test]
fn parses_generic_callback_and_record_type_shapes() {
    let declarations = parse_ts_declaration_file(
        r#"
        interface AsyncThing {
          ready: Promise<string>;
          onReady: (value: string) => void;
          meta: { id: string; count?: number };
        }
        "#,
    )
    .expect("inline declarations should parse");
    let async_thing = interface(&declarations, "AsyncThing");

    assert_eq!(
        property(async_thing, "ready").ty,
        TsTypeRef::Generic {
            name: "Promise".to_string(),
            args: vec![TsTypeRef::Primitive(TsPrimitiveType::String)]
        }
    );
    assert_eq!(
        property(async_thing, "onReady").ty,
        TsTypeRef::Callback {
            params: vec![TsTypeRef::Primitive(TsPrimitiveType::String)],
            return_type: Box::new(TsTypeRef::Primitive(TsPrimitiveType::Void))
        }
    );
    assert_eq!(
        property(async_thing, "meta").ty,
        TsTypeRef::Record(vec![
            super::ts_type_mapping::TsRecordField {
                private_symbol: false,
                name: "id".to_string(),
                optional: false,
                readonly: false,
                ty: TsTypeRef::Primitive(TsPrimitiveType::String),
            },
            super::ts_type_mapping::TsRecordField {
                private_symbol: false,
                name: "count".to_string(),
                optional: true,
                readonly: false,
                ty: TsTypeRef::Primitive(TsPrimitiveType::Number),
            },
        ])
    );
}

/// Verifies unsupported top-level declarations retain concrete source names.
///
/// Inputs:
/// - Inline `.d.ts` source with named variable, function, class, enum, and
///   empty namespace declarations.
///
/// Output:
/// - Test passes when skip rows use declaration names instead of coarse kind
///   buckets.
///
/// Transformation:
/// - Pins generated skip-manifest provenance for broad TypeScript standard
///   library generation.
#[test]
fn labels_named_unsupported_top_level_declarations() {
    let declarations = parse_ts_declaration_file(
        r#"
        declare var MapConstructor: MapConstructor;
        declare function parseInt(value: string): number;
        declare class URLSearchParams {}
        declare enum ReadyState { Done }
        declare namespace Intl {}
        "#,
    )
    .expect("unsupported declarations should become skip rows");

    let skipped = unsupported_sources(&declarations);

    assert_eq!(
        skipped,
        vec!["MapConstructor", "parseInt", "ReadyState", "Intl"]
    );
    assert!(interface_names(&declarations).contains(&"URLSearchParams".into()));
}

/// Verifies unsupported imports keep unique source labels.
///
/// Inputs:
/// - Inline `.d.ts` source with two TypeScript imports.
///
/// Output:
/// - Test passes when import skips include the module specifier instead of a
///   duplicate coarse `import` bucket.
///
/// Transformation:
/// - Keeps generated skip manifests stable and auditable for real namespace
///   files that contain many import declarations.
#[test]
fn labels_unsupported_imports_by_source_specifier() {
    let declarations = parse_ts_declaration_file(
        r#"
        import type { Angular as TAngular } from "./angular.ts";
        import type { Scope as TScope } from "./core/scope/scope.ts";
        "#,
    )
    .expect("unsupported imports should become skip rows");

    let skipped = unsupported_sources(&declarations);

    assert_eq!(
        skipped,
        vec!["import:./angular.ts", "import:./core/scope/scope.ts"]
    );
}

/// Verifies TypeScript type aliases become neutral declarations.
///
/// Inputs:
/// - Inline `.d.ts` source with a generic alias.
///
/// Output:
/// - Test passes when the alias name, type parameter, and target type are
///   preserved.
///
/// Transformation:
/// - Pins the `.d.ts` alias path used by generated namespace facades.
#[test]
fn parses_type_alias_declarations() {
    let declarations =
        parse_ts_declaration_file("type Box<T> = Promise<T>;").expect("type alias should parse");
    let alias = type_alias(&declarations, "Box");

    assert_eq!(alias.namespace, "");
    assert_eq!(alias.type_params, vec!["T"]);
    assert_eq!(
        alias.ty,
        TsTypeRef::Generic {
            name: "Promise".to_string(),
            args: vec![TsTypeRef::Named("T".to_string())]
        }
    );
}

/// Verifies Angular-style global namespace aliases are parsed.
///
/// Inputs:
/// - Inline `.d.ts` source with `declare global { export namespace ng { ... } }`.
///
/// Output:
/// - Test passes when aliases under `ng` carry the namespace and target type.
///
/// Transformation:
/// - Uses the real Angular namespace declaration shape as the contract for
///   generated Terlan type facades.
#[test]
fn parses_exported_global_namespace_type_aliases() {
    let declarations = parse_ts_declaration_file(
        r#"
        declare global {
          export namespace ng {
            type Angular = TAngular;
            type HttpPromise<T> = Promise<T>;
          }
        }
        "#,
    )
    .expect("global namespace aliases should parse");

    let angular = type_alias(&declarations, "Angular");
    let http_promise = type_alias(&declarations, "HttpPromise");

    assert_eq!(angular.namespace, "ng");
    assert_eq!(angular.ty, TsTypeRef::Named("TAngular".to_string()));
    assert_eq!(http_promise.namespace, "ng");
    assert_eq!(http_promise.type_params, vec!["T"]);
    assert_eq!(
        http_promise.ty,
        TsTypeRef::Generic {
            name: "Promise".to_string(),
            args: vec![TsTypeRef::Named("T".to_string())]
        }
    );
}

/// Verifies complex top-level variable declarations stay conservative.
///
/// Inputs:
/// - Inline `.d.ts` source with one multi-binding variable declaration.
///
/// Output:
/// - Test passes when the adapter keeps the stable coarse `variable` label.
///
/// Transformation:
/// - Avoids assigning one misleading source symbol to unsupported declarations
///   that contain multiple source bindings.
#[test]
fn labels_multi_binding_top_level_variables_conservatively() {
    let declarations = parse_ts_declaration_file("declare var first: string, second: string;")
        .expect("unsupported variables should become skip rows");

    assert_eq!(unsupported_sources(&declarations), vec!["variable"]);
}

/// Verifies leading TypeScript JSDoc is preserved by the neutral model.
///
/// Inputs:
/// - Inline `.d.ts` source with interface, property, and method JSDoc blocks.
///
/// Output:
/// - Test passes when generated declarations carry normalized doc bodies.
///
/// Transformation:
/// - Uses Oxc comment attachment metadata so docs remain tied to the parsed
///   TypeScript declaration rather than recovered by ad hoc string matching.
#[test]
fn preserves_leading_jsdoc_for_interfaces_and_members() {
    let declarations = parse_ts_declaration_file(
        r#"
        /** Extra introduction. */
        /**
         * Stores values by key.
         *
         * @example
         * ```ts
         * if (ready) {
         *   dictionary.get("key");
         * }
         * ```
         */
        export interface Dictionary {
          /**
           * Number of stored values.
           * @returns the current size.
           */
          readonly size: number;
          /**
           * Reads one value.
           * @param key lookup key.
           * @returns the associated value.
           */
          get(key: string): string | undefined;
        }
        /** Alternate declaration. */
        export default interface DefaultDictionary {}
        declare namespace examples {
          /** Text without leading stars.
            A continuation.
              Indented example.
          */
          export type Key = string;
        }
        "#,
    )
    .expect("documented declarations should parse");
    let dictionary = interface(&declarations, "Dictionary");

    assert_eq!(
        dictionary.doc.as_deref(),
        Some(concat!(
            "Extra introduction.\n\n",
            "Stores values by key.\n\n",
            "@example\n```ts\nif (ready) {\n  dictionary.get(\"key\");\n}\n```"
        ))
    );
    assert_eq!(
        property(dictionary, "size").doc.as_deref(),
        Some("Number of stored values.\n@returns the current size.")
    );
    assert_eq!(
        method(dictionary, "get").doc.as_deref(),
        Some("Reads one value.\n@param key lookup key.\n@returns the associated value.")
    );
    assert_eq!(
        interface(&declarations, "DefaultDictionary").doc.as_deref(),
        Some("Alternate declaration.")
    );
    let key = declarations
        .declarations
        .iter()
        .find_map(|declaration| match declaration {
            TsDeclaration::TypeAlias(alias) if alias.name == "Key" => Some(alias),
            _ => None,
        })
        .expect("expected an exported namespace alias");
    assert_eq!(
        key.doc.as_deref(),
        Some("Text without leading stars.\nA continuation.\n  Indented example.")
    );
}

/// Returns interface names in declaration order.
///
/// Inputs:
/// - `declarations`: parsed neutral declaration file.
///
/// Output:
/// - Ordered interface names.
///
/// Transformation:
/// - Filters the current declaration enum into labels used by focused tests.
fn interface_names(declarations: &TsDeclarationFile) -> Vec<&str> {
    declarations
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(interface) => Some(interface.name.as_str()),
            TsDeclaration::TypeAlias(_) => None,
            TsDeclaration::Unsupported(_) => None,
        })
        .collect()
}

/// Returns unsupported top-level declaration source labels in source order.
///
/// Inputs:
/// - `declarations`: parsed neutral declaration file.
///
/// Output:
/// - Ordered unsupported source labels.
///
/// Transformation:
/// - Filters parser output into stable labels used by skip-manifest tests.
fn unsupported_sources(declarations: &TsDeclarationFile) -> Vec<&str> {
    declarations
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(_) => None,
            TsDeclaration::TypeAlias(_) => None,
            TsDeclaration::Unsupported(unsupported) => Some(unsupported.source.as_str()),
        })
        .collect()
}

/// Finds an interface by name.
///
/// Inputs:
/// - `declarations`: parsed neutral declaration file.
/// - `name`: interface name to find.
///
/// Output:
/// - Borrowed interface declaration.
///
/// Transformation:
/// - Panics in tests when the expected interface is absent.
fn interface<'a>(declarations: &'a TsDeclarationFile, name: &str) -> &'a TsInterfaceDeclaration {
    declarations
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(interface) => Some(interface),
            TsDeclaration::TypeAlias(_) => None,
            TsDeclaration::Unsupported(_) => None,
        })
        .find(|interface| interface.name == name)
        .unwrap_or_else(|| panic!("missing interface {name}"))
}

/// Finds a type alias by name.
///
/// Inputs:
/// - `declarations`: parsed neutral declaration file.
/// - `name`: alias name to find.
///
/// Output:
/// - Borrowed alias declaration.
///
/// Transformation:
/// - Panics in tests when the expected alias is absent.
fn type_alias<'a>(declarations: &'a TsDeclarationFile, name: &str) -> &'a TsTypeAliasDeclaration {
    declarations
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(_) => None,
            TsDeclaration::TypeAlias(alias) => Some(alias),
            TsDeclaration::Unsupported(_) => None,
        })
        .find(|alias| alias.name == name)
        .unwrap_or_else(|| panic!("missing type alias {name}"))
}

/// Finds a property by name.
///
/// Inputs:
/// - `interface`: parsed neutral interface.
/// - `name`: property name to find.
///
/// Output:
/// - Borrowed property declaration.
///
/// Transformation:
/// - Filters interface members and panics when the expected property is absent.
fn property<'a>(interface: &'a TsInterfaceDeclaration, name: &str) -> &'a TsPropertyDeclaration {
    interface
        .members
        .iter()
        .filter_map(|member| match member {
            TsInterfaceMember::Property(property) => Some(property),
            TsInterfaceMember::Method(_) => None,
            TsInterfaceMember::Unsupported(_) => None,
        })
        .find(|property| property.name == name)
        .unwrap_or_else(|| panic!("missing property {name}"))
}

#[test]
fn accessor_getters_are_properties_and_setters_are_explicitly_unsupported() {
    let declarations = parse_ts_declaration_file(
        "interface Element { get classList(): DOMTokenList; set classList(value: string); }",
    )
    .expect("parse accessors");
    let element = interface(&declarations, "Element");
    assert_eq!(
        property(element, "classList").ty,
        TsTypeRef::Named("DOMTokenList".into())
    );
    assert!(element
        .members
        .iter()
        .all(|member| !matches!(member, TsInterfaceMember::Method(_))));
    assert!(element.members.iter().any(|member| matches!(member, TsInterfaceMember::Unsupported(unsupported) if unsupported.reason == "ts_bindgen.unsupported_property_setter")));
}

/// Finds a method by name.
///
/// Inputs:
/// - `interface`: parsed neutral interface.
/// - `name`: method name to find.
///
/// Output:
/// - Borrowed method declaration.
///
/// Transformation:
/// - Filters interface members and panics when the expected method is absent.
fn method<'a>(interface: &'a TsInterfaceDeclaration, name: &str) -> &'a TsMethodDeclaration {
    interface
        .members
        .iter()
        .filter_map(|member| match member {
            TsInterfaceMember::Method(method) => Some(method),
            TsInterfaceMember::Property(_) => None,
            TsInterfaceMember::Unsupported(_) => None,
        })
        .find(|method| method.name == name)
        .unwrap_or_else(|| panic!("missing method {name}"))
}
