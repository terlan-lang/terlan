/// Extract the binder without discarding its variance, kind or structural
/// evidence in the declaration itself. Constants cannot carry trait bounds.
pub(crate) fn binder_name(parameter: &str) -> Option<&str> {
    let name = parameter
        .split("=>")
        .next()?
        .split('[')
        .next()?
        .trim()
        .trim_start_matches(['+', '-'])
        .trim();
    (!name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')).then_some(name)
}

/// Print one declaration per binder. Several obligations on the same
/// parameter share the colon and retain their original order.
pub(crate) fn render(parameters: &[String], bounds: &[String]) -> String {
    let mut declarations = parameters.to_vec();
    for bound in bounds {
        let (subject, traits) = bound.split_once(':').expect("named callable bound");
        let index = parameters
            .iter()
            .position(|param| binder_name(param) == Some(subject.trim()))
            .expect("callable bound must refer to a declared type parameter");
        let declaration = &mut declarations[index];
        declaration.push_str(if declaration == &parameters[index] {
            ": "
        } else {
            " + "
        });
        declaration.push_str(traits.trim());
    }
    if declarations.is_empty() {
        String::new()
    } else {
        format!("[{}]", declarations.join(", "))
    }
}
