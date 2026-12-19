use super::*;
use crate::terlan_native_boundary::{
    dispatch::dispatch_with_resources_for_process_with_policy as dispatch,
    metadata::NativeBoundaryWorkerClass,
};

const ADMITTED: &[NativeBoundaryWorkerClass] = &[NativeBoundaryWorkerClass::LongRunningCancellable];

fn sleep_command() -> Bridge {
    Bridge::Record {
        name: "Command".into(),
        fields: vec![
            ("executable".into(), Bridge::Text("/bin/sleep".into())),
            (
                "arguments".into(),
                Bridge::List(vec![Bridge::Text("60".into())]),
            ),
            ("environment".into(), Bridge::List(vec![])),
        ],
    }
}

fn start(store: &mut ResourceStore) -> (Bridge, std::path::PathBuf) {
    let result = dispatch(
        store,
        11,
        &["process"],
        ADMITTED,
        "std.vm.port.open",
        &[sleep_command()],
    )
    .unwrap();
    let Bridge::Record { name, fields } = result else {
        panic!("expected result")
    };
    assert_eq!(name, "Ok");
    let Bridge::Handle(handle) = fields[0].1 else {
        panic!("expected port")
    };
    let ResourceValue::ProcessPort(port) = store.get_for_owner(handle, 11).unwrap() else {
        panic!("wrong resource")
    };
    let pid = port.0.lock().unwrap().child.id();
    let path = std::path::PathBuf::from(format!("/proc/{pid}"));
    assert!(path.exists());
    (Bridge::Handle(handle), path)
}

#[test]
fn owner_close_reaps_and_stale_handles_do_not_close_a_replacement() {
    let mut store = ResourceStore::default();
    let (port, child) = start(&mut store);
    let args = &[port];
    assert!(dispatch(
        &mut store,
        12,
        &["process"],
        ADMITTED,
        "std.vm.port.close",
        args
    )
    .is_err());
    assert!(child.exists());
    assert_eq!(
        dispatch(
            &mut store,
            11,
            &["process"],
            ADMITTED,
            "std.vm.port.close",
            args
        )
        .unwrap(),
        Bridge::Unit
    );
    assert!(!child.exists());
    let (_, replacement) = start(&mut store);
    assert!(dispatch(
        &mut store,
        11,
        &["process"],
        ADMITTED,
        "std.vm.port.close",
        args
    )
    .is_err());
    assert!(replacement.exists());
    assert_eq!(store.dispose_owner(11), 1);
    assert!(!replacement.exists());
}

#[test]
fn port_operations_require_process_admission_and_typed_arguments() {
    let mut store = ResourceStore::default();
    let command = &[sleep_command()];
    assert!(dispatch(&mut store, 11, &[], ADMITTED, "std.vm.port.open", command).is_err());
    assert!(dispatch(
        &mut store,
        11,
        &["process"],
        &[],
        "std.vm.port.open",
        command
    )
    .is_err());
    assert!(dispatch(
        &mut store,
        11,
        &["process"],
        ADMITTED,
        "std.vm.port.close",
        command
    )
    .is_err());
    assert_eq!(store.dispose_owner(11), 0);
}

#[test]
fn pending_io_checks_generation_and_owner_on_every_attempt() {
    let mut store = ResourceStore::default();
    let (port, child) = start(&mut store);
    let mut read = io::Progress::default();
    let timeout = Bridge::Record {
        name: "Timeout".into(),
        fields: vec![(
            "milliseconds".into(),
            Bridge::Record {
                name: "None".into(),
                fields: vec![],
            },
        )],
    };
    let args = [port.clone(), Bridge::Int(1), timeout];
    assert!(read.attempt(&store, 11, &args).unwrap().is_none());
    assert!(read.attempt(&store, 12, &args).is_err());
    let write = [port, Bridge::Bytes(vec![1])];
    assert!(dispatch(
        &mut store,
        12,
        &["process"],
        ADMITTED,
        "std.vm.port.write",
        &write
    )
    .is_err());
    assert!(dispatch(&mut store, 11, &[], ADMITTED, "std.vm.port.write", &write).is_err());
    assert!(dispatch(&mut store, 11, &["process"], &[], "std.vm.port.read", &args).is_err());
    assert_eq!(store.dispose_owner(11), 1);
    assert!(!child.exists());
    let (_, replacement) = start(&mut store);
    assert!(read.attempt(&store, 11, &args).is_err());
    assert!(dispatch(
        &mut store,
        11,
        &["process"],
        ADMITTED,
        "std.vm.port.write",
        &write
    )
    .is_err());
    assert!(replacement.exists());
    assert_eq!(store.dispose_owner(11), 1);
    assert!(!replacement.exists());
}
