//! CSV 内容饼图视图。
//!
//! 绘制方式选【方案 A】：在 `ratatui::buffer::Buffer` 上逐字符画扇形。
//! 选择理由：方案 B 的 `widgets::Chart` 并不真正绘制饼图，只能用散点近似比例，
//! 视觉误差大；方案 A 直接按角度逐格采样，比例精确，且能用「字符 + 颜色」
//! 双重编码区分分类（对色弱更友好）。

use crate::{storage::Record, text, theme};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieDim {
    Task,
    Category,
}

impl PieDim {
    /// 视图顶部标题里的维度名。
    pub fn label(self) -> &'static str {
        match self {
            PieDim::Task => "task",
            PieDim::Category => "category",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            PieDim::Task => PieDim::Category,
            PieDim::Category => PieDim::Task,
        }
    }
}

/// 一个扇形：键 + 累计秒数。
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub key: String,
    pub seconds: i64,
}

/// 按维度聚合 `duration_sec`，降序排列；
/// 分类数 >8 时合并为 "其他" 段（只保留前 7 + 其他）。
pub fn aggregate(records: &[Record], dim: PieDim) -> Vec<Slice> {
    use std::collections::BTreeMap;
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for r in records {
        let key = match dim {
            PieDim::Task => &r.task,
            PieDim::Category => &r.category,
        };
        *totals.entry(key.clone()).or_insert(0) += r.duration_sec.max(0);
    }
    let mut slices: Vec<Slice> = totals
        .into_iter()
        .map(|(key, seconds)| Slice { key, seconds })
        .collect();
    // 降序；秒数相同时按 key 排序保证确定性
    slices.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.key.cmp(&b.key)));
    if slices.len() > 8 {
        let rest: i64 = slices.iter().skip(7).map(|s| s.seconds).sum();
        slices.truncate(7);
        match slices.iter_mut().find(|s| s.key == "其他") {
            Some(existing) => existing.seconds += rest,
            None => slices.push(Slice {
                key: "其他".to_string(),
                seconds: rest,
            }),
        }
    }
    slices
}

