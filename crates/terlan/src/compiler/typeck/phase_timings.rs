//! Opt-in timing for typechecker development and build-cost attribution.

use std::{cell::Cell, time::Instant};

/// Each nested phase reports its owner even when workers interleave.
pub(super) struct TypeCheckTimings<'a> {
    module: &'a str,
    enabled: bool,
    started: Instant,
    last: Instant,
}

impl<'a> TypeCheckTimings<'a> {
    pub(super) fn new(module: &'a str) -> Self {
        let now = Instant::now();
        Self {
            module,
            enabled: crate::compiler_timings::frontend_enabled(),
            started: now,
            last: now,
        }
    }

    pub(super) fn mark(&mut self, phase: &str) {
        crate::compiler_timings::phase_completed(format!("typecheck.after.{phase}"));
        let now = Instant::now();
        if let Some(line) = crate::compiler_timings::timing_line(
            self.enabled,
            "terlc timing: typecheck",
            phase,
            now.duration_since(self.last).as_millis(),
            now.duration_since(self.started).as_millis(),
        ) {
            eprintln!("{line} module={}", self.module);
        }
        self.last = now;
    }
}

/// Count scheme remaps, including overload candidates considered during
/// inference. These are typechecker operations, not native specializations.
#[derive(Clone, Copy, Default)]
struct Counts {
    signature_parses: usize,
    functions: usize,
    generic_functions: usize,
    bodies: usize,
    generic_bodies: usize,
    constructors: usize,
    generic_constructors: usize,
}

thread_local! {
    static ACTIVE: Cell<Option<Counts>> = const { Cell::new(None) };
}

pub(super) fn record_signature_parse() {
    ACTIVE.with(|active| {
        if let Some(mut counts) = active.get() {
            counts.signature_parses += 1;
            active.set(Some(counts));
        }
    });
}

pub(super) enum Instantiation {
    Function,
    Body,
    Constructor,
}

impl Instantiation {
    pub(super) fn record(self, generic: bool) {
        ACTIVE.with(|active| {
            let Some(mut counts) = active.get() else {
                return;
            };
            let (total, generics) = match self {
                Self::Function => (&mut counts.functions, &mut counts.generic_functions),
                Self::Body => (&mut counts.bodies, &mut counts.generic_bodies),
                Self::Constructor => (&mut counts.constructors, &mut counts.generic_constructors),
            };
            *total += 1;
            *generics += usize::from(generic);
            active.set(Some(counts));
        });
    }
}

/// A nested check on the same thread must not charge its caller.
pub(super) fn count_instantiations(
    module: &str,
) -> Option<super::observation_guard::ObservationGuard> {
    if !crate::compiler_timings::frontend_enabled() {
        return None;
    }
    let previous = ACTIVE.replace(Some(Counts::default()));
    let module = module.to_owned();
    Some(super::observation_guard::ObservationGuard::new(move || {
        let Some(counts) = ACTIVE.replace(previous) else {
            return;
        };
        eprintln!(
            "terlc timing: typecheck.instantiations: {module} functions={} generic_functions={} bodies={} generic_bodies={} constructors={} generic_constructors={} signature_parses={}",
            counts.functions, counts.generic_functions, counts.bodies, counts.generic_bodies, counts.constructors, counts.generic_constructors, counts.signature_parses
        );
    }))
}
