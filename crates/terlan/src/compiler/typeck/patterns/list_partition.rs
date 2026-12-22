//! List length partitions for standalone lists and nested products.
use super::*;

pub(in crate::compiler::typeck) enum ListCoverage<T> {
    Complete,
    Missing(T),
    Restricted,
}

struct Length {
    count: usize,
    open: bool,
    restricted: bool,
}

/// A restrictive head can match this length but cannot prove coverage.
fn length(mut pattern: &SyntaxPatternOutput) -> Option<Length> {
    use SyntaxPatternKind as Kind;
    let mut count = 0;
    let mut restricted = false;
    let open = loop {
        if let Some(inner) = nested_pattern(pattern) {
            pattern = inner;
            continue;
        }
        match pattern.kind {
            Kind::ListCons => {
                let [head, tail] = pattern.children.as_slice() else {
                    return None;
                };
                restricted |= !unrestricted_pattern(head);
                count += 1;
                pattern = tail;
            }
            Kind::List => {
                count += pattern.children.len();
                restricted |= !pattern.children.iter().all(unrestricted_pattern);
                break false;
            }
            Kind::Atom if matches!(pattern.text.as_deref(), Some("[]" | "nil")) => break false,
            _ if unrestricted_pattern(pattern) => break true,
            _ if count == 0 => return None,
            _ => {
                restricted = true;
                break true;
            }
        }
    };
    Some(Length {
        count,
        open,
        restricted,
    })
}

/// Track possible and guaranteed lengths separately. A restrictive
/// arm may precede an unrestricted arm of the same length.
pub(in crate::compiler::typeck) fn list_lengths<'a>(
    patterns: impl Iterator<Item = &'a SyntaxPatternOutput>,
) -> ListCoverage<usize> {
    let mut possible = Lengths::default();
    let mut guaranteed = Lengths::default();
    for pattern in patterns {
        let Some(test) = length(pattern) else {
            // The arm can belong to a sibling variant of a union.
            continue;
        };
        if test.open && test.count == 0 {
            return ListCoverage::Complete;
        }
        possible.insert(&test);
        if !test.restricted {
            guaranteed.insert(&test);
        }
    }
    if let Some(missing) = possible.first_missing() {
        ListCoverage::Missing(missing)
    } else if guaranteed.first_missing().is_some() {
        ListCoverage::Restricted
    } else {
        ListCoverage::Complete
    }
}

#[derive(Default)]
struct Lengths {
    exact: std::collections::BTreeSet<usize>,
    minimum: Option<usize>,
}

impl Lengths {
    fn insert(&mut self, test: &Length) {
        if test.open {
            self.minimum = Some(self.minimum.map_or(test.count, |n| n.min(test.count)));
        } else {
            self.exact.insert(test.count);
        }
    }

    fn first_missing(&self) -> Option<usize> {
        (0..=self.exact.len())
            .take_while(|n| self.minimum.is_none_or(|minimum| *n < minimum))
            .find(|n| !self.exact.contains(n))
    }
}

/// An alias preserves the restrictions of the pattern it wraps.
pub(in crate::compiler::typeck) fn unrestricted_pattern(pattern: &SyntaxPatternOutput) -> bool {
    match pattern.kind {
        SyntaxPatternKind::Wildcard
        | SyntaxPatternKind::Ignore
        | SyntaxPatternKind::Placeholder
        | SyntaxPatternKind::Var => true,
        SyntaxPatternKind::Alias => pattern.children.first().is_some_and(unrestricted_pattern),
        _ => false,
    }
}

/// Store only tested list coordinates, in tuple order. Keep all tests
/// from one arm together, including those underneath tagged constructors.
struct Test {
    path: Vec<usize>,
    length: Length,
}

#[derive(Default)]
struct Arm {
    tests: Vec<Test>,
    restricted: bool,
}

