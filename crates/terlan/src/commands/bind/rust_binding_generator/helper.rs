//! Executable NativeBoundary helper generation for projected Rust APIs.

use std::collections::BTreeMap;

use super::inventory::{
    RustAdapterType, RustApiInventory, RustBinding, RustParameter, RustParameterPass,
};

/// Renders a bounded helper that owns opaque Rust values and dispatches calls.
pub(super) fn render(
    operation_namespace: &str,
    inventory: &RustApiInventory,
) -> Result<String, String> {
    let resources = resources(inventory);
    let variants = resources
        .iter()
        .map(|(name, path)| format!("    {}({path}),", variant(name)))
        .collect::<Vec<_>>()
        .join("\n");
    let arms = inventory
        .bindings
        .iter()
        .map(|binding| render_arm(operation_namespace, binding))
        .collect::<Result<Vec<_>, _>>()?
        .join("\n");
    Ok(TEMPLATE
        .replace("@VARIANTS@", &variants)
        .replace("@ARMS@", &arms)
        .replace(
            "@TRANSPORT_MAIN@",
            crate::commands::bind::native_helper_transport::MAIN,
        )
        .replace(
            "@TRANSPORT_SOURCE@",
            crate::commands::bind::native_helper_transport::SOURCE,
        )
        .replace(
            "@MAX_FRAME_BYTES@",
            &crate::runtime::native_boundary::adapter_abi::PUBLIC_ADAPTER_MAX_FRAME_BYTES
                .to_string(),
        )
        .replace(
            "@MAX_TRANSFER_BYTES@",
            &crate::runtime::native_boundary::adapter_abi::PUBLIC_ADAPTER_MAX_TRANSFER_BYTES
                .to_string(),
        ))
}

fn resources(inventory: &RustApiInventory) -> BTreeMap<String, String> {
    let mut resources = BTreeMap::new();
    for binding in &inventory.bindings {
        if let (Some(name), Some(path)) = (&binding.receiver, &binding.receiver_rust_path) {
            resources.insert(name.clone(), path.clone());
        }
        for parameter in &binding.parameters {
            collect_resource(&parameter.adapter, &mut resources);
        }
        collect_resource(&binding.result_adapter, &mut resources);
    }
    resources
}

fn collect_resource(value: &RustAdapterType, resources: &mut BTreeMap<String, String>) {
    match value {
        RustAdapterType::Resource {
            rust_path,
            terlan_name,
        } => {
            resources.insert(terlan_name.clone(), rust_path.clone());
        }
        RustAdapterType::Result(value) => collect_resource(value, resources),
        _ => {}
    }
}

fn render_arm(operation_namespace: &str, binding: &RustBinding) -> Result<String, String> {
    let operation = format!(
        "{operation_namespace}.{}",
        binding.rust_path.replace("::", ".")
    );
    let receiver_offset = usize::from(binding.receiver.is_some());
    let mut patterns = Vec::new();
    if binding.receiver.is_some() {
        patterns.push("Arg::Handle(receiver)".to_string());
    }
    patterns.extend(
        binding
            .parameters
            .iter()
            .enumerate()
            .map(|(index, parameter)| argument_pattern(parameter, index + receiver_offset))
            .collect::<Result<Vec<_>, _>>()?,
    );

    let mut prepare = String::new();
    if let Some(receiver) = &binding.receiver {
        let variant = variant(receiver);
        let access = if binding.receiver_mutable {
            "live_mut"
        } else {
            "live"
        };
        prepare.push_str(&format!(
            "                let receiver_entry = match self.{access}(receiver, {receiver:?}) {{ Ok(value) => value, Err(error) => return error }};\n                let HandleValue::{variant}(receiver_value) = &{} receiver_entry.value else {{ return protocol_error(\"handle_type_mismatch\", {receiver:?}); }};\n",
            if binding.receiver_mutable { "mut" } else { "" }
        ));
    }
    for (index, parameter) in binding.parameters.iter().enumerate() {
        prepare.push_str(&prepare_parameter(parameter, index + receiver_offset)?);
    }

    let arguments = binding
        .parameters
        .iter()
        .enumerate()
        .map(|(index, parameter)| argument_expression(parameter, index + receiver_offset))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let call = if binding.receiver.is_some() {
        let method = binding
            .rust_path
            .rsplit("::")
            .next()
            .ok_or_else(|| format!("invalid Rust method path `{}`", binding.rust_path))?;
        format!("receiver_value.{method}({arguments})")
    } else {
        format!("{}({arguments})", binding.rust_path)
    };
    let result = render_result(&binding.result_adapter, "result")?;
    Ok(format!(
        "            {operation:?} => {{\n                let [{}] = request.args.as_slice() else {{ return protocol_error(\"invalid_arguments\", {operation:?}); }};\n{prepare}                let result = {call};\n{result}            }}",
        patterns.join(", ")
    ))
}

