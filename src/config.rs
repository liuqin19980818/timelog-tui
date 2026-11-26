//! 配置文件：`~/local/timelog-tui/config.toml`
//!
//! 首次启动若不存在则写入默认内容；缺失字段用内置默认补全。
//! `START_SLOGAN` / `END_SLOGAN` 常量即默认值来源。

use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// slogan 常量即默认值来源。
pub const START_SLOGAN: &str = "(σﾟ∀ﾟ)σ哇！ 记录点滴，快乐！";
pub const END_SLOGAN: &str = "٩( ᐛ )( ᐖ )۶ 完成了";

/// 首次启动写入的默认配置文件内容。
pub const DEFAULT_CONFIG_TOML: &str = r#"start_slogan = "(σﾟ∀ﾟ)σ哇！ 记录点滴，快乐！"
end_slogan = "٩( ᐛ )( ᐖ )۶ 完成了"

# 剪贴板模板；{time}=本次时间 {start_time}/{end_time}=起止时间 {task}=任务名
# {category}=类别 {duration}=时长（仅结束时有值）{slogan}=对应slogan；其余字符原样输出
start_clipboard = "{time}. 已开始 {task}\n{slogan}"
end_clipboard = "{time}. 已记录 {duration} of {task}\n{slogan}"

# 主题：light / dark / auto（auto 或 konsole 自动跟随 Konsole / KDE 配色；环境变量 TIMELOG_THEME 可临时覆盖）
theme = "auto"

# 预设活动类型
categories = ["睡觉", "学习", "杂务", "娱乐", "其他"]
"#;

pub fn default_categories() -> Vec<String> {
    ["睡觉", "学习", "杂务", "娱乐", "其他"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// 配置项；`#[serde(default)]` 保证缺失字段用内置默认补全。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub start_slogan: String,
    pub end_slogan: String,
    /// 开始事件的剪贴板模板
    pub start_clipboard: String,
    /// 结束事件的剪贴板模板
    pub end_clipboard: String,
    /// 界面主题："light" / "dark"（TIMELOG_THEME 环境变量优先）
    pub theme: String,
    pub categories: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            start_slogan: START_SLOGAN.to_string(),
            end_slogan: END_SLOGAN.to_string(),
            start_clipboard: "{time}. 已开始 {task}\n{slogan}".to_string(),
            end_clipboard: "{time}. 已记录 {duration} of {task}\n{slogan}".to_string(),
            theme: "auto".to_string(),
            categories: default_categories(),
        }
    }
}

/// 加载配置；文件不存在时写入默认配置并返回默认值。
pub fn load_or_create(path: &Path) -> io::Result<Config> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if !path.exists() {
        std::fs::write(path, DEFAULT_CONFIG_TOML)?;
        return Ok(Config::default());
    }
    let text = std::fs::read_to_string(path)?;
    let mut cfg: Config = toml::from_str(&text)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    if cfg.categories.is_empty() {
        // 空列表会让类别条无从选择，回退默认
        cfg.categories = default_categories();
    }
    Ok(cfg)
}

/// 把配置写回 config.toml（保持与默认文件相同版式，含「# 预设活动类型」注释）。
pub fn save(path: &Path, cfg: &Config) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut out = String::new();
    out.push_str(&format!("start_slogan = {}\n", toml_str(&cfg.start_slogan)));
    out.push_str(&format!("end_slogan = {}\n", toml_str(&cfg.end_slogan)));
    out.push_str(&format!(
        "start_clipboard = {}\n",
        toml_str(&cfg.start_clipboard)
    ));
    out.push_str(&format!(
        "end_clipboard = {}\n",
        toml_str(&cfg.end_clipboard)
    ));
    out.push_str(&format!(
        "\n# 主题：light / dark（环境变量 TIMELOG_THEME 可临时覆盖）\ntheme = {}\n",
        toml_str(&cfg.theme)
    ));
    out.push_str("\n# 预设活动类型\n");
    let cats: Vec<String> = cfg.categories.iter().map(|c| toml_str(c)).collect();
    out.push_str(&format!("categories = [{}]\n", cats.join(", ")));
    std::fs::write(path, out)
}

/// TOML 基本字符串字面量（含转义）。
fn toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("timelog-config-test-{}-{tag}", std::process::id()))
    }

    #[test]
    fn load_or_create_writes_default_file_and_returns_defaults() {
        let dir = tmp_path("fresh");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        let cfg = load_or_create(&path).unwrap();
        assert_eq!(cfg, Config::default());
        assert_eq!(cfg.categories, default_categories());
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("start_slogan"));
        assert!(written.contains("# 预设活动类型"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_fields_filled_with_defaults() {
        let dir = tmp_path("partial");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "start_slogan = \"hi\"\n").unwrap();
        let cfg = load_or_create(&path).unwrap();
        assert_eq!(cfg.start_slogan, "hi");
        assert_eq!(cfg.end_slogan, END_SLOGAN);
        // 旧版 config.toml 没有剪贴板模板字段 → 用默认模板补全
        assert_eq!(cfg.start_clipboard, Config::default().start_clipboard);
        assert_eq!(cfg.end_clipboard, Config::default().end_clipboard);
        assert_eq!(cfg.categories, default_categories());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_categories_loaded() {
        let dir = tmp_path("custom");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "categories = [\"写论文\", \"跑步\"]\n").unwrap();
        let cfg = load_or_create(&path).unwrap();
        assert_eq!(
            cfg.categories,
            vec!["写论文".to_string(), "跑步".to_string()]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_categories_fall_back_to_defaults() {
        let dir = tmp_path("empty-cats");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "categories = []\n").unwrap();
        let cfg = load_or_create(&path).unwrap();
        assert_eq!(cfg.categories, default_categories());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_toml_returns_err_without_panic() {
        let dir = tmp_path("invalid");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "start_slogan = = broken").unwrap();
        assert!(load_or_create(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_round_trip_preserves_values_and_comment() {
        let dir = tmp_path("save");
        let path = dir.join("config.toml");
        let _ = fs::remove_dir_all(&dir);
        let mut cfg = Config {
            start_slogan: "说\"你好\"\\世界\n换行".to_string(),
            ..Config::default()
        };
        cfg.categories.push("写论文".to_string());
        save(&path, &cfg).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# 预设活动类型"), "{text}");
        assert_eq!(load_or_create(&path).unwrap(), cfg);
        let _ = fs::remove_dir_all(&dir);
    }
}
