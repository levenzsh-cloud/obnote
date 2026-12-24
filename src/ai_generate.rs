//! AI-generated .base database views.
//!
//! Natural-language description → .base YAML (real provider, or
//! deterministic Mock templates offline) → static validation
//! ([`crate::base::parse_base`], one AI repair round on failure) →
//! user previews → written only after confirmation.
//!
//! In-app AI *plugin* generation was removed when TSX became the only
//! public plugin track: plugins are authored as auditable TSX source
//! and distributed via GitHub / the market registry (external AI tools
//! can write them against docs/plugin-sdk.md + docs/obnote.d.ts).
//! AI chat / Agent / MCP / ChangeSet review are unaffected.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::ai::{self, AiConfig, ChatMessage, ProviderKind};

fn mock_base_yaml(description: &str) -> String {
    let folder = if description.contains("项目") {
        "项目"
    } else if description.contains("日记") {
        "日记"
    } else {
        ""
    };
    let mut yaml = String::new();
    if !folder.is_empty() {
        yaml.push_str(&format!(
            "filters:\n  and:\n    - file.inFolder(\"{folder}\")\n"
        ));
    }
    yaml.push_str(
        "formulas:\n  remaining: \"(date(due) - today()).days\"\n\
         properties:\n  status:\n    displayName: 状态\n  priority:\n    displayName: 优先级\n  due:\n    displayName: 截止\n  formula.remaining:\n    displayName: 剩余天数\n\
         views:\n  - type: table\n    name: 表格\n    order: [file.name, status, priority, due, formula.remaining]\n    sort:\n      - property: priority\n        direction: ASC\n",
    );
    if ["看板", "状态", "board"]
        .iter()
        .any(|k| description.contains(k))
    {
        yaml.push_str(
            "  - type: board\n    name: 看板\n    groupBy: status\n    order: [file.name, priority, due]\n",
        );
    }
    yaml
}

const BASE_SYSTEM: &str = "你是 ObNote .base 数据库视图生成器。只输出 YAML，不要解释、不要围栏。\
支持：filters（and/or/not 列表，表达式如 file.inFolder(\"项目\")、file.hasTag(\"x\")、status == \"进行中\"）、\
formulas {名: 表达式}、properties {属性: {displayName: 显示名}}、\
views [{type: table|board, name, order: [file.name, 属性..., formula.名], \
sort: [{property, direction: ASC|DESC}], groupBy: 属性}]。";

/// Generate + validate a .base definition. Returns the YAML text;
/// the caller previews it and writes only after user confirmation.
pub fn generate_base(config: &AiConfig, description: &str) -> Result<(String, bool), String> {
    let description = description.trim();
    if description.is_empty() {
        return Err("请先描述想要的数据库视图".into());
    }
    if config.provider == ProviderKind::Mock {
        let yaml = mock_base_yaml(description);
        crate::base::parse_base(&yaml)?;
        return Ok((yaml, true));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut messages = vec![
        ChatMessage::new("system", BASE_SYSTEM),
        ChatMessage::new("user", format!("数据库视图需求：{description}")),
    ];
    let mut last_err = String::new();
    for attempt in 0..2 {
        let outcome = ai::complete(config, &messages, &cancel).map_err(|e| e.describe())?;
        let yaml = outcome
            .text
            .trim()
            .trim_start_matches("```yaml")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
            .to_string();
        match crate::base::parse_base(&yaml) {
            Ok(def) if !def.views.is_empty() => return Ok((yaml, false)),
            Ok(_) => last_err = "生成的 .base 没有可用视图".into(),
            Err(err) => last_err = err,
        }
        if attempt == 0 {
            messages.push(ChatMessage::new("assistant", outcome.text));
            messages.push(ChatMessage::new(
                "user",
                format!("校验失败：{last_err}。请修正后重新只输出 YAML。"),
            ));
        }
    }
    Err(format!(
        "AI 生成的 .base 未通过校验（已尝试修复一轮）：{last_err}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_base_generation_validates() {
        let (yaml, mock) = generate_base(&AiConfig::default(), "项目看板，按状态分组").unwrap();
        assert!(mock);
        let def = crate::base::parse_base(&yaml).unwrap();
        assert_eq!(def.views.len(), 2);
    }

    #[test]
    fn empty_description_refused() {
        assert!(generate_base(&AiConfig::default(), "  ").is_err());
    }
}
