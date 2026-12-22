#![forbid(unsafe_code)]
// AUTO-GENERATED NativeBoundary skeleton.
// Implement concrete native exports only after preserving this bridge contract.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

pub const SOURCE_MODULE: &str = "std.data.Json";
pub const NATIVE_MODULE: &str = "std_data_json_native_boundary";
pub const SCHEDULER: &str = "normal";

pub const FUNCTIONS: &[(&str, usize)] = &[
    ("encode", 1),
    ("null", 0),
    ("bool", 1),
    ("int", 1),
    ("float", 1),
    ("string", 1),
    ("array", 0),
    ("object", 0),
    ("push", 2),
    ("extend", 2),
    ("set", 3),
    ("put", 3),
    ("remove", 2),
    ("parse", 1),
    ("stringify", 1),
    ("to_string", 1),
    ("stringify_pretty", 1),
    ("get", 2),
    ("keys", 1),
    ("object_length", 1),
    ("required_fields", 4),
    ("required_field_rows", 4),
    ("required_field_rows_page", 6),
    ("string_field_rows", 2),
    ("nested_string_field_rows", 4),
    ("nested_string_field_rows_page", 6),
    ("string_object_rows", 2),
    ("length", 1),
    ("at", 2),
    ("as_string", 1),
    ("as_int", 1),
    ("as_float", 1),
    ("as_bool", 1),
    ("is_null", 1),
    ("get_string", 2),
    ("get_int", 2),
    ("get_float", 2),
    ("get_bool", 2),
    ("at_string", 2),
    ("at_int", 2),
    ("at_float", 2),
    ("at_bool", 2),
];

pub const OPERATIONS: &[(&str, &str, usize)] = &[
    ("encode", "std.data.json.encode", 1),
    ("null", "std.data.json.null", 0),
    ("bool", "std.data.json.bool", 1),
    ("int", "std.data.json.int", 1),
    ("float", "std.data.json.float", 1),
    ("string", "std.data.json.string", 1),
    ("array", "std.data.json.array", 0),
    ("object", "std.data.json.object", 0),
    ("push", "std.data.json.array_push", 2),
    ("extend", "std.data.json.array_extend", 2),
    ("set", "std.data.json.array_set", 3),
    ("put", "std.data.json.object_put", 3),
    ("remove", "std.data.json.object_remove", 2),
    ("parse", "std.data.json.parse", 1),
    ("stringify", "std.data.json.stringify", 1),
    ("to_string", "std.data.json.to_string", 1),
    ("stringify_pretty", "std.data.json.stringify_pretty", 1),
    ("get", "std.data.json.get", 2),
    ("keys", "std.data.json.keys", 1),
    ("object_length", "std.data.json.object_length", 1),
    ("required_fields", "std.data.json.required_fields", 4),
    ("required_field_rows", "std.data.json.required_field_rows", 4),
    ("required_field_rows_page", "std.data.json.required_field_rows_page", 6),
    ("string_field_rows", "std.data.json.string_field_rows", 2),
    ("nested_string_field_rows", "std.data.json.nested_string_field_rows", 4),
    ("nested_string_field_rows_page", "std.data.json.nested_string_field_rows_page", 6),
    ("string_object_rows", "std.data.json.string_object_rows", 2),
    ("length", "std.data.json.length", 1),
    ("at", "std.data.json.at", 2),
    ("as_string", "std.data.json.as_string", 1),
    ("as_int", "std.data.json.as_int", 1),
    ("as_float", "std.data.json.as_float", 1),
    ("as_bool", "std.data.json.as_bool", 1),
    ("is_null", "std.data.json.is_null", 1),
    ("get_string", "std.data.json.get_string", 2),
    ("get_int", "std.data.json.get_int", 2),
    ("get_float", "std.data.json.get_float", 2),
    ("get_bool", "std.data.json.get_bool", 2),
    ("at_string", "std.data.json.at_string", 2),
    ("at_int", "std.data.json.at_int", 2),
    ("at_float", "std.data.json.at_float", 2),
    ("at_bool", "std.data.json.at_bool", 2),
];

pub const DEFAULT_CREDIT_WINDOW: usize = 32;

