// Each supported instruction has a reviewed wording. Do not promote individual
// pieces of a longer note, especially a negation followed by an example.
pub(super) fn classify(text: &str) -> Option<(&'static str, bool)> {
    let text = text.trim().trim_end_matches(['。', '！', '!']);
    let (body, explicit) = ["以后", "今后", "往后", "每次", "下次开始"]
        .into_iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .map_or((text, false), |s| {
            (s.trim_start_matches(['，', ',', ' ']), true)
        });
    let body = body
        .strip_prefix("写招商方案时")
        .unwrap_or(body)
        .trim_start_matches('，');
    let body = body.strip_prefix("请").unwrap_or(body);
    let key = match body {
        "开头先告诉我建不建议合作"
        | "开头先说是否建议合作"
        | "开头先给出是否建议合作的判断"
        | "开头先告诉我是否建议合作"
        | "先告诉我建不建议合作" => "lead",
        "把没有官方依据的优惠列出来"
        | "把没有官方依据的优惠单列出来"
        | "单列没有官方依据的优惠"
        | "交稿前查一下优惠出处，没依据的单列"
        | "交稿前把没有官方依据的优惠列出来" => "check",
        _ => return None,
    };
    Some((key, explicit))
}
