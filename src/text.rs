//! 渲染层文本归一化：修正「unicode-width 与真实终端 wcwidth 宽度模型不一致」的字符。
//!
//! 背景：ratatui 用 unicode-width 计算布局宽度。U+FF9F（ﾟ 半角片假名半浊音符）
//! 在 unicode-width 中是 0 宽、并与前一字符合并成一个字形簇；而 xterm / Konsole /
//! xterm.js 等真实终端按 wcwidth 惯例计 1 列。两种模型不一致时，ratatui 的列
//! 计算与终端实际光标位置错开，后续字符会覆盖前面的字符——默认 slogan 里的
//! 「哇」就是这样被吃掉的。
//!
//! 解法：显示层把 ﾟ/ﾞ 换成视觉等价的组合字符 U+309A/U+3099（组合半浊音符 /
//! 组合浊音符）。组合字符在两种宽度模型中都是 0 宽，布局完全一致。
//! 只影响屏幕显示；CSV 与剪贴板始终保留原文。

const SUBSTITUTIONS: &[(char, char)] = &[
    ('\u{FF9E}', '\u{3099}'), // ﾞ 半角浊音符 → 组合浊音符
    ('\u{FF9F}', '\u{309A}'), // ﾟ 半角半浊音符 → 组合半浊音符
];

/// 显示用文本：替换宽度模型不一致的字符；数据层（CSV/剪贴板）勿用。
pub fn for_terminal(s: &str) -> String {
    if s.chars()
        .any(|c| SUBSTITUTIONS.iter().any(|(from, _)| *from == c))
    {
        s.chars()
            .map(|c| {
                SUBSTITUTIONS
                    .iter()
                    .find(|(from, _)| *from == c)
                    .map_or(c, |(_, to)| *to)
            })
            .collect()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn substitutes_halfwidth_sound_marks() {
        assert_eq!(for_terminal("σﾟ"), "σ\u{309A}");
        assert_eq!(for_terminal("ﾊﾞ"), "ﾊ\u{3099}");
        assert_eq!(for_terminal("(σﾟ∀ﾟ)σ哇！"), "(σ\u{309A}∀\u{309A})σ哇！");
    }

    #[test]
    fn untouched_text_passes_through() {
        assert_eq!(for_terminal("写代码 [学习] 12:34"), "写代码 [学习] 12:34");
    }

    #[test]
    fn normalized_cluster_width_is_one_in_uw_model() {
        // 归一化后 σ+组合符 整簇宽 1，与真实终端 wcwidth 惯例一致
        assert_eq!(for_terminal("σﾟ").width(), 1);
    }
}
