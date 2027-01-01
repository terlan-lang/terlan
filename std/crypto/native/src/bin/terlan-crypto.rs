//! Grant-scoped bridge to the package's string-based crypto bindings.
#![forbid(unsafe_code)]

use base64::{Engine, engine::general_purpose::STANDARD};
use std::io;
use std::process::ExitCode;
use terlan_crypto_native::{AEAD_OPEN, AEAD_SEAL, AEAD_VALID_KEY, PASSWORD_HASH, PASSWORD_VERIFY};
use terlan_runtime_abi::NativeValue;
use transport::{Direction, Limits};

// Use the same framing source as generated package workers.
#[path = "../../../../../crates/terlan/src/runtime/vm/package_native_helper/transport.rs"]
mod transport;

const LIMITS: Limits = Limits {
    frame: 1 << 20,
    transfer: 16 << 20,
};

fn text(encoded: &str) -> Option<String> {
    let bytes = STANDARD.decode(encoded).ok()?;
    if bytes.len() > LIMITS.transfer {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn invoke(line: &str) -> Option<(u64, String)> {
    let mut parts = line.split(' ');
    if parts.next()? != "call" {
        return None;
    }
    let serial = parts.next()?.parse::<u64>().ok()?;
    let op = text(parts.next()?)?;
    let binding = [
        AEAD_VALID_KEY,
        AEAD_SEAL,
        AEAD_OPEN,
        PASSWORD_HASH,
        PASSWORD_VERIFY,
    ]
    .into_iter()
    .find(|b| b.operation == op)?;
    let mut args = Vec::with_capacity(binding.arity);
    for _ in 0..binding.arity {
        args.push(NativeValue::String(text(
            parts.next()?.strip_prefix("s:")?,
        )?));
    }
    if parts.next().is_some() || serial == 0 {
        return None;
    }
    let result = match (binding.invoke)(&args).ok()? {
        NativeValue::Bool(v) => format!("bool {v}"),
        NativeValue::String(v) => format!("string {}", STANDARD.encode(v)),
        NativeValue::Record { name, fields } if name == "None" && fields.is_empty() => {
            "none".into()
        }
        NativeValue::Record { name, fields } if name == "Some" => {
            let [(key, NativeValue::String(v))] = fields.as_slice() else {
                return None;
            };
            if key != "value" {
                return None;
            }
            if v.is_empty() {
                "some_string".into()
            } else {
                format!("some_string {}", STANDARD.encode(v))
            }
        }
        _ => return None,
    };
    Some((serial, format!("reply {serial} 1 ok_{result}")))
}

fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(line) = transport::read_message(&mut input, Direction::Call, None, LIMITS)? {
        let (id, reply) = invoke(&line).ok_or(io::ErrorKind::InvalidData)?;
        transport::write_message(&mut output, &reply, id, Direction::Reply, LIMITS)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    // Never write arguments or provider diagnostics to stderr.
    if run().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
