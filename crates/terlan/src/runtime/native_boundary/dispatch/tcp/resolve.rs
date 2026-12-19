//! Numeric endpoints bypass DNS. Blocking host resolution is confined to a
//! bounded worker queue, with no socket handles or actor state in the worker.
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{mpsc, OnceLock};
use std::task::Waker;

type Reply = io::Result<Vec<SocketAddr>>;
struct Query {
    name: String,
    port: u16,
    reply: mpsc::Sender<Reply>,
    wake: Waker,
}

fn resolver() -> &'static io::Result<mpsc::SyncSender<Query>> {
    static QUEUE: OnceLock<io::Result<mpsc::SyncSender<Query>>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Query>(64);
        std::thread::Builder::new()
            .name("terlan-vm-dns".into())
            .spawn(move || {
                for query in receive {
                    let addresses = (query.name.as_str(), query.port)
                        .to_socket_addrs()
                        .map(|items| items.collect());
                    if query.reply.send(addresses).is_ok() {
                        query.wake.wake();
                    }
                }
            })?;
        Ok(send)
    })
}

pub(super) fn query(name: &str, port: u16, wake: &Waker) -> io::Result<mpsc::Receiver<Reply>> {
    let queue = resolver()
        .as_ref()
        .map_err(|e| io::Error::other(e.to_string()))?;
    let (reply, result) = mpsc::channel();
    queue
        .try_send(Query {
            name: name.into(),
            port,
            reply,
            wake: wake.clone(),
        })
        .map_err(|_| io::Error::other("TCP resolver queue unavailable"))?;
    Ok(result)
}
