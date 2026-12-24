//! Fallible console output shared by direct execution and shard forwarding.

use std::fmt::Arguments;
use std::io::{self, Write};

fn emit(mut sink: impl Write, text: Arguments<'_>) -> io::Result<()> {
    sink.write_fmt(text)?;
    sink.flush()
}

pub(crate) fn stdout(text: Arguments<'_>) -> io::Result<()> {
    emit(io::stdout().lock(), text)
}

pub(crate) fn stderr(text: Arguments<'_>) -> io::Result<()> {
    emit(io::stderr().lock(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_writes_complete_before_a_failed_flush_is_reported() {
        #[derive(Default)]
        struct Sink(Vec<u8>);
        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let count = bytes.len().min(2);
                self.0.extend_from_slice(&bytes[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::StorageFull.into())
            }
        }
        let mut sink = Sink::default();
        let error = emit(&mut sink, format_args!("receipt é\r\n")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(sink.0, "receipt é\r\n".as_bytes());
    }
}
