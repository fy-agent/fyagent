#![cfg(test)]
use super::*;

#[test]
fn workbuddy_route_matches_full_path() {
    assert_eq!(workbuddy_chat_completions_route(), "/v1/chat/completions");
}
