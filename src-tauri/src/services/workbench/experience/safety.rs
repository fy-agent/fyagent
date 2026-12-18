pub(super) fn safe_utterance(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 512
        && !text.chars().any(char::is_control)
        && !text.contains(['@', '/', '\\', '<', '{', '}'])
}