fn argument_pattern(parameter: &RustParameter, index: usize) -> Result<String, String> {
    let pattern = match &parameter.adapter {
        RustAdapterType::Bool => format!("Arg::Bool(arg_{index})"),
        RustAdapterType::Char => format!("Arg::String(arg_{index})"),
        RustAdapterType::Int(_) => format!("Arg::Int(arg_{index})"),
        RustAdapterType::IntList(_) => format!("Arg::Ints(arg_{index})"),
        RustAdapterType::Float(_) => format!("Arg::Float(arg_{index})"),
        RustAdapterType::String => format!("Arg::String(arg_{index})"),
        RustAdapterType::Resource { .. } => format!("Arg::Handle(arg_{index})"),
        value => return Err(format!("unsupported Rust helper argument {value:?}")),
    };
    Ok(pattern)
}

fn prepare_parameter(parameter: &RustParameter, index: usize) -> Result<String, String> {
    match (&parameter.adapter, parameter.pass) {
        (RustAdapterType::Int(rust), RustParameterPass::Copy) if rust != "i64" => Ok(format!(
            "                let arg_{index}_converted = match {rust}::try_from(*arg_{index}) {{ Ok(value) => value, Err(error) => return protocol_error(\"integer_range\", &error.to_string()) }};\n"
        )),
        (RustAdapterType::Resource { terlan_name, .. }, RustParameterPass::ResourceBorrowed) => {
            let variant = variant(terlan_name);
            Ok(format!(
                "                let arg_{index}_entry = match self.live(arg_{index}, {terlan_name:?}) {{ Ok(value) => value, Err(error) => return error }};\n                let HandleValue::{variant}(arg_{index}_value) = &arg_{index}_entry.value else {{ return protocol_error(\"handle_type_mismatch\", {terlan_name:?}); }};\n"
            ))
        }
        (RustAdapterType::IntList(rust), RustParameterPass::IntListBorrowed) => Ok(format!(
            "                let arg_{index}_converted = match arg_{index}.iter().map(|value| {rust}::try_from(*value)).collect::<Result<Vec<_>, _>>() {{ Ok(value) => value, Err(error) => return protocol_error(\"integer_range\", &error.to_string()) }};\n"
        )),
        (
            _,
            RustParameterPass::Copy
            | RustParameterPass::StringOwned
            | RustParameterPass::StringBorrowed,
        ) => Ok(String::new()),
        _ => Err(format!(
            "unsupported Rust helper parameter `{}`",
            parameter.name
        )),
    }
}

fn argument_expression(parameter: &RustParameter, index: usize) -> Result<String, String> {
    let expression = match (&parameter.adapter, parameter.pass) {
        (RustAdapterType::Bool, RustParameterPass::Copy) => format!("*arg_{index}"),
        (RustAdapterType::Char, RustParameterPass::Copy) => {
            format!(
                "match arg_{index}.chars().collect::<Vec<_>>().as_slice() {{ [value] => *value, _ => return protocol_error(\"invalid_argument\", \"expected one Unicode scalar\") }}"
            )
        }
        (RustAdapterType::Int(rust), RustParameterPass::Copy) if rust == "i64" => {
            format!("*arg_{index}")
        }
        (RustAdapterType::Int(_), RustParameterPass::Copy) => format!("arg_{index}_converted"),
        (RustAdapterType::Float(rust), RustParameterPass::Copy) if rust == "f32" => {
            format!("*arg_{index} as f32")
        }
        (RustAdapterType::Float(_), RustParameterPass::Copy) => format!("*arg_{index}"),
        (RustAdapterType::String, RustParameterPass::StringOwned) => {
            format!("arg_{index}.clone()")
        }
        (RustAdapterType::String, RustParameterPass::StringBorrowed) => {
            format!("arg_{index}.as_str()")
        }
        (RustAdapterType::Resource { .. }, RustParameterPass::ResourceBorrowed) => {
            format!("arg_{index}_value")
        }
        (RustAdapterType::IntList(_), RustParameterPass::IntListBorrowed) => {
            format!("arg_{index}_converted.as_slice()")
        }
        _ => {
            return Err(format!(
                "unsupported Rust helper parameter `{}`",
                parameter.name
            ));
        }
    };
    Ok(expression)
}

