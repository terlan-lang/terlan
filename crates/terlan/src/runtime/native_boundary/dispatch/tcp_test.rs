use super::*;

fn bind(store: &mut ResourceStore, owner: u64) -> Bridge {
    let Some(Bridge::Record { name, fields }) = listen(store, owner, "127.0.0.1:0", 2).unwrap()
    else {
        panic!("missing listener");
    };
    assert_eq!(name, "Ok");
    fields.into_iter().next().unwrap().1
}

fn forever() -> Bridge {
    Bridge::Record {
        name: "Timeout".into(),
        fields: vec![(
            "milliseconds".into(),
            Bridge::Record {
                name: "None".into(),
                fields: vec![],
            },
        )],
    }
}

#[test]
fn pending_accept_requires_the_original_live_owner_on_every_attempt() {
    let mut store = ResourceStore::new();
    let mut progress = Progress::default();
    let args = [bind(&mut store, 10), forever()];
    let accept = |p: &mut Progress, s: &mut ResourceStore, owner| {
        p.attempt(s, owner, Operation::TcpAccept, &args, Waker::noop())
    };
    assert_eq!(accept(&mut progress, &mut store, 10).unwrap(), None);
    assert!(accept(&mut progress, &mut store, 11).is_err());
    let reactor = mio::Poll::new().unwrap();
    let watch = |p: &mut Progress, s: &ResourceStore, owner| {
        p.watch(
            s,
            owner,
            Operation::TcpAccept,
            &args,
            reactor.registry(),
            Some(Token(1)),
        )
    };
    assert!(watch(&mut progress, &store, 11).is_err());
    assert_eq!(store.dispose_owner(10), 1);
    let replacement = bind(&mut store, 10);
    assert!(accept(&mut progress, &mut store, 10).is_err());
    assert!(watch(&mut progress, &store, 10).is_err());
    assert!(progress
        .attempt(
            &mut store,
            10,
            Operation::TcpCloseListener,
            &args[..1],
            Waker::noop()
        )
        .is_err());
    assert!(progress
        .attempt(
            &mut store,
            10,
            Operation::TcpClose,
            std::slice::from_ref(&replacement),
            Waker::noop()
        )
        .is_err());
    assert_eq!(
        progress
            .attempt(
                &mut store,
                10,
                Operation::TcpCloseListener,
                &[replacement],
                Waker::noop()
            )
            .unwrap(),
        Some(Bridge::Unit)
    );
    assert_eq!(store.dispose_owner(10), 0);
}

#[test]
fn a_foreign_actor_cannot_read_write_or_close_a_connected_stream() {
    let mut store = ResourceStore::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    stream.set_nonblocking(true).unwrap();
    let handle = store
        .insert_for_owner(
            19,
            ResourceValue::TcpSocket(socket(TcpStream::from_std(stream))),
        )
        .unwrap();
    let mut progress = Progress::default();
    let request = [Bridge::Handle(handle), Bridge::Int(1), forever()];
    assert_eq!(
        progress
            .attempt(
                &mut store,
                19,
                Operation::TcpReceive,
                &request,
                Waker::noop()
            )
            .unwrap(),
        None
    );
    for (op, args) in [
        (
            Operation::TcpSend,
            vec![Bridge::Handle(handle), Bridge::Bytes(vec![42])],
        ),
        (Operation::TcpReceive, request.to_vec()),
        (Operation::TcpClose, vec![Bridge::Handle(handle)]),
    ] {
        assert!(progress
            .attempt(&mut store, 20, op, &args, Waker::noop())
            .is_err());
    }
    assert_eq!(store.dispose_owner(19), 1);
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    assert!(progress
        .attempt(
            &mut store,
            19,
            Operation::TcpReceive,
            &request,
            Waker::noop()
        )
        .is_err());
}

#[test]
fn expired_accept_rechecks_ownership_before_returning_a_timeout() {
    let mut store = ResourceStore::new();
    let timeout = Bridge::Record {
        name: "Timeout".into(),
        fields: vec![(
            "milliseconds".into(),
            Bridge::Record {
                name: "Some".into(),
                fields: vec![("value".into(), Bridge::Int(1))],
            },
        )],
    };
    let args = [bind(&mut store, 10), timeout];
    let mut progress = Progress {
        deadline: Some((Instant::now(), Duration::ZERO)),
        ..Progress::default()
    };
    let mut accept = |s: &mut ResourceStore, owner| {
        progress.attempt(s, owner, Operation::TcpAccept, &args, Waker::noop())
    };
    assert!(accept(&mut store, 11).is_err());
    assert_eq!(accept(&mut store, 10).unwrap(), Some(expired()));
    assert_eq!(store.dispose_owner(10), 1);
    assert!(accept(&mut store, 10).is_err());
}
