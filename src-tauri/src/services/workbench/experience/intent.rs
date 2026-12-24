pub(super) fn except_for_turn(text: &str) -> bool {
    [
        "不要",
        "别用",
        "不用",
        "这次",
        "本次",
        "仅此",
        "例外",
        "忽略",
        "不沿用",
        "先不",
        "改为",
        "改成",
        "改一下",
        "取消",
        "排除",
        "无需",
        "不必",
        "不需要",
    ]
    .iter()
    .any(|v| text.contains(v))
}

pub(super) fn proposal_request(text: &str) -> bool {
    let text = text.trim().trim_end_matches(['。', '！', '!']);
    if text.len() > 384 || !text.contains("招商方案") || except_for_turn(text) {
        return false;
    }
    let mut request = text;
    for prefix in [
        "请",
        "帮我",
        "根据材料",
        "按照材料",
        "用这些材料",
        "为园区",
        "请",
        "帮我",
    ] {
        request = request
            .strip_prefix(prefix)
            .unwrap_or(request)
            .trim_start_matches(['，', ',', ' ']);
    }
    for verb in [
        "写", "撰写", "起草", "修改", "改写", "更新", "草拟", "拟定", "拟", "重写", "编写", "整理",
    ] {
        if let Some(rest) = request.strip_prefix(verb) {
            let mut rest = rest;
            for prefix in ["一份", "一篇", "这份", "新的", "园区", "的"] {
                rest = rest.strip_prefix(prefix).unwrap_or(rest);
            }
            if rest == "招商方案" {
                return true;
            }
        }
    }
    false
}
