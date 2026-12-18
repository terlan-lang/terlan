use super::*;
use crate::commands::process_runner::run_command_with_timeout;
use crate::commands::test::discovery::TestKind;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "execution/closure.rs"]
mod closure;
#[path = "execution/coverage.rs"]
mod coverage;
#[path = "execution/early.rs"]
mod early;

#[path = "execution/typed_boundary_test.rs"]
mod typed_boundary_test;
