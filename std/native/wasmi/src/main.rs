//! Optional single-request WebAssembly process. The caller selects the
//! content ID and ABI exports. The guest has no imports or start function.
use sha1::{Digest, Sha1};
use std::{
    env,
    error::Error,
    fs::File,
    io::{self, Read, Write},
    process::ExitCode,
};
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MIB: usize = 1 << 20;

fn bounded(input: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("input exceeds byte limit".into());
    }
    Ok(bytes)
}

fn snapshot(input: impl Read, expected: &str) -> Result<Vec<u8>> {
    let bytes = bounded(input, 16 * MIB)?;
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", bytes.len()));
    hash.update(&bytes);
    if format!("{:x}", hash.finalize()) != expected {
        return Err("module does not match the pinned Git blob".into());
    }
    Ok(bytes)
}

fn invoke(bytes: &[u8], alloc: &str, entry: &str, request: &[u8]) -> Result<String> {
    let engine = Engine::new(Config::default().consume_fuel(true));
    let module = Module::new(&engine, bytes)?;
    if module.imports().next().is_some() {
        return Err("WebAssembly imports are disabled".into());
    }
    let limits = StoreLimitsBuilder::new()
        .memory_size(64 * MIB)
        .memories(1)
        .tables(1)
        .table_elements(65536)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|limits| limits);
    store.set_fuel(100_000_000)?;
    let instance = Linker::new(&engine)
        .instantiate(&mut store, &module)?
        .ensure_no_start(&mut store)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or("missing exported memory")?;
    let input = instance.get_typed_func::<u32, u32>(&store, alloc)?;
    let run = instance.get_typed_func::<(), u64>(&store, entry)?;
    let offset = input.call(&mut store, request.len().try_into()?)?;
    memory.write(&mut store, offset as usize, request)?;
    let packed = run.call(&mut store, ())?;
    let len = packed as u32 as usize;
    if !(1..=MIB).contains(&len) {
        return Err("invalid response length".into());
    }
    let mut response = vec![0; len];
    memory.read(&store, (packed >> 32) as usize, &mut response)?;
    Ok(String::from_utf8(response)?)
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [path, oid, alloc, entry] = args.as_slice() else {
        return Err("expected module, Git blob ID, allocation and entry exports".into());
    };
    let module = snapshot(File::open(path)?, oid)?;
    let request = bounded(io::stdin().lock(), 2 * MIB)?;
    let output = invoke(&module, alloc, entry, &request)?;
    io::stdout().lock().write_all(output.as_bytes())?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exactly_one_bounded_git_snapshot() {
        let empty = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
        assert_eq!(snapshot(&b""[..], empty).unwrap(), b"");
        assert!(snapshot(&b"x"[..], empty).is_err());
        assert_eq!(bounded(&b"ab"[..], 2).unwrap(), b"ab");
        assert!(bounded(&b"abc"[..], 2).is_err());
    }

    // Two functions with the ABI used by the adapter. The first returns
    // address zero. The second returns the supplied i64 expression.
    fn guest(expression: &[u8], pages: &[u8]) -> Vec<u8> {
        fn section(bytes: &mut Vec<u8>, id: u8, data: &[u8]) {
            bytes.extend([id, data.len() as u8]);
            bytes.extend(data);
        }
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        section(&mut bytes, 1, &[2, 96, 1, 127, 1, 127, 96, 0, 1, 126]);
        section(&mut bytes, 3, &[2, 0, 1]);
        section(&mut bytes, 5, &[&[1, 0][..], pages].concat());
        section(
            &mut bytes,
            7,
            b"\x03\x06memory\x02\x00\x01a\x00\x00\x01b\x00\x01",
        );
        let mut code = vec![2, 4, 0, 65, 0, 11, expression.len() as u8 + 2, 0];
        code.extend(expression);
        code.push(11);
        section(&mut bytes, 10, &code);
        bytes
    }

    #[test]
    fn bounds_the_request_and_validates_guest_replies() {
        let module = guest(&[66, 2], &[1]);
        assert_eq!(invoke(&module, "a", "b", b"ok").unwrap(), "ok");
        assert!(invoke(&module, "a", "b", &[255]).is_err());
        assert!(invoke(&module, "a", "b", &vec![0; 65537]).is_err());
        assert!(invoke(&module, "a", "absent", b"").is_err());
        for expr in [&[66, 0][..], &[66, 127], &[66, 0x81, 0x80, 4]] {
            assert!(invoke(&guest(expr, &[1]), "a", "b", b"").is_err());
        }
    }

    #[test]
    fn rejects_imports_start_functions_excess_memory_and_unbounded_loops() {
        let imported = b"\0asm\x01\0\0\0\x02\x08\x01\x01x\x01y\x02\0\x01";
        assert!(invoke(imported, "a", "b", b"")
            .unwrap_err()
            .to_string()
            .contains("imports"));
        let start =
            b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0\x08\x01\0\x0a\x04\x01\x02\0\x0b";
        assert!(invoke(start, "a", "b", b"")
            .unwrap_err()
            .to_string()
            .contains("start"));
        assert!(invoke(&guest(&[66, 1], &[0x81, 8]), "a", "b", b"").is_err());
        let looping = guest(&[3, 64, 12, 0, 11, 66, 1], &[1]);
        assert!(invoke(&looping, "a", "b", b"")
            .unwrap_err()
            .to_string()
            .contains("fuel"));
    }
}