fn render_result(value: &RustAdapterType, expression: &str) -> Result<String, String> {
    match value {
        RustAdapterType::Result(ok) => {
            let success = render_success(ok, "value", "result_")?;
            Ok(format!(
                "                match {expression} {{\n                    Ok(value) => {{\n{success}                    }}\n                    Err(error) => format!(\"result_err {{}} {{}}\", STANDARD.encode(\"native_error\"), STANDARD.encode(error.to_string())),\n                }}\n"
            ))
        }
        value => render_success(value, expression, ""),
    }
}

fn render_success(
    value: &RustAdapterType,
    expression: &str,
    prefix: &str,
) -> Result<String, String> {
    let output = match value {
        RustAdapterType::Unit => format!(
            "                let _ = {expression};\n                \"{prefix}ok_unit\".to_string()\n"
        ),
        RustAdapterType::Bool => {
            format!("                format!(\"{prefix}ok_bool {{}}\", {expression})\n")
        }
        RustAdapterType::Char => format!(
            "                format!(\"{prefix}ok_string {{}}\", STANDARD.encode({expression}.to_string().as_bytes()))\n"
        ),
        RustAdapterType::Int(_) => format!(
            "                match i64::try_from({expression}) {{ Ok(value) => format!(\"{prefix}ok_int {{value}}\"), Err(error) => protocol_error(\"integer_range\", &error.to_string()) }}\n"
        ),
        RustAdapterType::IntList(_) => format!(
            "                match {expression}.iter().copied().map(i64::try_from).collect::<Result<Vec<_>, _>>() {{ Ok(values) => format!(\"{prefix}ok_ints {{}}\", values.iter().map(ToString::to_string).collect::<Vec<_>>().join(\",\")), Err(error) => protocol_error(\"integer_range\", &error.to_string()) }}\n"
        ),
        RustAdapterType::OptionalInt(_) => format!(
            "                match {expression} {{ Some(value) => match i64::try_from(value) {{ Ok(value) => format!(\"{prefix}ok_some_int {{value}}\"), Err(error) => protocol_error(\"integer_range\", &error.to_string()) }}, None => \"{prefix}ok_none\".to_string() }}\n"
        ),
        RustAdapterType::Float(_) => {
            format!("                format!(\"{prefix}ok_float {{}}\", {expression})\n")
        }
        RustAdapterType::String => format!(
            "                format!(\"{prefix}ok_string {{}}\", STANDARD.encode({expression}.as_bytes()))\n"
        ),
        RustAdapterType::Resource { terlan_name, .. } => {
            let variant = variant(terlan_name);
            format!(
                "                self.next_id += 1;\n                let id = self.next_id;\n                self.handles.insert(id, HandleEntry {{ generation: 1, type_name: {terlan_name:?}, value: HandleValue::{variant}({expression}) }});\n                format!(\"{prefix}ok_handle {{}} {{id}} 1 {{}}\", STANDARD.encode(self.owner.as_bytes()), STANDARD.encode({terlan_name:?}))\n"
            )
        }
        RustAdapterType::Result(_) => return Err("nested Rust Result is unsupported".into()),
    };
    Ok(output)
}

fn variant(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .collect()
}

const TEMPLATE: &str = r#"#![forbid(unsafe_code)]
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{self, Write};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

const MAX_ADAPTER_FRAME_BYTES: usize = @MAX_FRAME_BYTES@;
const MAX_ADAPTER_TRANSFER_BYTES: usize = @MAX_TRANSFER_BYTES@;

@TRANSPORT_MAIN@

struct Worker {
    owner: String,
    last_request_id: Option<u64>,
    next_id: u64,
    handles: HashMap<u64, HandleEntry>,
}

struct HandleEntry {
    generation: u64,
    type_name: &'static str,
    value: HandleValue,
}

enum HandleValue {
@VARIANTS@
}

#[derive(Clone)]
struct HandleArg {
    owner: String,
    id: u64,
    generation: u64,
    type_name: String,
}

enum Arg {
    Int(i64),
    Ints(Vec<i64>),
    Float(f64),
    Bool(bool),
    String(String),
    Handle(HandleArg),
}

struct Request {
    operation: String,
    args: Vec<Arg>,
}

impl Worker {
    fn new() -> Result<Self, getrandom::Error> {
        let mut owner = [0_u8; 32];
        getrandom::fill(&mut owner)?;
        Ok(Self {
            owner: STANDARD.encode(owner),
            last_request_id: None,
            next_id: 0,
            handles: HashMap::new(),
        })
    }

