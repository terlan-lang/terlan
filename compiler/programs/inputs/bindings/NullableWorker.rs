#![forbid(unsafe_code)]

use std::io::{self, BufRead};

mod null_failure;

// Reproduce the CXX status slot without requiring MLpack in the compiler suite.
mod ffi {
    use std::cell::Cell;
    thread_local! { static STATUS: Cell<Option<i64>> = const { Cell::new(None) }; }

    pub fn fail(status: i64) {
        STATUS.with(|slot| assert!(slot.replace(Some(status)).is_none()));
    }

    pub fn take_status() -> i64 {
        STATUS.with(|slot| {
            slot.take()
                .expect("probe called without a failed operation")
        })
    }
}

fn main() {
    const HANDLE: &str = "h:ZGVtbw==:1:1:ZGVtby5BcGkuRnJhbWU=";
    let mut live = false;
    let mut failures = 0;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let fields = line.split(' ').collect::<Vec<_>>();
        let ["call", serial, operation, args @ ..] = fields.as_slice() else {
            panic!("bad request");
        };
        let reply = match (*operation, args) {
            ("ZGVtby5vcGVu", ["i:0"]) if !live && failures < 3 => {
                ffi::fail([1, 2, 77][failures]);
                failures += 1;
                null_failure::null("demo.open")
            }
            ("ZGVtby5vcGVu", ["i:1"]) if !live && failures == 3 => {
                live = true;
                null_failure::handle("demo.open", "ZGVtbw== 1 1 ZGVtby5BcGkuRnJhbWU=".into())
            }
            ("ZGVtby5hZGp1c3Q=", [HANDLE, "f:1.5"]) if live => "ok_bool true".into(),
            ("ZGVtby5kaXNwb3Nl", [HANDLE]) if live => {
                live = false;
                "ok_unit".into()
            }
            _ => panic!("unexpected operation or owner"),
        };
        println!("reply {serial} 1 {reply}");
    }
    assert!(!live);
}
