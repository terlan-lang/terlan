//! Carries SQL dialect results and receiver selections through one module's
//! type checking and Core lowering, including nested compilation scopes.
use super::{
    checked_receiver_calls, observation_guard::ObservationGuard, sql_forms::StatementShape,
};
use crate::terlan_syntax::SyntaxExprOutput;
use std::{cell::RefCell, collections::HashMap};

type Queries = HashMap<(usize, usize), Vec<(String, StatementShape)>>;
thread_local! { static QUERIES: RefCell<Option<Queries>> = const { RefCell::new(None) }; }

pub(crate) struct CheckedInputs {
    calls: checked_receiver_calls::ReceiverCalls,
    queries: Queries,
}

fn activate(queries: Queries) -> ObservationGuard {
    let previous = QUERIES.with(|active| active.replace(Some(queries)));
    ObservationGuard::new(move || {
        QUERIES.with(|active| active.replace(previous));
    })
}

/// Retains package results during diagnostic-only checks as well as lowering.
pub(super) fn checking_scope() -> Option<ObservationGuard> {
    let active = QUERIES.with_borrow(Option::is_some);
    (!active).then(|| activate(Queries::new()))
}

pub(crate) fn capture<T>(check: impl FnOnce() -> T) -> (T, CheckedInputs) {
    let _guard = activate(Queries::new());
    let (result, calls) = checked_receiver_calls::capture(check);
    let queries = QUERIES.with(|active| active.take().unwrap_or_default());
    (result, CheckedInputs { calls, queries })
}

impl CheckedInputs {
    pub(crate) fn lower<T>(self, lower: impl FnOnce() -> T) -> T {
        let _guard = activate(self.queries);
        self.calls.lower(lower)
    }
}

pub(super) fn record(expr: &SyntaxExprOutput, raw: &str, shape: StatementShape) {
    QUERIES.with_borrow_mut(|active| {
        let Some(queries) = active else { return };
        let entries = queries.entry((expr.span.start, expr.span.end)).or_default();
        if let Some(entry) = entries.iter_mut().find(|(sql, _)| sql == raw) {
            entry.1 = shape;
        } else {
            entries.push((raw.to_owned(), shape));
        }
    });
}

pub(super) fn statement(expr: &SyntaxExprOutput) -> Option<StatementShape> {
    QUERIES.with_borrow(|active| {
        let entries = active.as_ref()?.get(&(expr.span.start, expr.span.end))?;
        entries
            .iter()
            .find(|(sql, _)| Some(sql.as_str()) == expr.raw.as_deref())
            .map(|(_, shape)| shape.clone())
    })
}
