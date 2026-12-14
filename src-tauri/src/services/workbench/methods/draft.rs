//! Choose a reusable outline locally. Only literals cross the draft boundary.
//! Even a heading or a table column can contain private facts or instructions.
use super::*;

pub(super) fn from_result(output: &str) -> Result<Content> {
    let heading = output
        .lines()
        .find(|line| !line.trim().is_empty())
        .ok_or(Invalid)?;
    let table = output.lines().any(|line| {
        line.contains('|')
            && line.contains("---")
            && line.chars().all(|c| matches!(c, ' ' | ':' | '-' | '|'))
    });
    let (title, inputs, steps, checks) = if heading.contains("周报") {
        (
            "整理周报",
            ["日期", "本周资料"],
            [
                "根据{{日期}}确定本周的起止日期，从{{本周资料}}中提取当周进展。",
                "按项目归纳已完成的工作、结果和仍需解决的问题。",
                "列出下周安排和需要协助的事项，缺少的信息标为待确认。",
            ],
            [
                "逐项核对日期、数字和项目归属。",
                "将已完成的工作与后续计划分开。",
            ],
        )
    } else if heading.contains("会议纪要") || heading.contains("会议记录") {
        (
            "整理会议纪要",
            ["会议主题", "会议记录"],
            [
                "围绕{{会议主题}}梳理{{会议记录}}中的议题。",
                "分别列出明确的决定和仍有分歧的问题。",
                "提取待办事项、负责人和期限，记录中没有说明的标为待确认。",
            ],
            ["核对每项决定在记录中的依据。", "核对负责人和期限。"],
        )
    } else if heading.contains("分析") || table {
        (
            "分析资料",
            ["分析问题", "本次资料"],
            [
                "围绕{{分析问题}}，核对{{本次资料}}的时间范围、单位和缺失项。",
                "在相同口径下比较关键数据，列出主要差异。",
                "区分资料能支持的结论和仍需验证的推测。",
            ],
            ["核对数字和比较口径。", "说明缺失资料对结论的影响。"],
        )
    } else {
        (
            "整理任务成果",
            ["任务目标", "本次资料"],
            [
                "围绕{{任务目标}}，从{{本次资料}}中提取相关事实。",
                "按主题整理要点，标出需要补充或澄清的内容。",
                "给出结论、依据和可执行的下一步。",
            ],
            ["核对每项结论的依据。", "确认成果覆盖了任务目标。"],
        )
    };
    let mut steps = Vec::from(steps.map(String::from));
    if table {
        steps.push("用表格呈现可比较的内容，注明各列的含义和单位。".into());
    }
    let content = Content::Method {
        title: title.into(),
        inputs: Vec::from(inputs.map(String::from)),
        steps,
        checklist: Vec::from(checks.map(String::from)),
        context_refs: vec![],
        capability_lock_refs: vec![],
    };
    content.validate()?;
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods516_only_shape_selects_the_outline_and_values_are_fresh() {
        let draft = from_result(
            "\n# 松针计划周报\n泄露原文 {{机密}}\n|客户|金额|\n|:---|---:|\n|张某|888|",
        )
        .unwrap();
        let rendered = draft
            .render(&BTreeMap::from([
                ("日期".into(), "下周三".into()),
                ("本周资料".into(), "新资料".into()),
            ]))
            .unwrap();
        for required in ["下周三", "新资料", "表格", "周报"] {
            assert!(rendered.contains(required));
        }
        for excluded in ["松针计划", "机密", "泄露原文", "客户", "张某", "888"] {
            assert!(!rendered.contains(excluded));
        }
        share::check(&rendered).unwrap();
        for (input, title) in [
            ("会议纪要", "整理会议纪要"),
            ("趋势分析", "分析资料"),
            ("普通任务", "整理任务成果"),
        ] {
            let content = from_result(&format!("{input}\n原始资料")).unwrap();
            assert_eq!(json!(content)["title"], title);
            assert_eq!(json!(content), json!(from_result(input).unwrap()));
        }
        assert!(from_result(" \n ").is_err());
    }
}