impl Arm {
    fn collect(
        &mut self,
        mut pattern: &SyntaxPatternOutput,
        ty: &Type,
        aliases: &HashMap<String, TypeAlias>,
        path: &mut Vec<usize>,
    ) -> Result<(), FiniteCoverageError> {
        if path.len() > MAX_DEPTH {
            return Err(FiniteCoverageError::NestingBudget);
        }
        while let Some(inner) = nested_pattern(pattern) {
            pattern = inner;
        }
        if unrestricted_pattern(pattern) {
            return Ok(());
        }
        if let Type::Tuple(fields) = ty {
            if let Some((offset, children)) = tuple_children(pattern, fields) {
                for (i, child) in children.iter().enumerate() {
                    path.push(offset + i + 1);
                    self.collect(child, &fields[offset + i], aliases, path)?;
                    path.pop();
                }
                return Ok(());
            }
        }
        if portable_list_element(ty).is_some_and(|item| !matches!(item, Type::Never)) {
            if let Some(length) = length(pattern) {
                self.restricted |= length.restricted;
                self.tests.push(Test {
                    path: path.clone(),
                    length,
                });
                return Ok(());
            }
        }
        self.restricted |= !covers(pattern, ty, aliases);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Row<'a> {
    tests: &'a [Test],
    restricted: bool,
}

/// Only split at lengths where the set of matching rows changes. A
/// wildcard row survives each split. An empty row proves totality only
/// if no head or sibling value still needs testing.
fn solve(
    rows: &[Row<'_>],
    budget: &mut usize,
    depth: usize,
) -> Result<ListCoverage<String>, FiniteCoverageError> {
    if depth > MAX_DEPTH {
        return Err(FiniteCoverageError::NestingBudget);
    }
    if rows.is_empty() {
        return Ok(ListCoverage::Missing(String::new()));
    }
    if rows
        .iter()
        .any(|row| row.tests.is_empty() && !row.restricted)
    {
        return Ok(ListCoverage::Complete);
    }
    let Some(path) = rows
        .iter()
        .filter_map(|row| row.tests.first().map(|t| &t.path))
        .min()
    else {
        return Ok(ListCoverage::Restricted);
    };
    let mut boundaries = std::collections::BTreeSet::from([0]);
    for test in rows
        .iter()
        .filter_map(|r| r.tests.first())
        .filter(|t| t.path == *path)
    {
        boundaries.insert(test.length.count);
        if !test.length.open {
            boundaries.insert(test.length.count + 1);
        }
    }
    let mut result = ListCoverage::Complete;
    for n in boundaries {
        *budget = budget
            .checked_sub(rows.len())
            .ok_or(FiniteCoverageError::AnalysisBudget)?;
        let matching = rows
            .iter()
            .filter_map(|row| {
                let Some((test, rest)) = row.tests.split_first().filter(|(t, _)| t.path == *path)
                else {
                    return Some(*row);
                };
                let length = &test.length;
                (n == length.count || (length.open && n > length.count)).then_some(Row {
                    tests: rest,
                    ..*row
                })
            })
            .collect::<Vec<_>>();
        match solve(&matching, budget, depth + 1)? {
            ListCoverage::Complete => {}
            ListCoverage::Restricted => result = ListCoverage::Restricted,
            ListCoverage::Missing(rest) => {
                let field = path
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(".");
                let separator = if rest.is_empty() { "" } else { ", " };
                return Ok(ListCoverage::Missing(format!(
                    "field {field} of length {n}{separator}{rest}"
                )));
            }
        }
    }
    Ok(result)
}

fn contains_list(ty: &Type) -> bool {
    match ty {
        Type::Tuple(fields) => fields.iter().any(contains_list),
        _ => portable_list_element(ty).is_some(),
    }
}

pub(in crate::compiler::typeck) fn list_partition(
    ty: &Type,
    patterns: &[&SyntaxPatternOutput],
    aliases: &HashMap<String, TypeAlias>,
) -> Result<ListCoverage<String>, FiniteCoverageError> {
    if portable_list_element(ty).is_some()
        && matches!(
            list_lengths(patterns.iter().copied()),
            ListCoverage::Complete
        )
    {
        return Ok(ListCoverage::Complete);
    }
    if !matches!(ty, Type::Tuple(_)) || !contains_list(ty) {
        return Ok(ListCoverage::Restricted);
    }
    let mut arms = Vec::new();
    for pattern in patterns {
        if !disjoint(pattern, ty, aliases) {
            let mut arm = Arm::default();
            arm.collect(pattern, ty, aliases, &mut Vec::new())?;
            arms.push(arm);
        }
    }
    if arms.iter().all(|arm| arm.tests.is_empty()) {
        return Ok(ListCoverage::Restricted);
    }
    let rows = arms
        .iter()
        .map(|arm| Row {
            tests: &arm.tests,
            restricted: arm.restricted,
        })
        .collect::<Vec<_>>();
    let mut budget = MAX_REFINEMENTS;
    solve(&rows, &mut budget, 0)
}
