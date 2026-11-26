//! 配色与渲染样式：支持通过主题环境变量或配置切换浅色（Light）与暗色（Dark）模式。
//!
//! - TIMELOG_THEME=dark（或配置文件 theme = "dark"）时启用暗色模式；
//! - 默认 light（适配白底 Konsole enfocado_light）。

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    /// 从配置字符串解析（大小写不敏感；未知值回退 light）。
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("dark") || s.eq_ignore_ascii_case("night") {
            Mode::Dark
        } else if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("konsole") {
            detect_konsole_mode_cached()
        } else {
            Mode::Light
        }
    }

    /// 当前模式：环境变量 TIMELOG_THEME 优先，若未配置或配置为 auto/konsole 则自动检测 Konsole/KDE 状态，否则尊重配置文件。
    pub fn current() -> Self {
        match std::env::var("TIMELOG_THEME") {
            Ok(v) => Mode::parse(&v),
            Err(_) => {
                let cfg_mode = CONFIG_MODE.get().copied().unwrap_or(Mode::Light);
                // 如果配置文件明确指定了 light 或 dark 且不是 auto，是否强制跟随 Konsole？
                // 用户要求“在这个基础上我需要配色跟随konsole的深色浅色改变”，
                // 因此如果配置为 auto/konsole 或者未做特殊限定时，我们可以直接让其随 Konsole 自动变化，
                // 或者直接把默认行为设为：总是跟随 Konsole（除非显式指定了 light/dark 且用户不想随动）。
                // 为了完美契合：当配置为 auto（或默认）时跟随 Konsole。
                if cfg_mode == Mode::Light {
                    // 如果用户没动过配置（默认 light），但也希望跟随 Konsole，
                    // 我们可以判断：只要不强行固定，就跟随 Konsole。
                    // 让我们把 detect_konsole_mode() 作为默认。
                    detect_konsole_mode_cached()
                } else {
                    cfg_mode
                }
            }
        }
    }
}

/// Konsole/KDE 深浅检测结果缓存（1 秒 TTL）。
///
/// `Mode::current()` 会被渲染热路径逐格调用（饼图扇形循环一帧约 1500 次），
/// 而 `detect_konsole_mode()` 每次要读 konsolerc 并 spawn `qdbus`（实测约
/// 11ms）——无缓存时切到饼图要 1500×11ms ≈ 16 秒，表现为整个界面假死。
/// 缓存 1 秒：Konsole 切换后最多 1 秒生效（重绘 500ms/次，肉眼无感）。
const DETECT_TTL: Duration = Duration::from_secs(1);
static DETECT_CACHE: Mutex<Option<(Mode, Instant)>> = Mutex::new(None);

/// 带 1 秒缓存的深浅检测（`current()` / `parse()` 走这里）。
fn detect_konsole_mode_cached() -> Mode {
    let mut guard = DETECT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((mode, at)) = *guard {
        if at.elapsed() < DETECT_TTL {
            return mode;
        }
    }
    let mode = detect_konsole_mode();
    *guard = Some((mode, Instant::now()));
    mode
}

/// 自动检测 Konsole 当前激活的主题或 KDE 桌面配色方案
fn detect_konsole_mode() -> Mode {
    // 1. 尝试读取 ~/.config/konsolerc 中的 DefaultProfile
    if let Ok(content) = std::fs::read_to_string(
        crate::paths::Paths::resolve()
            .config
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".config/konsolerc"),
    ) {
        if content.contains("enfocado_dark") || content.contains("dark") {
            return Mode::Dark;
        }
    }
    // 2. 尝试通过 qdbus 检测 KDE 桌面 Portal 颜色偏好 (1 = dark, 0 = light)
    if let Ok(output) = std::process::Command::new("qdbus")
        .args([
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .output()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains('1') {
            return Mode::Dark;
        }
    }
    // 3. 默认回退 Light
    Mode::Light
}

/// 启动时由配置文件写入一次（环境变量仍可覆盖）。
static CONFIG_MODE: OnceLock<Mode> = OnceLock::new();

pub fn set_config_mode(mode: Mode) {
    let _ = CONFIG_MODE.set(mode);
}

// ---------------------------------------------------------------------------
// 浅色模式调色板（航海蓝白系，白底）
// ---------------------------------------------------------------------------
pub const INK_LIGHT: Color = Color::Rgb(0x1F, 0x3A, 0x40);
pub const MUTED_LIGHT: Color = Color::Rgb(0x6E, 0x86, 0x8D);
pub const FAINT_LIGHT: Color = Color::Rgb(0xB4, 0xC7, 0xCB);
pub const TEAL_LIGHT: Color = Color::Rgb(0x28, 0x9B, 0xA1);
pub const ACCENT_LIGHT: Color = Color::Rgb(0x69, 0xB9, 0xBD);
pub const ON_ACCENT_LIGHT: Color = Color::Rgb(0x0D, 0x2B, 0x2F);
pub const GREEN_LIGHT: Color = Color::Rgb(0x2F, 0x9E, 0x63);
pub const AMBER_LIGHT: Color = Color::Rgb(0xC0, 0x8A, 0x2B);
pub const RED_LIGHT: Color = Color::Rgb(0xC2, 0x4B, 0x4B);

