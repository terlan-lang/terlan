//! Check group restart after a sibling exits without a replacement.
use super::service_with_policy;

fn finished_sibling(policy: &str) {
    service_with_policy(
        policy,
        "Process.exit_reason(7).fail()",
        r#"let sibling = ChildSpec(2, entry, Temporary, 1, 0, 0, 0);
    when { Ok(_) <- root.start_child(sibling) } else { _ -> false };
    let once = Supervised(root, sibling);
    when {
        Err(PeerDown) <- once.call_within(chosen, 8);
        Err(_) <- root.current_child(sibling);
        Err(PeerDown) <- server.call_within(other, 8);
        Ok(replacement) <- root.current_child(spec);
        Err(_) <- root.current_child(sibling);
        Ok(_) <- root.stop_child(spec)
    } else { _ -> false };
    replacement != child and Domains.scalar$i(chosen)"#,
    );
}

#[test]
fn one_for_all_skips_a_finished_temporary_sibling() {
    finished_sibling("OneForAll");
}

#[test]
fn rest_for_one_skips_a_finished_temporary_sibling() {
    finished_sibling("RestForOne");
}

#[test]
fn one_for_one_keeps_a_finished_temporary_sibling_stopped() {
    finished_sibling("OneForOne");
}

fn exited_transient(policy: &str) {
    service_with_policy(
        policy,
        "if {id == 0 -> Unit; _ -> Process.exit_reason(7).fail()}",
        r#"let sibling = ChildSpec(2, entry, Transient, 1, 0, 0, 0);
    when { Ok(once) <- root.start_child(sibling) } else { _ -> false };
    let watch = once.monitor();
    let address = Process.current[GenServerReply[$T]]();
    let _sent = once.send(Message.wrap[GenServerCommand[$T]](GenServerCommand(GenServerCall, 0, address, chosen)));
    when {
        Err(PeerDown) <- watch.receive_reply[Unit](8, (_v: Unit) -> true);
        Err(_) <- root.current_child(sibling);
        Err(PeerDown) <- server.call_within(other, 8);
        Ok(replacement) <- root.current_child(spec);
        Err(_) <- root.current_child(sibling);
        Ok(_) <- root.stop_child(spec)
    } else { _ -> false };
    replacement != child and Domains.scalar$i(chosen)"#,
    );
}

#[test]
fn one_for_all_leaves_normally_exited_transient_siblings_stopped() {
    exited_transient("OneForAll");
}

#[test]
fn rest_for_one_leaves_normally_exited_transient_siblings_stopped() {
    exited_transient("RestForOne");
}

#[test]
fn one_for_one_leaves_normally_exited_transient_siblings_stopped() {
    exited_transient("OneForOne");
}
