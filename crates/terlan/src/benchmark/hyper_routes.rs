//! Dynamic route parameters shared by the Hyper control and its library tests.

pub(super) fn add_route_parameters(path: &str) -> Option<(i64, i64)> {
    let route = path.strip_prefix("/api/add/")?;
    let (left, right) = route.split_once('/')?;
    if right.contains('/') {
        return None;
    }
    Some((left.parse().ok()?, right.parse().ok()?))
}

pub(super) fn item_route_parameter(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/api/items/")?;
    (!id.is_empty() && !id.contains('/')).then_some(id)
}
