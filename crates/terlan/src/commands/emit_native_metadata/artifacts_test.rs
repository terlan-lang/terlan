use super::*;
use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Builds representative native metadata for artifact-rendering tests.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static NativeBoundary metadata with one native function signature.
///
/// Transformation:
/// - Constructs the smallest metadata object that exercises function-list
///   rendering and bridge skeleton generation.
fn sample_metadata() -> NativeMetadata {
    NativeMetadata {
        source_module: "app.Native".to_string(),
        native_module: "app_native_native_boundary".to_string(),
        scheduler: "dirty_cpu".to_string(),
        native_policy: NativePolicy::NativeBoundaryOptional,
        functions: vec![NativeFunctionSignature {
            name: "work".to_string(),
            arity: 1,
            operation: None,
        }],
    }
}

/// Creates a unique temporary directory for artifact emission tests.
///
/// Inputs:
/// - `name`: stable test label included in the directory name.
///
/// Output:
/// - Filesystem path that does not exist before the test uses it.
///
/// Transformation:
/// - Combines process id and current timestamp to avoid collisions across
///   parallel test execution.
fn temp_output_dir(name: &str) -> std::path::PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "terlan_native_boundary_{name}_{}_{}",
        std::process::id(),
        now
    ))
}

/// Returns the Rust-backed JSON std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.data.Json`.
///
/// Transformation:
/// - Embeds the real std module so metadata tests cover the release
///   contract instead of a synthetic duplicate.
fn json_std_source() -> &'static str {
    include_str!("../../../../../std/data/Json.terl")
}

fn hash_std_source() -> &'static str {
    include_str!("../../../../../std/crypto/Hash.terl")
}

fn ed25519_std_source() -> &'static str {
    include_str!("../../../../../std/crypto/Ed25519.terl")
}

fn platform_std_source() -> &'static str {
    include_str!("../../../../../std/system/Platform.terl")
}

/// Returns the Rust-backed Regex std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.regex.Regex`.
///
/// Transformation:
/// - Embeds the real std module so metadata tests cover every checked regex
///   operation, including aggregate line-match results used by validators.
fn regex_std_source() -> &'static str {
    include_str!("../../../../../std/regex/Regex.terl")
}

/// Returns the Rust-backed Base64 std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.encoding.Base64`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is
///   checked against the release-owned source.
fn base64_std_source() -> &'static str {
    include_str!("../../../../../std/encoding/Base64.terl")
}

/// Returns the Rust-backed Path std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.io.Path`.
///
/// Transformation:
/// - Embeds the real std module so receiver-method operation arities are
///   checked against the release-owned source.
fn path_std_source() -> &'static str {
    include_str!("../../../../../std/io/Path.terl")
}

/// Returns the Rust-backed URI std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.net.Uri`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is
///   checked against the release-owned source.
fn uri_std_source() -> &'static str {
    include_str!("../../../../../std/net/Uri.terl")
}

/// Returns the Rust-backed HTTP request std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.http.Request`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is checked
///   against the release-owned request helper source.
fn http_request_std_source() -> &'static str {
    include_str!("../../../../../std/http/Request.terl")
}

/// Returns the Rust-backed HTTP cookies std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.http.Cookies`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is checked
///   against the release-owned cookie helper source.
fn http_cookies_std_source() -> &'static str {
    include_str!("../../../../../std/http/Cookies.terl")
}

/// Returns the Rust-backed HTTP response std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.http.Response`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is checked
///   against the release-owned response helper source.
fn http_response_std_source() -> &'static str {
    include_str!("../../../../../std/http/Response.terl")
}

/// Returns the Rust-backed Postgres std source contract.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Static source text for `std.db.Postgres`.
///
/// Transformation:
/// - Embeds the real std module so NativeBoundary metadata extraction is checked
///   against the release-owned database helper source.
fn postgres_std_source() -> &'static str {
    include_str!("../../../../../std/db/Postgres.terl")
}