    fn execute_line(&mut self, line: &str) -> String {
        let Some(request_id) = request_id(line) else {
            return protocol_error("invalid_request", "request id is missing");
        };
        if self.last_request_id.is_some_and(|last| request_id <= last) {
            return format!("reply {request_id} 1 {}", protocol_error("request_not_monotonic", "request id was already completed"));
        }
        self.last_request_id = Some(request_id);
        let request = match parse_request(line) {
            Ok(request) => request,
            Err(error) => return format!("reply {request_id} 1 {error}"),
        };
        format!("reply {request_id} 1 {}", self.execute(request))
    }

    fn execute(&mut self, request: Request) -> String {
        match request.operation.as_str() {
@ARMS@
            _ => protocol_error("unknown_operation", &request.operation),
        }
    }

    fn validate(&self, handle: &HandleArg, expected: &str) -> Result<(), String> {
        if handle.owner != self.owner || handle.type_name != expected {
            return Err(protocol_error("handle_type_mismatch", expected));
        }
        match self.handles.get(&handle.id) {
            Some(entry) if entry.generation == handle.generation && entry.type_name == expected => Ok(()),
            _ => Err(protocol_error("stale_handle", expected)),
        }
    }

    fn live(&self, handle: &HandleArg, expected: &str) -> Result<&HandleEntry, String> {
        self.validate(handle, expected)?;
        Ok(self.handles.get(&handle.id).expect("validated handle"))
    }

    fn live_mut(&mut self, handle: &HandleArg, expected: &str) -> Result<&mut HandleEntry, String> {
        self.validate(handle, expected)?;
        Ok(self.handles.get_mut(&handle.id).expect("validated handle"))
    }
}

fn request_id(line: &str) -> Option<u64> {
    let mut fields = line.split_whitespace();
    (fields.next() == Some("call")).then(|| fields.next()?.parse().ok()).flatten()
}

fn parse_request(line: &str) -> Result<Request, String> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some("call") {
        return Err(protocol_error("invalid_request", "expected call request"));
    }
    fields.next().and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| protocol_error("invalid_request", "invalid request id"))?;
    let operation = decode_text(fields.next().ok_or_else(|| protocol_error("invalid_request", "missing operation"))?)?;
    let args = fields.map(parse_arg).collect::<Result<Vec<_>, _>>()?;
    Ok(Request { operation, args })
}

fn parse_arg(value: &str) -> Result<Arg, String> {
    if let Some(value) = value.strip_prefix("i:") {
        return value.parse().map(Arg::Int).map_err(|error: std::num::ParseIntError| protocol_error("invalid_argument", &error.to_string()));
    }
    if let Some(value) = value.strip_prefix("li:") {
        if value.is_empty() {
            return Ok(Arg::Ints(Vec::new()));
        }
        return value.split(',').map(|item| item.parse::<i64>())
            .collect::<Result<Vec<_>, _>>()
            .map(Arg::Ints)
            .map_err(|error| protocol_error("invalid_argument", &error.to_string()));
    }
    if value == "ls:" {
        return Ok(Arg::Ints(Vec::new()));
    }
    if let Some(value) = value.strip_prefix("f:") {
        return value.parse().map(Arg::Float).map_err(|error: std::num::ParseFloatError| protocol_error("invalid_argument", &error.to_string()));
    }
    if let Some(value) = value.strip_prefix("b:") {
        return value.parse().map(Arg::Bool).map_err(|error: std::str::ParseBoolError| protocol_error("invalid_argument", &error.to_string()));
    }
    if let Some(value) = value.strip_prefix("s:") {
        return decode_text(value).map(Arg::String);
    }
    if let Some(value) = value.strip_prefix("h:") {
        return parse_handle(value).map(Arg::Handle);
    }
    Err(protocol_error("invalid_argument", "unsupported argument encoding"))
}

fn parse_handle(value: &str) -> Result<HandleArg, String> {
    let fields = value.split(':').collect::<Vec<_>>();
    let [owner, id, generation, type_name] = fields.as_slice() else {
        return Err(protocol_error("invalid_argument", "malformed handle"));
    };
    Ok(HandleArg {
        owner: decode_text(owner)?,
        id: id.parse().map_err(|error: std::num::ParseIntError| protocol_error("invalid_argument", &error.to_string()))?,
        generation: generation.parse().map_err(|error: std::num::ParseIntError| protocol_error("invalid_argument", &error.to_string()))?,
        type_name: decode_text(type_name)?,
    })
}

fn decode_text(value: &str) -> Result<String, String> {
    let bytes = STANDARD.decode(value).map_err(|error| protocol_error("invalid_base64", &error.to_string()))?;
    String::from_utf8(bytes).map_err(|error| protocol_error("invalid_utf8", &error.to_string()))
}

fn protocol_error(code: &str, message: &str) -> String {
    format!("err {} {}", STANDARD.encode(code), STANDARD.encode(message))
}
"#;
