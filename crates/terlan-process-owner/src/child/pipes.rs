//! Transfer the three pipe endpoints over an anonymous control socket. No
//! process-wide inheritable descriptors, filesystem rendezvous or proxy I/O.

use rustix::net::{
    recvmsg, sendmsg, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};

pub(super) fn send(
    control: &UnixStream,
    child: &mut Child,
    capture_stderr: bool,
) -> io::Result<()> {
    let (input, writer) = io::pipe()?;
    let (reader, output) = io::pipe()?;
    let error = if capture_stderr {
        let (reader, writer) = io::pipe()?;
        child.stderr = Some(OwnedFd::from(reader).into());
        OwnedFd::from(writer)
    } else {
        OwnedFd::from(std::fs::File::options().write(true).open("/dev/null")?)
    };
    let fds = [input.as_fd(), output.as_fd(), error.as_fd()];
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(3))];
    let mut message = SendAncillaryBuffer::new(&mut storage);
    if !message.push(SendAncillaryMessage::ScmRights(&fds))
        || sendmsg(
            control,
            &[IoSlice::new(&[1])],
            &mut message,
            SendFlags::NOSIGNAL,
        )? != 1
    {
        return Err(io::Error::other("cannot transfer command pipes"));
    }
    child.stdin = Some(OwnedFd::from(writer).into());
    child.stdout = Some(OwnedFd::from(reader).into());
    Ok(())
}

pub(super) fn receive(control: &UnixStream) -> io::Result<[Stdio; 3]> {
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(3))];
    let mut message = RecvAncillaryBuffer::new(&mut storage);
    let mut byte = [0];
    recvmsg(
        control,
        &mut [IoSliceMut::new(&mut byte)],
        &mut message,
        RecvFlags::CMSG_CLOEXEC,
    )?;
    if let Some(RecvAncillaryMessage::ScmRights(mut fds)) = message.drain().next() {
        if let (Some(input), Some(output), Some(error)) = (fds.next(), fds.next(), fds.next()) {
            return Ok([input.into(), output.into(), error.into()]);
        }
    }
    Err(io::Error::other("missing command pipes"))
}
