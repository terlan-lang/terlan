//! Stable actor I/O transition tags and the operands carried by each frame.

/// Actor-owned TCP operations. Tags 67 through 70, 72 and 73 remain retired.
#[derive(Clone, Copy)]
#[repr(i64)]
pub(crate) enum Operation {
    TcpListen = 74,
    TcpListenWithBacklog = 75,
    TcpAccept = 76,
    TcpConnect = 77,
    TcpSend = 78,
    TcpReceive = 79,
    TcpClose = 80,
    TcpCloseListener = 81,
    TcpLocalPort = 82,
}

/// Wire types are part of the transition contract, including handle ownership.
pub(crate) enum Argument {
    Managed(&'static str),
    Handle(&'static str),
    Text,
    Bytes,
    Int,
}

impl Operation {
    pub(crate) const fn from_tag(tag: i64) -> Option<Self> {
        match tag {
            74 => Some(Self::TcpListen),
            75 => Some(Self::TcpListenWithBacklog),
            76 => Some(Self::TcpAccept),
            77 => Some(Self::TcpConnect),
            78 => Some(Self::TcpSend),
            79 => Some(Self::TcpReceive),
            80 => Some(Self::TcpClose),
            81 => Some(Self::TcpCloseListener),
            82 => Some(Self::TcpLocalPort),
            _ => None,
        }
    }

    pub(crate) const CAPABILITY: &'static str = "network";

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::TcpListen => "std.vm.tcp.listen",
            Self::TcpListenWithBacklog => "std.vm.tcp.listen_with_backlog",
            Self::TcpAccept => "std.vm.tcp.accept",
            Self::TcpConnect => "std.vm.tcp.connect",
            Self::TcpSend => "std.vm.tcp.send",
            Self::TcpReceive => "std.vm.tcp.receive",
            Self::TcpClose => "std.vm.tcp.close",
            Self::TcpCloseListener => "std.vm.tcp.close_listener",
            Self::TcpLocalPort => "std.vm.tcp.local_port",
        }
    }

    pub(crate) const fn arguments(self) -> &'static [Argument] {
        use Argument::{Bytes, Handle, Int, Managed, Text};
        const LISTENER: Argument = Handle("Named(std.vm.Tcp.TcpListener)");
        const SOCKET: Argument = Handle("Named(std.vm.Tcp.TcpSocket)");
        const TIMEOUT: Argument = Managed("Named(std.vm.Timeout.Timeout)");
        match self {
            Self::TcpListen => &[Text],
            Self::TcpListenWithBacklog => &[Text, Int],
            Self::TcpAccept => &[LISTENER, TIMEOUT],
            Self::TcpConnect => &[Text, Int, TIMEOUT],
            Self::TcpSend => &[SOCKET, Bytes],
            Self::TcpReceive => &[SOCKET, Int, TIMEOUT],
            Self::TcpClose => &[SOCKET],
            Self::TcpCloseListener => &[LISTENER],
            Self::TcpLocalPort => &[LISTENER],
        }
    }
}
