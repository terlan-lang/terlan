//! Exercise the same child binding, file, and restart path used by the VM.
use super::*;
use std::fs;
use ReplValue::{Atom, Bytes, Int, List, Tuple};

fn identity() -> ReplValue {
    ReplValue::String("a1".repeat(32))
}

fn schema() -> ReplValue {
    Tuple(vec![ReplValue::String("inventory".into()), Int(2)])
}

fn state() -> ReplValue {
    record(
        "Inventory",
        vec![
            (
                "items",
                List(vec![Tuple(vec![Int(3), Atom("ready".into())])]),
            ),
            ("binary", Bytes(vec![0, 255].into())),
        ],
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    vm: VmSourceSupervision,
    processes: VmProcessTable,
    owner: VmProcessId,
    child: VmProcessId,
    policy: ReplValue,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snapshot.log");
        let mut vm = VmSourceSupervision::default();
        let mut processes = VmProcessTable::default();
        let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
        let policy = policy("one_for_one", 3, 100);
        let recovery = Tuple(vec![
            Atom("supervisor_recovery".into()),
            ReplValue::String(path.to_str().unwrap().into()),
            ReplValue::String("inventory".into()),
            Int(2),
            Int(8),
        ]);
        let child = vm
            .start(
                &mut processes,
                owner,
                &policy,
                &spec(1, 0, 0),
                Some(&recovery),
                VmProcessSource::new("fixture.Worker", "spawn_7", 0),
            )
            .unwrap();
        vm.take_ready().unwrap().unwrap();
        Self {
            _dir: dir,
            path,
            vm,
            processes,
            owner,
            child,
            policy,
        }
    }

    fn invoke(&self, op: &str, args: &[ReplValue]) -> Result<ReplValue, VmSupervisionError> {
        self.vm.persistence(self.child, op, args, &["ready".into()])
    }

    fn acquire(&self) -> ReplValue {
        let raw = self
            .invoke("persistence", &[self.policy.clone(), schema(), identity()])
            .unwrap();
        record("Persistence", vec![("binding", raw)])
    }

    fn save(
        &self,
        capability: &ReplValue,
        sequence: i64,
        value: ReplValue,
    ) -> Result<ReplValue, VmSupervisionError> {
        self.invoke(
            "typed_checkpoint",
            &[capability.clone(), Int(sequence), value, identity()],
        )
    }

    fn restore(&self, capability: &ReplValue) -> Result<ReplValue, VmSupervisionError> {
        self.invoke("typed_restore", &[capability.clone(), identity()])
    }
}

#[test]
fn restart_requires_fresh_binding_and_restores_typed_state() {
    let mut f = Fixture::new();
    let cap = f.acquire();
    assert!(
        matches!(f.restore(&cap).unwrap(), ReplValue::Record { name, fields } if name == "None" && fields.is_empty())
    );
    assert!(!f.path.exists());
    f.save(&cap, 41, state()).unwrap();
    let first = f.child;
    crash(
        &mut f.vm,
        &mut f.processes,
        &mut VmTimerTable::default(),
        first,
        0,
    );
    let restart = f.vm.take_ready().unwrap().unwrap();
    assert_eq!(restart.entry, 8);
    f.child = restart.pid;
    assert_ne!(first, f.child);
    assert!(f.restore(&cap).is_err());
    assert!(f
        .vm
        .persistence(first, "typed_restore", &[cap, identity()], &[])
        .is_err());
    let restored = f.restore(&f.acquire()).unwrap();
    assert!(matches!(&restored, ReplValue::Record { name, .. } if name == "Some"));
    let value = field(&restored, "value", 0).unwrap();
    assert_eq!(field(value, "state", 3).unwrap(), &state());
    assert_eq!(int(value, "sequence", 2).unwrap(), 41);
    assert_eq!(int(value, "version", 1).unwrap(), 2);
    assert_eq!(
        field(value, "schema", 0).unwrap(),
        &ReplValue::String("inventory".into())
    );
}

