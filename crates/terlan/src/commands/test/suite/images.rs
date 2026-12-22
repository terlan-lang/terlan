//! Keep one checked project and bound the executable closure per native image.

type TestCase = (usize, usize);

/// A planning target, never a limit on the number of tests in a command.
/// Very large directories should not first pay to lower all roots just to
/// discover the application expansion bound. Smaller suites share one image.
pub(super) const TARGET_ROOTS: usize = 512;

pub(super) struct TestImages<'a> {
    pending: Vec<&'a [TestCase]>,
}

impl<'a> TestImages<'a> {
    pub(super) fn new(tests: &'a [TestCase]) -> Self {
        Self {
            pending: vec![tests],
        }
    }

    /// Check only after a successful build, since retrying can add images.
    pub(super) fn has_pending_images(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Keep a module's tests together where possible. Push the right half
    /// first so execution order is independent of the number of splits.
    fn split(&mut self, tests: &'a [TestCase]) {
        let middle = tests.len() / 2;
        let boundary = (1..tests.len())
            .filter(|&i| tests[i - 1].0 != tests[i].0)
            .min_by_key(|i| i.abs_diff(middle))
            .unwrap_or(middle);
        let (left, right) = tests.split_at(boundary);
        self.pending.extend([right, left]);
    }

    /// Only a whole-application expansion failure is eligible. Keep the
    /// original diagnostic for a single root and for every other failure.
    pub(super) fn retry_smaller(&mut self, tests: &'a [TestCase], code: &str) -> bool {
        if tests.len() < 2 || code != "native_ir.application_specialization_budget" {
            return false;
        }
        self.split(tests);
        true
    }
}

impl<'a> Iterator for TestImages<'a> {
    type Item = &'a [TestCase];

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(tests) = self.pending.pop() {
            if tests.len() <= TARGET_ROOTS {
                return (!tests.is_empty()).then_some(tests);
            }
            self.split(tests);
        }
        None
    }
}

#[cfg(test)]
#[path = "images_test.rs"]
mod tests;
