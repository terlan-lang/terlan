//! External process lifetime is tied to the opening actor and handle generation.
use super::{
    environment_field, text_field, text_list_field, Arc, Command, DispatchError, Mutex,
    NativeBoundaryValue, OwnedChild, Stdio,
};
use crate::terlan_native_boundary::{
    dispatch::{args::dispatch_resource_error, NativeBoundaryBridgeValue as Bridge},
    handle::NativeBoundaryHandle,
    resource::{ResourceStore, ResourceValue},
};

/// The last owner reaps the process group even on actor failure.
#[derive(Clone)]
pub struct ProcessPort(Arc<Mutex<ChildPipes>>);

pub(in super::super) mod io;

struct ChildPipes {
    child: OwnedChild,
    input: std::process::ChildStdin,
    output: std::process::ChildStdout,
}

impl ChildPipes {
    fn new(mut child: OwnedChild) -> std::io::Result<Self> {
        let input = child
            .take_stdin()
            .ok_or_else(|| std::io::Error::other("Missing port stdin"))?;
        let output = child
            .take_stdout()
            .ok_or_else(|| std::io::Error::other("Missing port stdout"))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            terlan_process_owner::pipe::set_nonblocking(&input)?;
            terlan_process_owner::pipe::set_nonblocking(&output)?;
        }
        Ok(Self {
            child,
            input,
            output,
        })
    }
}

impl PartialEq for ProcessPort {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ProcessPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProcessPort")
    }
}

fn failure(code: &str, message: String) -> Bridge {
    Bridge::Record {
        name: "Err".into(),
        fields: vec![(
            "reason".into(),
            Bridge::Record {
                name: "Error".into(),
                fields: vec![
                    ("code".into(), Bridge::Atom(code.into())),
                    ("message".into(), Bridge::Text(message)),
                ],
            },
        )],
    }
}

fn command(fields: &[(String, NativeBoundaryValue)]) -> Result<Command, (String, String)> {
    let executable = text_field(fields, "executable")?;
    let args = text_list_field(fields, "arguments", executable)?;
    let env = environment_field(fields, executable)?;
    if executable.is_empty()
        || executable.contains('\0')
        || args.iter().any(|arg| arg.contains('\0'))
        || env
            .iter()
            .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'))
    {
        return Err((
            "Invalid port command or environment".into(),
            executable.into(),
        ));
    }
    let mut command = Command::new(executable);
    command
        .args(args)
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(command)
}

pub(in super::super) fn open(
    store: &mut ResourceStore,
    owner: u64,
    args: &[NativeBoundaryValue],
) -> Result<Bridge, DispatchError> {
    let [NativeBoundaryValue::Record { fields, .. }] = args else {
        return Ok(failure("invalid_command", "Expected a port command".into()));
    };
    let command = match command(fields) {
        Ok(command) => command,
        Err((message, _)) => return Ok(failure("invalid_command", message)),
    };
    let child = match OwnedChild::spawn(command).and_then(ChildPipes::new) {
        Ok(child) => child,
        Err(error) => return Ok(failure("port_spawn_failed", error.to_string())),
    };
    let port = ProcessPort(Arc::new(Mutex::new(child)));
    let handle = store
        .insert_for_owner(owner, ResourceValue::ProcessPort(port))
        .map_err(dispatch_resource_error)?;
    Ok(Bridge::Record {
        name: "Ok".into(),
        fields: vec![("value".into(), Bridge::Handle(handle))],
    })
}

pub(in super::super) fn close(
    store: &mut ResourceStore,
    owner: u64,
    handle: NativeBoundaryHandle,
) -> Result<Bridge, DispatchError> {
    let ResourceValue::ProcessPort(port) = store
        .get_for_owner(handle, owner)
        .map_err(dispatch_resource_error)?
    else {
        return Err(DispatchError::new("port.kind", "Expected a port handle", 0));
    };
    port.0
        .lock()
        .map_err(|_| DispatchError::new("port.lock", "Port lock failed", 0))?
        .child
        .finish()
        .map_err(|error| DispatchError::new("port.close", error.to_string(), 0))?;
    store
        .dispose_for_owner(handle, owner)
        .map_err(dispatch_resource_error)?;
    Ok(Bridge::Unit)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "port_test.rs"]
mod tests;