/// Asserts that metadata contains one native operation signature.
///
/// Inputs:
/// - `metadata`: extracted NativeBoundary metadata.
/// - `name`: expected Terlan function or method name.
/// - `arity`: expected backend arity, including receiver when present.
/// - `operation`: expected compiler-native operation id.
///
/// Output:
/// - Test assertion only.
///
/// Transformation:
/// - Converts expected parts into the same signature shape emitted by the
///   extractor and checks exact membership.
fn assert_operation(metadata: &NativeMetadata, name: &str, arity: usize, operation: &str) {
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: name.to_string(),
        arity,
        operation: Some(operation.to_string()),
    }));
}

#[test]
fn native_declaration_metadata_uses_the_same_inferred_and_explicit_keys_as_core() {
    let source = "module example.HTTPServer. pub opaque type Server. @compiler.native pub open(port: Int = 8080): Server. @compiler.native {external.server.length} pub (server: Server) len(): Int.";
    let metadata = extract_native_metadata(source, NativePolicy::NativeBoundaryOptional).unwrap();
    assert_operation(&metadata, "open", 1, "example.http_server.open");
    assert_operation(&metadata, "len", 1, "external.server.length");
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    for binding in metadata.functions {
        let function = core
            .functions
            .iter()
            .find(|function| function.name == binding.name && function.arity == binding.arity)
            .unwrap();
        assert_eq!(function.native_operation, binding.operation);
    }
}

#[test]
fn compiler_native_metadata_ignores_delimiters_inside_default_strings() {
    let source = r#"
module package.Options.

@compiler.native
pub csv(
    separator: String = ",",
    quote_char: String = "\"",
    suffix: String = "a)b"
): String.
"#;
    let metadata = extract_native_metadata(source, NativePolicy::NativeBoundaryOptional)
        .expect("native metadata");

    assert_operation(&metadata, "csv", 3, "package.options.csv");
}

/// Verifies noncanonical native-core blocks are not artifact inputs.
///
/// Inputs:
/// - Source text containing the older `native core module` block shape.
///
/// Output:
/// - Test assertion over the extraction error.
///
/// Transformation:
/// - Runs metadata extraction directly and confirms the command artifact
///   path requires canonical `@compiler.native` declarations.
#[test]
fn native_metadata_rejects_native_core_module_without_compiler_native_annotations() {
    let source = r#"module native_meta.

pub length[T](items: List[T]): Int ->
    0.

native core module NativeArray {
    #[native(normal)]
    length[T](items: List[T]): Int.
}
"#;
    let err = extract_native_metadata(source, NativePolicy::NativeBoundaryOptional)
        .expect_err("native core module should not be a CLI artifact input");

    assert!(err.contains("could not be parsed"));
}

#[test]
fn compiler_native_metadata_includes_private_helpers_not_comment_lookalikes() {
    let source = r#"module package.Parser.
// @compiler.native {fake.comment}
// pub fake(text: String): String.
@compiler.native
parts(text: String): Result[{String, Option[String]}, String].
pub parse(text: String): String -> text.
"#;
    let metadata = extract_native_metadata(source, NativePolicy::Pure).unwrap();
    assert_eq!(metadata.functions.len(), 1);
    assert_operation(&metadata, "parts", 1, "package.parser.parts");
}