// Rust owns native resources. VM/Terlan terms should hold only opaque handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBoundaryHandle {
    pub id: u64,
    pub generation: u64,
    pub type_name: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBoundaryError {
    pub code: &'static str,
    pub message: String,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NativeBoundaryValue {
    Unit,
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Handle(NativeBoundaryHandle),
    OptionalText(Option<String>),
    OptionalHandle(Option<NativeBoundaryHandle>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeBoundaryReply {
    pub request_id: u64,
    pub result: Result<NativeBoundaryValue, NativeBoundaryError>,
    pub credits: usize,
}

pub struct NativeBoundaryWorker {
    tx: Sender<NativeBoundaryCommand>,
    join: Option<JoinHandle<()>>,
    credit_window: usize,
}

enum NativeBoundaryCommand {
    Register { request_id: u64, type_name: &'static str, reply: Sender<NativeBoundaryReply> },
    Call { request_id: u64, operation: &'static str, args: Vec<NativeBoundaryValue>, reply: Sender<NativeBoundaryReply> },
    Dispose { request_id: u64, handle: NativeBoundaryHandle, reply: Sender<NativeBoundaryReply> },
    Stop,
}

impl NativeBoundaryWorker {
    pub fn start(credit_window: usize) -> Self {
        let credit_window = credit_window.max(1);
        let (tx, rx) = mpsc::channel();
        let join = thread::spawn(move || worker_loop(rx, credit_window));
        Self { tx, join: Some(join), credit_window }
    }

    pub fn credit_window(&self) -> usize {
        self.credit_window
    }

    pub fn register_resource(&self, request_id: u64, type_name: &'static str) -> NativeBoundaryReply {
        let (reply, rx) = mpsc::channel();
        self.send_and_recv(NativeBoundaryCommand::Register { request_id, type_name, reply }, request_id, rx)
    }

    pub fn call(&self, request_id: u64, operation: &'static str, args: Vec<NativeBoundaryValue>) -> NativeBoundaryReply {
        let (reply, rx) = mpsc::channel();
        self.send_and_recv(NativeBoundaryCommand::Call { request_id, operation, args, reply }, request_id, rx)
    }

    pub fn dispose(&self, request_id: u64, handle: NativeBoundaryHandle) -> NativeBoundaryReply {
        let (reply, rx) = mpsc::channel();
        self.send_and_recv(NativeBoundaryCommand::Dispose { request_id, handle, reply }, request_id, rx)
    }

    pub fn request_stop(&self) {
        let _ = self.tx.send(NativeBoundaryCommand::Stop);
    }

    pub fn stop(mut self) {
        self.request_stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    fn send_and_recv(&self, command: NativeBoundaryCommand, request_id: u64, rx: Receiver<NativeBoundaryReply>) -> NativeBoundaryReply {
        if self.tx.send(command).is_err() {
            return native_error_reply(request_id, "native_worker_stopped", "native worker is not accepting requests", 0);
        }
        rx.recv().unwrap_or_else(|_| native_error_reply(request_id, "native_worker_stopped", "native worker stopped before replying", 0))
    }
}

impl Drop for NativeBoundaryWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(NativeBoundaryCommand::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResourceState {
    generation: u64,
    type_name: &'static str,
}

fn worker_loop(rx: Receiver<NativeBoundaryCommand>, credit_window: usize) {
    let mut next_id = 1_u64;
    let mut resources = HashMap::<u64, ResourceState>::new();
    while let Ok(command) = rx.recv() {
        match command {
            NativeBoundaryCommand::Register { request_id, type_name, reply } => {
                let id = next_id;
                next_id += 1;
                let handle = NativeBoundaryHandle { id, generation: 1, type_name };
                resources.insert(id, ResourceState { generation: handle.generation, type_name });
                let _ = reply.send(NativeBoundaryReply { request_id, result: Ok(NativeBoundaryValue::Handle(handle)), credits: credit_window });
            }
            NativeBoundaryCommand::Call { request_id, operation, args, reply } => {
                let result = match validate_args(&resources, &args) {
                    Ok(()) => match operation {
                        "std.data.json.encode" => native_unimplemented_operation(operation),
                        "std.data.json.null" => native_unimplemented_operation(operation),
                        "std.data.json.bool" => native_unimplemented_operation(operation),
                        "std.data.json.int" => native_unimplemented_operation(operation),
                        "std.data.json.float" => native_unimplemented_operation(operation),
                        "std.data.json.string" => native_unimplemented_operation(operation),
                        "std.data.json.array" => native_unimplemented_operation(operation),
                        "std.data.json.object" => native_unimplemented_operation(operation),
                        "std.data.json.array_push" => native_unimplemented_operation(operation),
                        "std.data.json.array_extend" => native_unimplemented_operation(operation),
                        "std.data.json.array_set" => native_unimplemented_operation(operation),
                        "std.data.json.object_put" => native_unimplemented_operation(operation),
                        "std.data.json.object_remove" => native_unimplemented_operation(operation),
                        "std.data.json.parse" => native_unimplemented_operation(operation),
                        "std.data.json.stringify" => native_unimplemented_operation(operation),
                        "std.data.json.to_string" => native_unimplemented_operation(operation),
                        "std.data.json.stringify_pretty" => native_unimplemented_operation(operation),
                        "std.data.json.get" => native_unimplemented_operation(operation),
                        "std.data.json.keys" => native_unimplemented_operation(operation),
                        "std.data.json.object_length" => native_unimplemented_operation(operation),
                        "std.data.json.required_fields" => native_unimplemented_operation(operation),
                        "std.data.json.required_field_rows" => native_unimplemented_operation(operation),
                        "std.data.json.required_field_rows_page" => native_unimplemented_operation(operation),
                        "std.data.json.string_field_rows" => native_unimplemented_operation(operation),
                        "std.data.json.nested_string_field_rows" => native_unimplemented_operation(operation),
                        "std.data.json.nested_string_field_rows_page" => native_unimplemented_operation(operation),
                        "std.data.json.string_object_rows" => native_unimplemented_operation(operation),
                        "std.data.json.length" => native_unimplemented_operation(operation),
                        "std.data.json.at" => native_unimplemented_operation(operation),
                        "std.data.json.as_string" => native_unimplemented_operation(operation),
                        "std.data.json.as_int" => native_unimplemented_operation(operation),
                        "std.data.json.as_float" => native_unimplemented_operation(operation),
                        "std.data.json.as_bool" => native_unimplemented_operation(operation),
                        "std.data.json.is_null" => native_unimplemented_operation(operation),
                        "std.data.json.get_string" => native_unimplemented_operation(operation),
                        "std.data.json.get_int" => native_unimplemented_operation(operation),
                        "std.data.json.get_float" => native_unimplemented_operation(operation),
                        "std.data.json.get_bool" => native_unimplemented_operation(operation),
                        "std.data.json.at_string" => native_unimplemented_operation(operation),
                        "std.data.json.at_int" => native_unimplemented_operation(operation),
                        "std.data.json.at_float" => native_unimplemented_operation(operation),
                        "std.data.json.at_bool" => native_unimplemented_operation(operation),
                        _ => native_unknown_operation(operation),
                    },
                    Err(err) => Err(err),
                };
                let _ = reply.send(NativeBoundaryReply { request_id, result, credits: credit_window });
            }
            NativeBoundaryCommand::Dispose { request_id, handle, reply } => {
                let result = match validate_handle(&resources, &handle) {
                    Ok(()) => {
                        resources.remove(&handle.id);
                        Ok(NativeBoundaryValue::Unit)
                    }
                    Err(err) => Err(err),
                };
                let _ = reply.send(NativeBoundaryReply { request_id, result, credits: credit_window });
            }
            NativeBoundaryCommand::Stop => break,
        }
    }
}

fn native_unimplemented_operation(operation: &'static str) -> Result<NativeBoundaryValue, NativeBoundaryError> {
    Err(NativeBoundaryError { code: "native_operation_unimplemented", message: format!("native operation {} is declared but not implemented", operation), offset: 0 })
}

fn native_unknown_operation(operation: &'static str) -> Result<NativeBoundaryValue, NativeBoundaryError> {
    Err(NativeBoundaryError { code: "native_operation_unknown", message: format!("native operation {} is not declared in this adapter", operation), offset: 0 })
}

fn validate_args(resources: &HashMap<u64, ResourceState>, args: &[NativeBoundaryValue]) -> Result<(), NativeBoundaryError> {
    for arg in args {
        validate_value_arg(resources, arg)?;
    }
    Ok(())
}

fn validate_value_arg(resources: &HashMap<u64, ResourceState>, arg: &NativeBoundaryValue) -> Result<(), NativeBoundaryError> {
    match arg {
        NativeBoundaryValue::Handle(handle) => validate_handle(resources, handle),
        NativeBoundaryValue::OptionalHandle(Some(handle)) => validate_handle(resources, handle),
        _ => Ok(()),
    }
}

fn validate_handle(resources: &HashMap<u64, ResourceState>, handle: &NativeBoundaryHandle) -> Result<(), NativeBoundaryError> {
    match resources.get(&handle.id) {
        Some(resource) if resource.generation == handle.generation && resource.type_name == handle.type_name => Ok(()),
        _ => Err(NativeBoundaryError { code: "stale_native_handle", message: format!("native handle {} generation {} is not live", handle.id, handle.generation), offset: 0 }),
    }
}

fn native_error_reply(request_id: u64, code: &'static str, message: &str, credits: usize) -> NativeBoundaryReply {
    NativeBoundaryReply { request_id, result: Err(NativeBoundaryError { code, message: message.to_string(), offset: 0 }), credits }
}
