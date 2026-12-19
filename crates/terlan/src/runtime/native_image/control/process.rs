//! Stable process transition tags and the operands carried by each frame.

/// Actor-affine process capability. Tag 71 belongs to targeted SQL.
#[derive(Clone, Copy)]
#[repr(i64)]
pub(crate) enum Operation {
    Stream = 67,
    Step = 68,
    Open = 69,
    Close = 70,
    Write = 72,
    Read = 73,
}

/// Wire types are part of the transition contract, including handle ownership.
pub(crate) enum Argument {
    Managed(&'static str),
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
            _ => None,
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
        }
    }

    pub(crate) const fn arguments(self) -> &'static [Argument] {
        use Argument::{Bytes, Int, Managed};
        const PORT: Argument = Managed("Named(std.vm.Port.Port)");
        match self {
            Self::Stream => &[Managed("Named(std.system.Process.StreamRequest)")],
            Self::Step => &[Managed("Named(std.system.Process.StreamAction)")],
            Self::Open => &[Managed("Named(std.vm.Port.Command)")],
            Self::Close => &[PORT],
            Self::Write => &[PORT, Bytes],
            Self::Read => &[PORT, Int, Managed("Named(std.vm.Timeout.Timeout)")],
        }
    }
}
