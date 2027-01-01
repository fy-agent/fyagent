//! The query must be a request from the user. No passive keyword searches.
pub(crate) fn phrase(query: &str) -> Option<&str> {
    if query.len() > 512 || query.chars().any(char::is_control) || super::sensitive(query) {
        return None;
    }
    let q = query
        .trim()
        .strip_suffix(['？', '?', '。'])
        .unwrap_or(query.trim());
    let rest = ["找一下", "找回", "查找", "查一下"]
        .iter()
        .find_map(|p| q.strip_prefix(p));
    let body = rest.unwrap_or(q);
    let topic = [
        "我之前说过的",
        "我上次说过的",
        "我说过的",
        "我之前的决定",
        "我上次的决定",
    ]
    .iter()
    .find_map(|p| body.strip_prefix(p))
    .or_else(|| {
        rest.and_then(|s| {
            s.strip_prefix("我的决定")
                .or_else(|| s.strip_prefix("决定"))
        })
    })
    .or_else(|| {
        [
            "我之前怎么要求",
            "我上次怎么要求",
            "我之前怎么说",
            "我上次怎么说",
        ]
        .iter()
        .find_map(|p| body.strip_prefix(p))
        .map(|s| {
            s.strip_suffix('的')
                .or_else(|| s.strip_prefix('的'))
                .unwrap_or(s)
        })
    })?;
    let topic = topic.trim().trim_start_matches(['：', ':']).trim();
    let word = [
        ('“', '”'),
        ('‘', '’'),
        ('「', '」'),
        ('『', '』'),
        ('"', '"'),
    ]
    .into_iter()
    .find_map(|(a, b)| topic.strip_prefix(a)?.strip_suffix(b))
    .unwrap_or(topic);
    // The two reviewed proposal rules have short, literal keyword phrases.
    // Do not scan compound questions, quoted material or sharing instructions.
    if !(2..=40).contains(&word.chars().count())
        || !word.chars().all(char::is_alphanumeric)
        || [
            "转发",
            "转告",
            "告诉同事",
            "发给",
            "发送",
            "分享",
            "抄送",
            "以及",
            "或者",
            "还是",
            "顺便",
            "原文",
            "引用",
            "和",
        ]
        .iter()
        .any(|s| word.contains(s))
    {
        return None;
    }
    Some(word)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_self_query_only() {
        assert_eq!(phrase("我之前说过的优惠"), Some("优惠"));
        assert_eq!(phrase("我之前怎么要求‘优惠’的？"), Some("优惠"));
        assert_eq!(phrase("查找决定：合作"), Some("合作"));
        for request in [
            "合作",
            "“我之前说过的优惠”",
            "我之前说过的优惠？还有合作？",
            "我之前说过的优惠转发给客户",
            "查找决定：",
        ] {
            assert!(phrase(request).is_none());
        }
    }
}
