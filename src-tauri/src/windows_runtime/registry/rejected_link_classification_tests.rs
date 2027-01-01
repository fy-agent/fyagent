#![cfg(test)]
use super::{is_rejected_symbolic_link_component, REJECTED_SYMBOLIC_LINK_COMPONENT};
use std::io::{Error, ErrorKind};

#[test]
fn rejected_symbolic_link_is_not_a_raw_access_denied() {
    let rejected = Error::new(
        ErrorKind::PermissionDenied,
        REJECTED_SYMBOLIC_LINK_COMPONENT,
    );
    assert!(is_rejected_symbolic_link_component(&rejected));
    assert!(!is_rejected_symbolic_link_component(&Error::from(
        ErrorKind::NotFound
    )));
    assert!(!is_rejected_symbolic_link_component(
        &Error::from_raw_os_error(5)
    ));
}
