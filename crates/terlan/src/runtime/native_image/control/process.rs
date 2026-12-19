//! Stable actor I/O transition tags and the operands carried by each frame.

/// Actor-affine process and network capabilities. Tag 71 belongs to targeted SQL.
#[derive(Clone, Copy)]
#[repr(i64)]
pub(crate) enum Operation {
    Stream = 67,
    Step = 68,
    Open = 69,
    Close = 70,
    Write = 72,
    Read = 73,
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
            67 => Some(Self::Stream),
            68 => Some(Self::Step),
            69 => Some(Self::Open),
            70 => Some(Self::Close),
            72 => Some(Self::Write),
            73 => Some(Self::Read),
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

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(crate) fn parked(tag: i64) -> Option<Self> {
        match Self::from_tag(tag)? {
            Self::Stream | Self::Step | Self::Open | Self::Close => None,
            operation => Some(operation),
        }
    }

    pub(crate) const fn capability(self) -> &'static str {
        match self {
            Self::Stream | Self::Step | Self::Open | Self::Close | Self::Read | Self::Write => {
                "process"
            }
            _ => "network",
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Stream => "std.system.process.open_stream",
            Self::Step => "std.system.process.stream_step",
            Self::Open => "std.vm.port.open",
            Self::Close => "std.vm.port.close",
            Self::Write => "std.vm.port.write",
            Self::Read => "std.vm.port.read",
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
        const PORT: Argument = Handle("Named(std.vm.Port.Port)");
        match self {
            Self::Stream => &[Managed("Named(std.system.Process.StreamRequest)")],
            Self::Step => &[Managed("Named(std.system.Process.StreamAction)")],
            Self::Open => &[Managed("Named(std.vm.Port.Command)")],
            Self::Close => &[PORT],
            Self::Write => &[PORT, Bytes],
            Self::Read => &[PORT, Int, TIMEOUT],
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