/// Verifies compiler-native annotations produce NativeBoundary metadata.
///
/// Inputs:
/// - Real `std.data.Json` source text.
///
/// Output:
/// - Test assertions over extracted metadata.
///
/// Transformation:
/// - Extracts metadata from `@compiler.native` annotations, derives the
///   backend module name, and confirms receiver-method arities include the
///   receiver argument.
#[test]
fn compiler_native_metadata_extracts_std_json_operations() {
    let metadata =
        extract_native_metadata(json_std_source(), NativePolicy::Pure).expect("metadata");

    assert_eq!(metadata.source_module, "std.data.Json");
    assert_eq!(metadata.native_module, "std_data_json_native_boundary");
    assert_eq!(metadata.scheduler, "normal");
    assert_eq!(metadata.native_policy, NativePolicy::NativeBoundaryOptional);
    assert_eq!(metadata.functions.len(), 42);
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "to_string".to_string(),
        arity: 1,
        operation: Some("std.data.json.to_string".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "parse".to_string(),
        arity: 1,
        operation: Some("std.data.json.parse".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "get".to_string(),
        arity: 2,
        operation: Some("std.data.json.get".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "keys".to_string(),
        arity: 1,
        operation: Some("std.data.json.keys".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "length".to_string(),
        arity: 1,
        operation: Some("std.data.json.length".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "at".to_string(),
        arity: 2,
        operation: Some("std.data.json.at".to_string()),
    }));
    assert!(metadata.functions.contains(&NativeFunctionSignature {
        name: "is_null".to_string(),
        arity: 1,
        operation: Some("std.data.json.is_null".to_string()),
    }));
}

/// Verifies source overloads sharing one backend operation emit one native row.
///
/// Inputs:
/// - A tiny module with two same-name same-arity native overload declarations
///   mapped to the same operation id.
///
/// Output:
/// - Extracted metadata with one deduplicated operation signature.
///
/// Transformation:
/// - Exercises NativeBoundary metadata extraction before JSON/Rust rendering so
///   overloaded source APIs do not produce duplicate backend dispatch arms.
#[test]
fn compiler_native_metadata_deduplicates_identical_overload_operations() {
    let source = "\
module native.Dedupe.\n\
\n\
@compiler.native\n\
pub html(value: String, status: Int = 200): Response.\n\
\n\
@compiler.native\n\
pub html(value: Html, status: Int = 200): Response.\n\
";

    let metadata = extract_native_metadata(source, NativePolicy::Pure).expect("metadata");

    assert_eq!(
        metadata.functions,
        vec![NativeFunctionSignature {
            name: "html".to_string(),
            arity: 2,
            operation: Some("native.dedupe.html".to_string()),
        }]
    );
}

/// Verifies every Rust-backed std module enters NativeBoundary metadata.
///
/// Inputs:
/// - Real source contracts for JSON, Base64, Path, URI, and HTTP.
///
/// Output:
/// - Test assertions over derived module names and operation signatures.
///
/// Transformation:
/// - Extracts metadata from each release-owned source file and checks the
///   operation inventory expected by `std/RUST_BACKED_MANIFEST.tsv`.
#[test]
fn compiler_native_metadata_extracts_all_rust_backed_std_operations() {
    type Operation = (&'static str, usize, &'static str);
    type ModuleCase = (
        &'static str,
        &'static str,
        &'static str,
        usize,
        &'static [Operation],
    );
    let cases: [ModuleCase; 10] = [
        (
            "std.data.Json",
            json_std_source(),
            "std_data_json_native_boundary",
            42,
            &[
                ("encode", 1, "std.data.json.encode"),
                ("null", 0, "std.data.json.null"),
                ("bool", 1, "std.data.json.bool"),
                ("int", 1, "std.data.json.int"),
                ("float", 1, "std.data.json.float"),
                ("string", 1, "std.data.json.string"),
                ("array", 0, "std.data.json.array"),
                ("object", 0, "std.data.json.object"),
                ("push", 2, "std.data.json.array_push"),
                ("extend", 2, "std.data.json.array_extend"),
                ("set", 3, "std.data.json.array_set"),
                ("put", 3, "std.data.json.object_put"),
                ("remove", 2, "std.data.json.object_remove"),
                ("parse", 1, "std.data.json.parse"),
                ("stringify", 1, "std.data.json.stringify"),
                ("to_string", 1, "std.data.json.to_string"),
                ("stringify_pretty", 1, "std.data.json.stringify_pretty"),
                ("get", 2, "std.data.json.get"),
                ("keys", 1, "std.data.json.keys"),
                ("object_length", 1, "std.data.json.object_length"),
                ("required_fields", 4, "std.data.json.required_fields"),
                (
                    "required_field_rows",
                    4,
                    "std.data.json.required_field_rows",
                ),
                (
                    "required_field_rows_page",
                    6,
                    "std.data.json.required_field_rows_page",
                ),
                ("string_field_rows", 2, "std.data.json.string_field_rows"),
                (
                    "nested_string_field_rows",
                    4,
                    "std.data.json.nested_string_field_rows",
                ),
                (
                    "nested_string_field_rows_page",
                    6,
                    "std.data.json.nested_string_field_rows_page",
                ),
                ("string_object_rows", 2, "std.data.json.string_object_rows"),
                ("length", 1, "std.data.json.length"),
                ("at", 2, "std.data.json.at"),
                ("as_string", 1, "std.data.json.as_string"),
                ("as_int", 1, "std.data.json.as_int"),
                ("as_float", 1, "std.data.json.as_float"),
                ("as_bool", 1, "std.data.json.as_bool"),
                ("is_null", 1, "std.data.json.is_null"),
                ("get_string", 2, "std.data.json.get_string"),
                ("get_int", 2, "std.data.json.get_int"),
                ("get_float", 2, "std.data.json.get_float"),
                ("get_bool", 2, "std.data.json.get_bool"),
                ("at_string", 2, "std.data.json.at_string"),
                ("at_int", 2, "std.data.json.at_int"),
                ("at_float", 2, "std.data.json.at_float"),
                ("at_bool", 2, "std.data.json.at_bool"),
            ],
        ),
        (
            "std.crypto.Hash",
            hash_std_source(),
            "std_crypto_hash_native_boundary",
            7,
            &[
                ("hmac_sha256", 2, "std.crypto.hash.hmac_sha256"),
                (
                    "verify_hmac_sha256",
                    3,
                    "std.crypto.hash.verify_hmac_sha256",
                ),
                ("sha256", 1, "std.crypto.hash.sha256"),
                ("sha256_bytes", 1, "std.crypto.hash.sha256_bytes"),
                ("sha256_framed", 1, "std.crypto.hash.sha256_framed"),
                (
                    "sha256_domain_framed",
                    2,
                    "std.crypto.hash.sha256_domain_framed",
                ),
                (
                    "sha256_nul_separated",
                    1,
                    "std.crypto.hash.sha256_nul_separated",
                ),
            ],
        ),
        (
            "std.crypto.Ed25519",
            ed25519_std_source(),
            "std_crypto_ed25519_native_boundary",
            1,
            &[("verify", 3, "std.crypto.ed25519.verify")],
        ),
        (
            "std.system.Platform",
            platform_std_source(),
            "std_system_platform_native_boundary",
            1,
            &[("current", 0, "std.system.platform.current")],
        ),
        (
            "std.regex.Regex",
            regex_std_source(),
            "std_regex_regex_native_boundary",
            10,
            &[
                ("compile", 1, "std.regex.regex.compile"),
                ("is_match", 2, "std.regex.regex.is_match"),
                (
                    "matching_line_numbers",
                    2,
                    "std.regex.regex.matching_line_numbers",
                ),
                ("find", 2, "std.regex.regex.find"),
                ("find_all", 2, "std.regex.regex.find_all"),
                ("capture", 3, "std.regex.regex.capture"),
                ("named_capture", 3, "std.regex.regex.named_capture"),
                ("replace", 3, "std.regex.regex.replace"),
                ("split", 2, "std.regex.regex.split"),
                ("escape", 1, "std.regex.regex.escape"),
            ],
        ),
        (
            "std.encoding.Base64",
            base64_std_source(),
            "std_encoding_base64_native_boundary",
            9,
            &[
                ("encode", 1, "std.encoding.base64.encode"),
                ("decode_text", 1, "std.encoding.base64.decode_text"),
                ("encode_url", 1, "std.encoding.base64.encode_url"),
                ("decode_url_text", 1, "std.encoding.base64.decode_url_text"),
                ("encode_bytes", 1, "std.encoding.base64.encode_bytes"),
                (
                    "encode_url_unpadded_bytes",
                    1,
                    "std.encoding.base64.encode_url_unpadded_bytes",
                ),
                ("decode_octets", 1, "std.encoding.base64.decode_octets"),
                (
                    "encode_url_bytes",
                    1,
                    "std.encoding.base64.encode_url_bytes",
                ),
                (
                    "decode_url_octets",
                    1,
                    "std.encoding.base64.decode_url_octets",
                ),
            ],
        ),
        (
            "std.io.Path",
            path_std_source(),
            "std_io_path_native_boundary",
            10,
            &[
                ("from_string", 1, "std.io.path.from_string"),
                ("to_string", 1, "std.io.path.to_string"),
                ("join", 2, "std.io.path.join"),
                ("file_name", 1, "std.io.path.file_name"),
                ("extension", 1, "std.io.path.extension"),
                ("parent", 1, "std.io.path.parent"),
                ("is_absolute", 1, "std.io.path.is_absolute"),
                ("normalize", 1, "std.io.path.normalize"),
                ("starts_with", 2, "std.io.path.starts_with"),
                ("strip_prefix", 2, "std.io.path.strip_prefix"),
            ],
        ),
        (
            "std.net.Uri",
            uri_std_source(),
            "std_net_uri_native_boundary",
            2,
            &[
                ("parse_parts", 1, "std.net.uri.parse_parts"),
                ("query_pairs", 1, "std.net.uri.query_pairs"),
            ],
        ),
        (
            "std.http.Cookies",
            http_cookies_std_source(),
            "std_http_cookies_native_boundary",
            2,
            &[
                ("decode", 1, "std.http.cookies.decode"),
                ("encode", 9, "std.http.cookies.encode"),
            ],
        ),
        (
            "std.db.Postgres",
            postgres_std_source(),
            "std_db_postgres_native_boundary",
            12,
            &[
                ("connect", 1, "std.db.postgres.connect"),
                ("query", 3, "std.db.postgres.query"),
                ("query_one", 3, "std.db.postgres.query_one"),
                ("execute", 3, "std.db.postgres.execute"),
                ("batch_execute", 2, "std.db.postgres.batch_execute"),
                ("begin", 1, "std.db.postgres.begin"),
                ("commit", 1, "std.db.postgres.commit"),
                ("rollback", 1, "std.db.postgres.rollback"),
                ("string", 2, "std.db.postgres.string"),
                ("int", 2, "std.db.postgres.int"),
                ("bool", 2, "std.db.postgres.bool"),
                ("json", 2, "std.db.postgres.json"),
            ],
        ),
    ];

    for (source_module, source, native_module, operation_count, operations) in cases {
        let metadata = extract_native_metadata(source, NativePolicy::Pure).expect(source_module);
        assert_eq!(metadata.source_module, source_module);
        assert_eq!(metadata.native_module, native_module);
        assert_eq!(metadata.scheduler, "normal");
        assert_eq!(metadata.native_policy, NativePolicy::NativeBoundaryOptional);
        assert_eq!(metadata.functions.len(), operation_count, "{source_module}");
        for (name, arity, operation) in operations {
            assert_operation(&metadata, name, *arity, operation);
        }
    }
}

#[test]
fn source_owned_http_request_and_response_have_no_native_exports() {
    for source in [http_request_std_source(), http_response_std_source()] {
        let error = extract_native_metadata(source, NativePolicy::Pure)
            .expect_err("HTTP value operations must be source-owned");
        assert!(
            error.contains("missing @compiler.native declarations"),
            "{error}"
        );
    }
}

/// Verifies artifact emission works for compiler-native std modules.
///
/// Inputs:
/// - Real `std.data.Json` source text and a temporary output directory.
///
/// Output:
/// - Filesystem and metadata assertions.
///
/// Transformation:
/// - Emits NativeBoundary artifacts from compiler-native annotations and checks
///   that the generated JSON and Rust stub preserve operation ids.
#[test]
fn emit_native_artifacts_writes_compiler_native_std_files() {
    let out_dir = temp_output_dir("compiler_native_std");

    emit_native_artifacts(
        json_std_source(),
        &out_dir,
        NativePolicy::NativeBoundaryOptional,
        false,
    )
    .expect("compiler-native native boundary artifacts should emit");

    let metadata_path = out_dir.join("std.data.Json.native_boundary.json");
    let rust_stub_path = out_dir.join("std_data_json_native_boundary.native_boundary.rs");
    assert!(metadata_path.exists());
    assert!(rust_stub_path.exists());

    let metadata = fs::read_to_string(metadata_path).expect("read metadata");
    let rust_stub = fs::read_to_string(rust_stub_path).expect("read rust stub");
    assert!(metadata.contains("\"operation\": \"std.data.json.parse\""));
    assert!(rust_stub.contains("pub const OPERATIONS"));
    assert!(rust_stub.contains("(\"parse\", \"std.data.json.parse\", 1)"));
    assert!(rust_stub.contains("(\"get\", \"std.data.json.get\", 2)"));

    fs::remove_dir_all(out_dir).expect("remove emitted artifacts");
}

/// Serializes native metadata through serde-backed JSON generation.
///
/// Inputs:
/// - Native metadata containing string content with JSON-sensitive characters.
///
/// Output:
/// - Test passes when the emitted metadata parses as JSON and preserves the
///   original string values.
///
/// Transformation:
/// - Guards against regressions to hand-built JSON string interpolation in
///   NativeBoundary metadata.
#[test]
fn native_metadata_to_json_round_trips_escaped_strings() {
    let metadata = NativeMetadata {
        source_module: "std.data.Json\nSource".to_string(),
        native_module: "std.data.Json\"Native".to_string(),
        scheduler: "safe\\native".to_string(),
        native_policy: NativePolicy::NativeBoundaryOptional,
        functions: vec![NativeFunctionSignature {
            name: "parse\tvalue".to_string(),
            arity: 1,
            operation: Some("std.data.json.parse\u{0008}".to_string()),
        }],
    };

    let parsed: serde_json::Value =
        serde_json::from_str(&metadata.to_json()).expect("metadata json parses");

    assert_eq!(parsed["source_module"], "std.data.Json\nSource");
    assert_eq!(parsed["module"], "std.data.Json\"Native");
    assert_eq!(parsed["scheduler"], "safe\\native");
    assert_eq!(parsed["functions"][0]["name"], "parse\tvalue");
    assert_eq!(
        parsed["functions"][0]["operation"],
        "std.data.json.parse\u{0008}"
    );
}

/// Verifies the generated Rust NativeBoundary stub carries the bridge contract.
///
/// Inputs:
/// - Representative native metadata.
///
/// Output:
/// - Test assertions over generated source text.
///
/// Transformation:
/// - Renders the stub and checks for opaque handles, typed replies,
///   request ids, credit reporting, explicit disposal, and stale-handle
///   errors.
#[test]
fn native_boundary_rust_stub_contains_actor_bridge_contract() {
    let stub = emit_native_boundary_rust_stub(&sample_metadata());

    assert!(stub.contains("pub struct NativeBoundaryHandle"));
    assert!(stub.contains("pub struct NativeBoundaryReply"));
    assert!(stub.contains("pub struct NativeBoundaryWorker"));
    assert!(stub.contains("Text(String)"));
    assert!(stub.contains("Int(i64)"));
    assert!(stub.contains("Float(f64)"));
    assert!(stub.contains("Bool(bool)"));
    assert!(stub.contains("OptionalText(Option<String>)"));
    assert!(stub.contains("OptionalHandle(Option<NativeBoundaryHandle>)"));
    assert!(stub.contains("request_id: u64"));
    assert!(stub.contains("credits: usize"));
    assert!(stub.contains("offset: usize"));
    assert!(stub.contains("Register { request_id"));
    assert!(stub.contains("Call { request_id"));
    assert!(stub.contains("args: Vec<NativeBoundaryValue>"));
    assert!(stub.contains("validate_args(&resources, &args)"));
    assert!(stub.contains("NativeBoundaryValue::OptionalHandle(Some(handle))"));
    assert!(stub.contains("native_operation_unimplemented"));
    assert!(stub.contains("native_operation_unknown"));
    assert!(stub.contains("\"work\" => native_unimplemented_operation(operation)"));
    assert!(stub.contains("Dispose { request_id"));
    assert!(stub.contains("stale_native_handle"));
    assert!(stub.contains("DEFAULT_CREDIT_WINDOW"));
}

/// Verifies the generated Rust NativeBoundary stub passes unsafe-pattern checks.
///
/// Inputs:
/// - Representative native metadata.
///
/// Output:
/// - Test assertion over validator success.
///
/// Transformation:
/// - Renders the same stub used by artifact emission and runs the
///   conservative NativeBoundary unsafe-pattern scanner.
#[test]
fn native_boundary_rust_stub_satisfies_validator() {
    let stub = emit_native_boundary_rust_stub(&sample_metadata());

    validate_native_boundary_rust_stub(&stub).expect("generated stub should satisfy validator");
}

/// Verifies the generated Rust NativeBoundary stub compiles as a library.
///
/// Inputs:
/// - Representative native metadata and a temporary Rust source path.
///
/// Output:
/// - Test passes when `rustc` accepts the generated skeleton.
///
/// Transformation:
/// - Writes the generated stub to a temporary `.rs` file, compiles it with
///   an explicit crate name, and reports compiler stderr on failure.
#[test]
fn native_boundary_rust_stub_compiles_as_library() {
    let out_dir = temp_output_dir("native_boundary_rust_stub_compile");
    let stub_path = out_dir.join("native_boundary_stub.rs");
    let output_path = out_dir.join("native_boundary_stub.rlib");
    fs::create_dir_all(&out_dir).expect("create generated rustc test directory");
    fs::write(
        &stub_path,
        emit_native_boundary_rust_stub(&sample_metadata()),
    )
    .expect("write generated native boundary rust stub");

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| std::ffi::OsString::from("rustc"));
    let output = Command::new(rustc)
        .args([
            "--crate-type",
            "lib",
            "--crate-name",
            "native_boundary_stub_check",
        ])
        .arg(&stub_path)
        .arg("-o")
        .arg(&output_path)
        .output()
        .expect("run rustc for generated native boundary rust stub");

    assert!(
        output.status.success(),
        "rustc failed for generated NativeBoundary stub:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    fs::remove_dir_all(out_dir).expect("remove generated rustc test directory");
}

/// Verifies emitted NativeBoundary files use the neutral artifact names.
///
/// Inputs:
/// - Real `std.data.Json` source and a temporary output directory.
///
/// Output:
/// - Filesystem assertions only.
///
/// Transformation:
/// - Emits artifacts directly and confirms generated filenames no longer
///   expose the older NIF-specific `safe_nif` label.
#[test]
fn emit_native_artifacts_writes_native_boundary_filenames() {
    let out_dir = temp_output_dir("filenames");

    emit_native_artifacts(
        json_std_source(),
        &out_dir,
        NativePolicy::NativeBoundaryOptional,
        false,
    )
    .expect("native boundary artifacts should emit");

    assert!(out_dir.join("std.data.Json.native_boundary.json").exists());
    assert!(out_dir
        .join("std_data_json_native_boundary.native_boundary.rs")
        .exists());
    assert!(!out_dir.join("std.data.Json.safe_nif.json").exists());
    assert!(!out_dir
        .join("std_data_json_native_boundary.safe_nif.rs")
        .exists());

    fs::remove_dir_all(out_dir).expect("remove emitted artifacts");
}
