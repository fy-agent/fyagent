pub(super) fn quoted_or_forwarded(text: &str) -> bool {
    text.contains([
        '"', '\'', '“', '”', '「', '」', '‘', '’', '>', '`', '《', '》',
    ]) || [
        "转发",
        "转述",
        "引用",
        "原文",
        "举例",
        "例如",
        "有人说",
        "客户说",
    ]
    .iter()
    .any(|v| text.contains(v))
}