/// 图例用紧凑时长：`1h23m` / `45m` / `30s`。
pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h{m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// 扇区配色与填充字符：字符 + 颜色双重编码区分分类。
/// 调色板与 theme 同族（蓝白航海系 / 深邃夜航系，避开粉/红色系）；"其他" 固定灰色。
fn palette() -> [(Color, char); 8] {
    match theme::Mode::current() {
        theme::Mode::Light => [
            (theme::teal(), '█'),
            (Color::Rgb(0x3D, 0x76, 0xA8), '▓'),
            (Color::Rgb(0x4C, 0xA9, 0x8B), '▒'),
            (Color::Rgb(0xC8, 0x92, 0x2B), '░'),
            (theme::accent(), '█'),
            (Color::Rgb(0x7E, 0x97, 0xC6), '▓'),
            (Color::Rgb(0x86, 0xC3, 0xA4), '▒'),
            (Color::Rgb(0xA5, 0xB4, 0xBA), '░'),
        ],
        theme::Mode::Dark => [
            (theme::teal(), '█'),
            (Color::Rgb(0x7F, 0xAE, 0xD8), '▓'),
            (Color::Rgb(0x7B, 0xC9, 0x9B), '▒'),
            (Color::Rgb(0xE5, 0xB4, 0x5B), '░'),
            (Color::Rgb(0xA8, 0xB4, 0xE0), '█'),
            (Color::Rgb(0x5E, 0x97, 0xC4), '▓'),
            (Color::Rgb(0xB2, 0xD8, 0xA8), '▒'),
            (Color::Rgb(0x8A, 0x92, 0x99), '░'),
        ],
    }
}

fn sector_style(key: &str, idx: usize) -> (Color, char) {
    if key == "其他" {
        let gray = match theme::Mode::current() {
            theme::Mode::Light => Color::Rgb(0x9A, 0xA7, 0xAD),
            theme::Mode::Dark => Color::Rgb(0x6E, 0x76, 0x7C),
        };
        (gray, '░')
    } else {
        let p = palette();
        p[idx % p.len()]
    }
}

/// 渲染饼图视图（标题 + 画布 + 图例）。
pub fn render(f: &mut Frame, area: Rect, slices: &[Slice], dim: PieDim) {
    let [header_area, body_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Pie by ", Style::default().fg(theme::muted())),
            Span::styled(dim.label().to_string(), theme::bold(theme::teal())),
            Span::styled(
                text::for_terminal(" — c 切换维度，p/Esc 返回"),
                Style::default().fg(theme::muted()),
            ),
        ])),
        header_area,
    );

    if slices.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                "暂无记录",
                Style::default()
                    .fg(theme::muted())
                    .add_modifier(Modifier::ITALIC),
            )),
            body_area,
        );
        return;
    }

    // 字符单元约 1:2（宽:高），画布取「宽 = 2×高」时物理上接近正圆
    let h = body_area.height.min(body_area.width / 2).max(1);
    let w = h * 2;
    let [canvas_area, legend_area] =
        Layout::horizontal([Constraint::Length(w), Constraint::Min(0)]).areas(body_area);

    let total: i64 = slices.iter().map(|s| s.seconds).sum::<i64>().max(1);
    let tau = std::f64::consts::TAU;
    // 各扇形累计角度（自正上方起顺时针）
    let mut bounds: Vec<(f64, f64)> = Vec::with_capacity(slices.len());
    let mut cum = 0.0;
    for s in slices {
        let frac = s.seconds.max(0) as f64 / total as f64 * tau;
        bounds.push((cum, cum + frac));
        cum += frac;
    }
    // 兜住浮点误差：最后一个扇区右界钳到 TAU，保证边缘格不漏画
    if let Some(last) = bounds.last_mut() {
        last.1 = tau;
    }

    // 方案 A：逐字符采样画扇形
    let buf = f.buffer_mut();
    let cx = w as f64 / 2.0;
    let cy = h as f64 / 2.0;
    for row in 0..h {
        for col in 0..w {
            let dx = (col as f64 + 0.5 - cx) / cx;
            let dy = (row as f64 + 0.5 - cy) / cy;
            if dx * dx + dy * dy > 1.0 {
                continue;
            }
            // 以正上方为 0、顺时针为正
            let theta = dx.atan2(-dy).rem_euclid(tau);
            if let Some(idx) = bounds.iter().position(|(a, b)| theta >= *a && theta < *b) {
                let (color, ch) = sector_style(&slices[idx].key, idx);
                let cell = &mut buf[(canvas_area.x + col, canvas_area.y + row)];
                cell.set_char(ch).set_fg(color);
            }
        }
    }

    // 图例：<swatch> <key>  XX%  (累计 1h23m)：键列按显示宽度对齐，色块与扇区同色
    let key_w = slices
        .iter()
        .map(|s| text::for_terminal(&s.key).width())
        .max()
        .unwrap_or(0);
    let lines: Vec<Line> = slices
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (color, _) = sector_style(&s.key, i);
            let key = text::for_terminal(&s.key);
            let pad = " ".repeat(key_w.saturating_sub(key.width()));
            let pct = s.seconds.max(0) as f64 / total as f64 * 100.0;
            Line::from(vec![
                Span::styled("▌ ", Style::default().fg(color)),
                Span::styled(format!("{key}{pad}"), theme::bold(theme::ink())),
                Span::styled(
                    format!("{:>3}%  ", format!("{pct:.0}")),
                    theme::bold(theme::teal()),
                ),
                Span::styled(
                    format!("(累计 {})", format_duration(s.seconds)),
                    Style::default().fg(theme::muted()),
                ),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), legend_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use ratatui::{backend::TestBackend, Terminal};

    fn rec(task: &str, category: &str, seconds: i64) -> Record {
        Record {
            date: NaiveDate::from_ymd_opt(2026, 11, 12).unwrap(),
            start: "09:00:00".to_string(),
            end: "10:00:00".to_string(),
            category: category.to_string(),
            task: task.to_string(),
            duration_sec: seconds,
        }
    }

    #[test]
    fn aggregate_by_task_sums_durations() {
        let records = vec![
            rec("写代码", "学习", 60),
            rec("写代码", "学习", 40),
            rec("打游戏", "娱乐", 30),
        ];
        let slices = aggregate(&records, PieDim::Task);
        assert_eq!(
            slices,
            vec![
                Slice {
                    key: "写代码".to_string(),
                    seconds: 100
                },
                Slice {
                    key: "打游戏".to_string(),
                    seconds: 30
                },
            ]
        );
    }

    #[test]
    fn aggregate_by_category_sums_durations() {
        let records = vec![
            rec("写代码", "学习", 60),
            rec("看书", "学习", 40),
            rec("打游戏", "娱乐", 30),
        ];
        let slices = aggregate(&records, PieDim::Category);
        assert_eq!(
            slices,
            vec![
                Slice {
                    key: "学习".to_string(),
                    seconds: 100
                },
                Slice {
                    key: "娱乐".to_string(),
                    seconds: 30
                },
            ]
        );
    }

    #[test]
    fn more_than_eight_keys_merge_into_other() {
        // 10 个键，秒数 10..100 降序可预期
        let records: Vec<Record> = (1..=10)
            .map(|i| rec(&format!("t{i}"), "c", 10 * i))
            .collect();
        let slices = aggregate(&records, PieDim::Task);
        assert_eq!(slices.len(), 8);
        assert_eq!(slices[0].key, "t10");
        assert_eq!(slices[6].key, "t4");
        assert_eq!(slices[7].key, "其他");
        // 其他 = t1+t2+t3 = 10+20+30
        assert_eq!(slices[7].seconds, 60);
    }

    #[test]
    fn eight_keys_or_fewer_are_kept_verbatim() {
        let records: Vec<Record> = (1..=8).map(|i| rec(&format!("t{i}"), "c", i)).collect();
        let slices = aggregate(&records, PieDim::Task);
        assert_eq!(slices.len(), 8);
        assert!(slices.iter().all(|s| s.key != "其他"));
    }

    #[test]
    fn format_duration_compact() {
        assert_eq!(format_duration(30), "30s");
        assert_eq!(format_duration(120), "2m");
        assert_eq!(format_duration(3661), "1h1m");
        assert_eq!(format_duration(5400), "1h30m");
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        use unicode_width::UnicodeWidthStr;
        let mut s = String::new();
        for y in 0..buf.area.height {
            let mut skip = 0;
            for x in 0..buf.area.width {
                let sym = buf[(x, y)].symbol();
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                // 宽字符（CJK 等）占两格，第二格是占位格，跳过
                let w = sym.width();
                if w == 0 {
                    continue;
                }
                if w > 1 {
                    skip = w - 1;
                }
                s.push_str(sym);
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn render_shows_header_legend_and_sectors() {
        let backend = TestBackend::new(60, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        let slices = vec![
            Slice {
                key: "学习".to_string(),
                seconds: 3600,
            },
            Slice {
                key: "睡觉".to_string(),
                seconds: 3600,
            },
        ];
        terminal
            .draw(|f| render(f, f.area(), &slices, PieDim::Task))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("Pie by task"), "header missing:\n{text}");
        assert!(text.contains("c 切换维度"), "hint missing:\n{text}");
        assert!(text.contains("50%"), "legend percent missing:\n{text}");
        assert!(text.contains("1h0m"), "legend duration missing:\n{text}");
    }

    #[test]
    fn render_shows_category_dimension_label() {
        let backend = TestBackend::new(60, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        let slices = vec![Slice {
            key: "学习".to_string(),
            seconds: 60,
        }];
        terminal
            .draw(|f| render(f, f.area(), &slices, PieDim::Category))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("Pie by category"), "header missing:\n{text}");
    }
}
