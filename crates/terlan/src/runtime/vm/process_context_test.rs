use super::*;
use crate::service_foundation::{tests::context_fixture, RequestContextScope};

fn source() -> VmProcessSource {
    VmProcessSource::new("app.Api", "work", 0)
}

#[test]
fn detached_child_clears_request_identity_and_survives_parent_cancellation_and_transfer() {
    use terlan_service_foundation::ContextDisposition::Detached;
    let mut table = VmProcessTable::default();
    let root = {
        let _scope = RequestContextScope::enter(context_fixture("origin"));
        table.spawn_root(source())
    };
    let nested = table.spawn_child(root, source()).unwrap();
    let detached = {
        let _scope = RequestContextScope::enter(context_fixture("foreign-poller"));
        table
            .spawn_child_with_disposition(root, source(), Detached)
            .unwrap()
    };
    let parent_context = table.snapshot(root).unwrap().request_context.unwrap();
    let context = table.snapshot(detached).unwrap().request_context.unwrap();
    assert!(context.request_id.is_empty());
    assert!(context.connection_id.is_empty());
    assert!(context.route_id.is_empty());
    assert!(context.handler_id.is_empty());
    assert!(context.trace.is_none());
    assert!(context.deadline_ns.is_none());
    assert_eq!(context.service, parent_context.service);
    assert_eq!(context.release_id, parent_context.release_id);
    assert_eq!(context.source, parent_context.source);
    assert_eq!(context.actor_id, Some(detached.as_u64().to_string()));
    assert_eq!(table.cancel_request_work(root).unwrap(), [root, nested]);
    assert!(!table.snapshot(detached).unwrap().cancellation_requested);
    assert!(table
        .spawn_child_with_disposition(root, source(), Detached)
        .unwrap_err()
        .contains("cancellation requested"));
    let mut destination = VmProcessTable::default();
    destination
        .import_process_transfer(table.detach_process_for_transfer(detached).unwrap())
        .unwrap();
    assert_eq!(
        destination.snapshot(detached).unwrap().request_context,
        Some(context)
    );
    let child = destination.spawn_child(detached, source()).unwrap();
    let snapshot = destination.snapshot(child).unwrap();
    assert!(!snapshot.cancellation_requested);
    assert!(snapshot.request_context.unwrap().request_id.is_empty());
}

#[test]
fn request_context_follows_children_and_transfer_without_ambient_leakage() {
    let mut table = VmProcessTable::default();
    let root = {
        let _scope = RequestContextScope::enter(context_fixture("first"));
        table.spawn_root(source())
    };
    let child = {
        let _other = RequestContextScope::enter(context_fixture("unrelated"));
        table.spawn_child(root, source()).unwrap()
    };
    let parent_context = table.snapshot(root).unwrap().request_context.unwrap();
    let child_context = table.snapshot(child).unwrap().request_context.unwrap();
    assert_eq!(parent_context.request_id, "first");
    assert_eq!(child_context.request_id, "first");
    assert_eq!(child_context.actor_id, Some(child.as_u64().to_string()));
    assert_eq!(child_context.trace, parent_context.trace);
    assert_eq!(child_context.deadline_ns, parent_context.deadline_ns);
    let transfer = table.detach_process_for_transfer(child).unwrap();
    let mut destination = VmProcessTable::default();
    destination.import_process_transfer(transfer).unwrap();
    assert_eq!(
        destination.snapshot(child).unwrap().request_context,
        Some(child_context)
    );
    let grandchild = destination.spawn_child(child, source()).unwrap();
    assert_eq!(
        destination
            .snapshot(grandchild)
            .unwrap()
            .request_context
            .unwrap()
            .request_id,
        "first"
    );
    let independent = destination.spawn_root(source());
    assert!(destination
        .snapshot(independent)
        .unwrap()
        .request_context
        .is_none());
}

#[test]
fn request_cancellation_scope_survives_transfer_and_rejects_new_nested_work() {
    let mut source_table = VmProcessTable::default();
    let root = {
        let _scope = RequestContextScope::enter(context_fixture("same-id"));
        source_table.spawn_root(source())
    };
    let child = source_table.spawn_child(root, source()).unwrap();
    let mut destination = VmProcessTable::default();
    destination
        .import_process_transfer(source_table.detach_process_for_transfer(child).unwrap())
        .unwrap();
    let grandchild = destination.spawn_child(child, source()).unwrap();
    assert_eq!(source_table.cancel_request_work(root).unwrap(), [root]);
    for pid in [child, grandchild] {
        assert!(destination.snapshot(pid).unwrap().cancellation_requested);
        assert!(destination
            .spawn_child(pid, source())
            .unwrap_err()
            .contains("cancellation requested"));
    }
    let unrelated = {
        let _scope = RequestContextScope::enter(context_fixture("same-id"));
        destination.spawn_root(source())
    };
    assert!(
        !destination
            .snapshot(unrelated)
            .unwrap()
            .cancellation_requested
    );
    assert!(destination.spawn_child(unrelated, source()).is_ok());
}

#[test]
fn reusable_request_actor_replaces_lifetime_without_rebinding_existing_children() {
    let mut table = VmProcessTable::default();
    let root = table.spawn_root(source());
    table
        .set_request_context(root, Some(context_fixture("first")))
        .unwrap();
    let old_child = table.spawn_child(root, source()).unwrap();
    table
        .set_request_context(root, Some(context_fixture("second")))
        .unwrap();
    let new_child = table.spawn_child(root, source()).unwrap();
    assert_eq!(table.cancel_request_work(root).unwrap(), [root, new_child]);
    assert!(!table.snapshot(old_child).unwrap().cancellation_requested);
    table.set_request_context(root, None).unwrap();
    assert!(!table.snapshot(root).unwrap().cancellation_requested);
    assert!(table.snapshot(new_child).unwrap().cancellation_requested);
}