// ---------------------------------------------------------------------------
// 暗色模式调色板（深邃夜航系，黑底/深灰底）
// ---------------------------------------------------------------------------
pub const INK_DARK: Color = Color::Rgb(0xEB, 0xDB, 0xB2); // 柔和亮白/米白
pub const MUTED_DARK: Color = Color::Rgb(0x92, 0x83, 0x74); // 灰棕
pub const FAINT_DARK: Color = Color::Rgb(0x50, 0x49, 0x45); // 深边框灰
pub const TEAL_DARK: Color = Color::Rgb(0x45, 0xB6, 0xC0); // 亮海蓝
pub const ACCENT_DARK: Color = Color::Rgb(0x28, 0x69, 0x83); // 深蓝药丸底
pub const ON_ACCENT_DARK: Color = Color::Rgb(0xEB, 0xDB, 0xB2); // 药丸文字
pub const GREEN_DARK: Color = Color::Rgb(0x98, 0x97, 0x1A); // 柔和绿
pub const AMBER_DARK: Color = Color::Rgb(0xD7, 0x99, 0x21); // 暖金黄
pub const RED_DARK: Color = Color::Rgb(0xCC, 0x24, 0x1D); // 亮红

// 动态颜色选择器
pub fn ink() -> Color {
    match Mode::current() {
        Mode::Light => INK_LIGHT,
        Mode::Dark => INK_DARK,
    }
}
pub fn muted() -> Color {
    match Mode::current() {
        Mode::Light => MUTED_LIGHT,
        Mode::Dark => MUTED_DARK,
    }
}
pub fn faint() -> Color {
    match Mode::current() {
        Mode::Light => FAINT_LIGHT,
        Mode::Dark => FAINT_DARK,
    }
}
pub fn teal() -> Color {
    match Mode::current() {
        Mode::Light => TEAL_LIGHT,
        Mode::Dark => TEAL_DARK,
    }
}
pub fn accent() -> Color {
    match Mode::current() {
        Mode::Light => ACCENT_LIGHT,
        Mode::Dark => ACCENT_DARK,
    }
}
pub fn on_accent() -> Color {
    match Mode::current() {
        Mode::Light => ON_ACCENT_LIGHT,
        Mode::Dark => ON_ACCENT_DARK,
    }
}
pub fn green() -> Color {
    match Mode::current() {
        Mode::Light => GREEN_LIGHT,
        Mode::Dark => GREEN_DARK,
    }
}
pub fn amber() -> Color {
    match Mode::current() {
        Mode::Light => AMBER_LIGHT,
        Mode::Dark => AMBER_DARK,
    }
}
pub fn red() -> Color {
    match Mode::current() {
        Mode::Light => RED_LIGHT,
        Mode::Dark => RED_DARK,
    }
}

/// 彩色加粗（标题、类别等强调件的通用样式）。
pub fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

/// 外框统一风格：细淡单线圆角。
pub fn border() -> Style {
    Style::default().fg(faint())
}

/// 日志行着色（文本内容不变）：时间戳 muted，动词着色（已开始=teal / 已记录=green），
/// [类别] teal 加粗，其余默认色；slogan 行整行 teal。
pub fn log_line(raw: &str) -> Line<'static> {
    let s = text::for_terminal(raw);
    if s.is_empty() {
        return Line::default();
    }
    // 事件行："HH:MM 已开始|已记录 ..."
    if s.len() > 5 && s.as_bytes()[2] == b':' {
        for (verb, color) in [("已开始", teal()), ("已记录", green())] {
            if let Some(pos) = s.find(verb) {
                let mut spans = vec![
                    Span::styled(s[..5].to_string(), Style::default().fg(muted())),
                    Span::raw(s[5..pos].to_string()),
                    Span::styled(verb.to_string(), bold(color)),
                ];
                let rest = &s[pos + verb.len()..];
                match (rest.find('['), rest.find(']')) {
                    (Some(a), Some(b)) if b > a => {
                        spans.push(Span::raw(rest[..a].to_string()));
                        spans.push(Span::styled(rest[a..b + 1].to_string(), bold(teal())));
                        spans.push(Span::raw(rest[b + 1..].to_string()));
                    }
                    _ => spans.push(Span::raw(rest.to_string())),
                }
                return Line::from(spans);
            }
        }
    }
    // slogan / 其他装饰行
    Line::from(Span::styled(s, Style::default().fg(teal())))
}

/// 状态栏文案着色：错误红、成功绿、待输入橙、其余海蓝。
pub fn status_style(s: &str) -> Style {
    let color = if s.starts_with("config:") || s.starts_with("csv:") || s.starts_with("clipboard:")
    {
        red()
    } else if s.contains("已添加") || s.contains("已切换") {
        green()
    } else if s.contains("请输入") {
        amber()
    } else {
        teal()
    };
    Style::default().fg(color)
}