#[test]
fn typed_snapshot_cannot_be_reinterpreted_or_overwritten_as_bytes() {
    let f = Fixture::new();
    let cap = f.acquire();
    f.save(&cap, 41, state()).unwrap();
    let before = fs::read(&f.path).unwrap();
    let other = ReplValue::String("b2".repeat(32));
    assert!(f
        .invoke("persistence", &[f.policy.clone(), schema(), other.clone()])
        .is_err());
    assert!(f
        .invoke("typed_restore", &[cap.clone(), other.clone()])
        .is_err());
    assert!(f
        .invoke("typed_checkpoint", &[cap.clone(), Int(42), state(), other])
        .is_err());
    assert!(f.invoke("restore", &[]).is_err());
    for op in ["checkpoint", "append_event"] {
        assert!(f.invoke(op, &[Int(42), Bytes(vec![0].into())]).is_err());
    }
    assert_eq!(before, fs::read(&f.path).unwrap());
    f.restore(&cap).unwrap();
}

#[test]
fn byte_snapshot_cannot_be_adopted_as_typed_state() {
    let f = Fixture::new();
    let cap = f.acquire();
    f.invoke("checkpoint", &[Int(1), Bytes(vec![1].into())])
        .unwrap();
    assert!(f.restore(&cap).is_err());
    assert!(f.save(&cap, 2, state()).is_err());
    f.invoke("restore", &[]).unwrap();
}

#[test]
fn typed_admission_rejects_wrong_schema_policy_and_owner() {
    let f = Fixture::new();
    let args = [f.policy.clone(), schema(), identity()];
    assert!(f
        .vm
        .persistence(f.owner, "persistence", &args, &[])
        .is_err());
    for wrong in [
        [policy("one_for_all", 3, 100), schema(), identity()],
        [
            f.policy.clone(),
            Tuple(vec![ReplValue::String("inventory".into()), Int(3)]),
            identity(),
        ],
        [
            f.policy.clone(),
            Tuple(vec![ReplValue::String("other".into()), Int(2)]),
            identity(),
        ],
        [f.policy.clone(), schema(), ReplValue::String("bad".into())],
    ] {
        assert!(f.invoke("persistence", &wrong).is_err());
    }
    assert!(!f.path.exists());
}

#[test]
fn serialization_and_sequence_failures_leave_the_last_checkpoint_intact() {
    let f = Fixture::new();
    let cap = f.acquire();
    f.save(&cap, 41, state()).unwrap();
    let before = fs::read(&f.path).unwrap();
    assert!(f.save(&cap, 40, state()).is_err());
    for bad in [
        List(vec![Atom("unknown".into())]),
        record("Wrapper", vec![("$native_handle", Int(7))]),
        List(vec![Int(0); 65_536]),
        (0..128).fold(Int(0), |v, _| List(vec![v])),
    ] {
        assert!(f.save(&cap, 42, bad).is_err());
    }
    assert_eq!(before, fs::read(&f.path).unwrap());
    assert!(f
        .vm
        .persistence(f.child, "typed_restore", &[cap.clone(), identity()], &[])
        .is_err());
    f.restore(&cap).unwrap();
    f.save(&cap, 42, state()).unwrap();
}

#[test]
fn tampered_log_metadata_or_payload_cannot_restore() {
    let f = Fixture::new();
    let cap = f.acquire();
    f.save(&cap, 41, state()).unwrap();
    let log = fs::read_to_string(&f.path).unwrap();
    for index in [4, 5, 6] {
        let mut fields: Vec<_> = log.split('\t').map(str::to_owned).collect();
        if index == 6 {
            assert!(fields[index].starts_with("x:"));
            let new = if fields[index].ends_with('1') {
                "0"
            } else {
                "1"
            };
            let last = fields[index].len() - 1;
            fields[index].replace_range(last.., new);
        } else {
            fields[index] = "96".into();
        }
        fs::write(&f.path, fields.join("\t")).unwrap();
        let err = f.restore(&cap).unwrap_err();
        assert!(err.to_string().contains("checksum"), "{err}");
    }
}
