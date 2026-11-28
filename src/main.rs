mod config;
mod paths;
mod pie;
mod single_instance;
mod state;
mod storage;
mod text;
mod theme;

use chrono::{DateTime, Local};
use config::Config;
use paths::Paths;
use pie::PieDim;
use ratatui::{
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    DefaultTerminal, Frame,
};
use storage::Record;

/// 启动时回填到 UI 的最近 N 条历史记录
const BACKFILL_LIMIT: usize = 20;

/// 二级窗口（自定义任务类别）里的固定项
const ADD_LABEL: &str = "+添加自定义类别";
/// 类别条末尾的入口项：打开「自定义任务类别」二级窗口
const MENU_LABEL: &str = "类别菜单";
/// 二级窗口标题与窗口内提示
const MENU_TITLE: &str = "自定义任务类别";
const MENU_HINT: &str = "Enter 选择，Esc 返回";
/// 二级菜单项（当前一项；以后可扩展删除/重命名等）
const MENU_ITEMS: &[&str] = &[ADD_LABEL];

/// 待确认的起停动作：Enter 执行、Esc 取消（防误触，见 on_key 第 1 层）。
#[derive(Debug)]
enum Pending {
    Start { category: String, task: String },
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Timer,
    Pie(PieDim),
}

struct App {
    input: String,
    /// (category, task, start_time)
    current: Option<(String, String, DateTime<Local>)>,
    log: Vec<String>,
    /// CSV 里的全部记录，饼图视图据此聚合
    records: Vec<Record>,
    config: Config,
    selected_category: usize,
    /// 状态栏提示（剪贴板/CSV 错误等），仅提示，不影响主流程
    status: Option<String>,
    view: View,
    paths: Paths,
    /// 测试中关闭，避免真实改写系统剪贴板
    clipboard_enabled: bool,
    /// 「自定义任务类别」二级窗口是否打开（模态）
    menu_open: bool,
    /// 二级菜单当前选中项索引
    menu_sel: usize,
    /// 是否处于「新建类别」输入模式（从二级窗口进入）
    adding: bool,
    /// 起停二次确认提示（防误触）
    pending: Option<Pending>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// 启动入口：按 XDG 路径加载配置、CSV 历史与运行状态（错误进状态栏，不 panic）。
    fn new() -> Self {
        let mut app = Self::with_paths(Paths::resolve());
        app.clipboard_enabled = true;
        app
    }

    fn with_paths(paths: Paths) -> Self {
        let mut app = App {
            input: String::new(),
            current: None,
            log: Vec::new(),
            records: Vec::new(),
            config: Config::default(),
            selected_category: 0,
            status: None,
            view: View::Timer,
            paths,
            clipboard_enabled: false,
            menu_open: false,
            menu_sel: 0,
            adding: false,
            pending: None,
        };
        let mut errs: Vec<String> = Vec::new();
        match config::load_or_create(&app.paths.config) {
            Ok(cfg) => {
                theme::set_config_mode(theme::Mode::parse(&cfg.theme));
                app.config = cfg;
            }
            Err(e) => errs.push(format!("config: {e}")),
        }
        // 恢复上次选中的类别（按名字匹配；改名/删除则回第一个）
        let saved = state::load(&app.paths.state).ok();
        if let Some(st) = &saved {
            if let Some(i) = st
                .selected_category
                .as_ref()
                .and_then(|name| app.config.categories.iter().position(|c| c == name))
            {
                app.selected_category = i;
            }
        }
        if let Err(e) = storage::ensure_csv(&app.paths.csv) {
            errs.push(format!("csv: {e}"));
        }
        match storage::load_records(&app.paths.csv) {
            Ok(records) => {
                // 回填最近 N 条记录，重启后 UI 仍可见
                let start = records.len().saturating_sub(BACKFILL_LIMIT);
                for r in &records[start..] {
                    app.log.push(format_loaded_line(r));
                }
                if !app.log.is_empty() {
                    app.log.push(String::new());
                }
                app.records = records;
            }
            Err(e) => errs.push(format!("csv: {e}")),
        }
        // 恢复进行中的任务：按原开始时间继续计时。
        // 查重：若该会话已落盘（如上次 stop 刚写完 CSV 就崩溃），不重复恢复。
        if let Some(r) = saved.and_then(|st| st.running) {
            let already = app.records.iter().any(|rec| {
                rec.category == r.category
                    && rec.task == r.task
                    && rec.date == r.start.date_naive()
                    && rec.start == r.start.format("%H:%M:%S").to_string()
            });
            if !already {
                app.log.push(format!(
                    "{} 已开始 [{}]{}（重启恢复计时）",
                    r.start.format("%H:%M"),
                    r.category,
                    task_suffix(&r.category, &r.task)
                ));
                app.current = Some((r.category, r.task, r.start));
            }
        }
        app.status = if errs.is_empty() {
            None
        } else {
            Some(errs.join("  |  "))
        };
        app
    }

    /// 开始/切换任务。已有会话时 stop() 先落盘旧会话，再写入新会话。
    fn start(&mut self, category: String, task: String) {
        self.stop();
        let now = Local::now();
        self.log.push(format!(
            "{} 已开始 [{category}]{}",
            now.format("%H:%M"),
            task_suffix(&category, &task)
        ));
        self.log.push(self.config.start_slogan.clone());
        self.log.push(String::new());
        // 剪贴板：按 config 模板渲染（{...} 占位符替换，其余字符原样保留）
        let time = now.format("%H:%M").to_string();
        let clip = render_clipboard(
            &self.config.start_clipboard,
            &[
                ("time", &time),
                ("start_time", &time),
                ("end_time", ""),
                ("task", &task),
                ("category", &category),
                ("duration", ""),
                ("slogan", &self.config.start_slogan),
            ],
        );
        self.current = Some((category, task, now));
        // 记下进行中的任务与开始时间，退出/重启后继续计时
        self.persist_state();
        if let Some(e) = self.clip(&clip) {
            self.status = Some(format!("clipboard: {e}"));
        }
    }

    /// 停止当前会话：先把已结束会话追加写入 CSV（flush 落盘），再更新内存 log。
    fn stop(&mut self) {
        if let Some((category, task, start)) = self.current.take() {
            let now = Local::now();
            let secs = (now - start).num_seconds().max(0);
            let record = Record {
                date: start.date_naive(),
                start: start.format("%H:%M:%S").to_string(),
                end: now.format("%H:%M:%S").to_string(),
                category: category.clone(),
                task: task.clone(),
                duration_sec: secs,
            };
            let mut errs: Vec<String> = Vec::new();
            // 1. 先持久化（flush 落盘）
            match storage::append_record(&self.paths.csv, &record) {
                Ok(()) => self.records.push(record),
                Err(e) => errs.push(format!("csv: {e}")),
            }
            // 2. 再更新内存 log 供 UI 显示
            self.log.push(format!(
                "{} 已记录 {} [{category}]{}",
                now.format("%H:%M"),
                format_duration_zh(secs),
                task_suffix(&category, &task)
            ));
            self.log.push(self.config.end_slogan.clone());
            self.log.push(String::new());
            // 剪贴板：按 config 模板渲染
            let time = now.format("%H:%M").to_string();
            let start_time = start.format("%H:%M").to_string();
            let dur = format_duration_zh(secs);
            let clip = render_clipboard(
                &self.config.end_clipboard,
                &[
                    ("time", &time),
                    ("start_time", &start_time),
                    ("end_time", &time),
                    ("task", &task),
                    ("category", &category),
                    ("duration", &dur),
                    ("slogan", &self.config.end_slogan),
                ],
            );
            if let Some(e) = self.clip(&clip) {
                errs.push(format!("clipboard: {e}"));
            }
            // 会话已结束：清除进行中状态
            self.persist_state();
            self.status = if errs.is_empty() {
                None
            } else {
                Some(errs.join("  |  "))
            };
        }
    }

    /// 把 slogan 写入系统剪贴板；失败仅返回错误串（绝不 panic）。
    fn clip(&self, s: &str) -> Option<String> {
        if !self.clipboard_enabled {
            return None;
        }
        to_clipboard(s).err()
    }

    fn current_category(&self) -> String {
        self.config
            .categories
            .get(self.selected_category)
            .cloned()
            .unwrap_or_else(|| storage::DEFAULT_CATEGORY.to_string())
    }

    /// 类别条循环切换（step=+1 前进 / -1 后退，首尾相接）。
    /// 槽位 = n 个类别 + 末尾「类别菜单」入口。
    fn cycle_category(&mut self, step: i32) {
        let n = self.config.categories.len() as i32 + 1;
        self.selected_category = (self.selected_category as i32 + step).rem_euclid(n) as usize;
        self.persist_state();
    }

    /// 「类别菜单」入口被选中（索引在类别列表之后一格）。
    fn is_menu_slot(&self) -> bool {
        self.selected_category >= self.config.categories.len()
    }

    /// 是否处于「新建类别」输入模式（从二级窗口进入）。
    fn is_add_mode(&self) -> bool {
        self.adding
    }

    /// 写运行状态（state.toml）：选中类别 + 进行中的任务（含开始时间）。
    /// 读改写以保留本方法未覆盖的字段（如菜单槽位/新建模式下不动选中类别）。
    fn persist_state(&self) {
        let mut st = state::load(&self.paths.state).unwrap_or_default();
        if !self.is_menu_slot() {
            st.selected_category = Some(self.current_category());
        }
        st.running = self
            .current
            .clone()
            .map(|(category, task, start)| state::RunningTask {
                category,
                task,
                start,
            });
        // 失败静默——运行状态非关键数据
        let _ = state::save(&self.paths.state, &st);
    }

    /// 确认新建类别：写入 config.categories 并持久化 config.toml / state.toml。
    fn confirm_add_category(&mut self) {
        let name = self.input.trim().to_string();
        if name.is_empty() {
            self.status = Some("请输入新类别名".to_string());
            return;
        }
        self.input.clear();
        // 确认后整个类别窗口关闭，回到常规计时视图
        self.adding = false;
        self.menu_open = false;
        // 同名类别已存在则直接切换过去，不重复添加
        if let Some(i) = self.config.categories.iter().position(|c| *c == name) {
            self.selected_category = i;
            self.persist_state();
            self.status = Some(format!("类别 [{name}] 已存在，已切换"));
            return;
        }
        self.config.categories.push(name.clone());
        self.selected_category = self.config.categories.len() - 1;
        self.persist_state();
        match config::save(&self.paths.config, &self.config) {
            Ok(()) => self.status = Some(format!("已添加类别 [{name}]")),
            Err(e) => self.status = Some(format!("config: {e}")),
        }
    }

    /// 收到重复启动（副实例）的 IPC 通知：唤起窗口的副作用在 [`single_instance`] 完成，
    /// 这里只更新状态栏提示。不影响任何应用状态。
    fn on_secondary_launch(&mut self) {
        self.status = Some("检测到重复启动：已尝试唤起当前窗口".to_string());
    }

    /// 处理按键；返回 false 表示退出程序。
    fn on_key(&mut self, key: KeyEvent) -> bool {
        match self.view {
            View::Pie(dim) => match key.code {
                // 饼图视图：p/Esc 返回计时视图，c 切换聚合维度
                KeyCode::Esc | KeyCode::Char('p') => self.view = View::Timer,
                KeyCode::Char('c') => self.view = View::Pie(dim.toggled()),
                _ => {}
            },
            View::Timer => {
                // —— 第 1 层：起停二次确认（模态，防误触）——
                // Enter 执行、Esc 取消；其余键撤销提示并按常规继续处理。
                if let Some(pending) = self.pending.take() {
                    match key.code {
                        KeyCode::Enter => {
                            match pending {
                                Pending::Start { category, task } => {
                                    self.start(category, task);
                                    self.input.clear();
                                }
                                Pending::Stop => self.stop(),
                            }
                            return true;
                        }
                        KeyCode::Esc => return true, // 仅取消提示，不退出程序
                        _ => {}                      // 撤销提示，继续走下方常规路由
                    }
                }
                // —— 第 2 层：「自定义任务类别」二级窗口（模态）——
                // 新建类别输入就在本窗口内（全程序唯一可输入文字处），
                // 主视图不再有输入框——误敲/误粘贴的乱码不会再积累成任务名。
                if self.menu_open {
                    if self.adding {
                        // 窗口内新建类别输入态：Enter 确认，Esc 返回菜单项
                        match key.code {
                            KeyCode::Esc => {
                                self.adding = false;
                                self.input.clear();
                            }
                            KeyCode::Enter => self.confirm_add_category(),
                            KeyCode::Char(c) => self.input.push(c),
                            KeyCode::Backspace => {
                                self.input.pop();
                            }
                            _ => {}
                        }
                    } else {
                        let n = MENU_ITEMS.len() as i32;
                        match key.code {
                            KeyCode::Esc => self.menu_open = false,
                            KeyCode::Enter => self.activate_menu_item(),
                            KeyCode::Up | KeyCode::Tab => {
                                self.menu_sel = (self.menu_sel as i32 + 1).rem_euclid(n) as usize;
                            }
                            KeyCode::Down | KeyCode::BackTab => {
                                self.menu_sel = (self.menu_sel as i32 - 1).rem_euclid(n) as usize;
                            }
                            _ => {} // 模态：其余键忽略
                        }
                    }
                    return true;
                }
                // —— 第 3 层：常规计时视图 ——
                // 不接受任何字符输入：任务名固定为当前类别名，所有普通字符与
                // Backspace 在此一律忽略（文字输入只在类别菜单窗口内）。
                match key.code {
                    // 退出不结束会话：进行中的任务留在 state.toml，重启后继续计时
                    KeyCode::Esc => {
                        // 退出前把当前状态落盘（幂等；进行中任务不清算）
                        self.persist_state();
                        return false;
                    }
                    KeyCode::Enter => {
                        if self.is_menu_slot() {
                            // 类别菜单入口 → 打开二级窗口（添加自定义类别在窗口内，防误触）
                            self.menu_sel = 0;
                            self.menu_open = true;
                        } else {
                            // 任务名固定为当前类别名（如「睡觉」直接回车即计时）。
                            // 先出确认提示（帮助行显示详情），再按 Enter 才真正开始，
                            // Esc 取消——防误触回车。
                            let category = self.current_category();
                            self.pending = Some(Pending::Start {
                                task: category.clone(),
                                category,
                            });
                        }
                    }
                    // s = 请求停止（计时中）。Ctrl+S 在部分终端会被流控（XOFF 挂起）
                    // 占用，故提供 s 快捷键；与开始一致：先出确认提示，Enter 才落盘，
                    // 防误触结束计时。
                    KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if self.current.is_some() {
                            self.pending = Some(Pending::Stop);
                        }
                    }
                    KeyCode::Char('s') if self.current.is_some() => {
                        self.pending = Some(Pending::Stop);
                    }
                    // Tab / Shift+Tab：类别条循环切换
                    KeyCode::Tab => self.cycle_category(1),
                    KeyCode::BackTab => self.cycle_category(-1),
                    // p 切到饼图视图（Ctrl+P 同）
                    KeyCode::Char('p') => self.view = View::Pie(PieDim::Task),
                    // 其余按键（含所有字符、Backspace）一律忽略
                    _ => {}
                }
            }
        }
        true
    }

    /// 执行二级菜单当前选中项（目前唯一项：添加自定义类别 → 窗口内进入新建输入）。
    fn activate_menu_item(&mut self) {
        // 菜单项以后可扩展（删除/重命名等）；当前按索引分派。
        if MENU_ITEMS.get(self.menu_sel) == Some(&ADD_LABEL) {
            // 输入就在本窗口内（menu_open 保持打开），全程序唯一可输入文字处
            self.adding = true;
            // 输入框交给类别名，避免把残留的任务名误存成类别
            self.input.clear();
        }
    }
}

/// 把文本写入系统剪贴板，跨平台：
/// - Linux：优先 xclip（保留原行为：fork 常驻提供选区，退出后内容仍在，X11/XWayland 通用）；
///   xclip 缺失/失败时回退 arboard（X11 走 x11rb，纯 Wayland 走 wl-clipboard）。
/// - macOS/Windows：直接 arboard。
/// 失败只返回错误串，绝不 panic。
fn to_clipboard(s: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        to_clipboard_xclip(s).or_else(|xclip_err| {
            to_clipboard_arboard(s).map_err(|ar_err| format!("{xclip_err} | arboard: {ar_err}"))
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        to_clipboard_arboard(s)
    }
}

/// Linux 专用：走 xclip。失败只返回错误串（xclip 不存在 / 非零退出），绝不 panic。
#[cfg(target_os = "linux")]
fn to_clipboard_xclip(s: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("xclip")
        .args(["-selection", "clipboard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "xclip not found".to_string()
            } else {
                format!("xclip: {e}")
            }
        })?;
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "xclip: no stdin".to_string())?;
        stdin
            .write_all(s.as_bytes())
            .map_err(|e| format!("xclip: {e}"))?;
    } // drop(stdin) 关闭管道；xclip 读完后 fork 常驻提供选区
    let status = child.wait().map_err(|e| format!("xclip: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xclip exited with {status}"))
    }
}

/// arboard：跨平台写文本剪贴板（macOS/Windows 直接用；Linux 仅作 xclip 的回退——
/// arboard 的选区由本进程线程提供，进程退出后内容会失效，故不作为 Linux 首选）。
/// 失败只返回错误串，绝不 panic。
fn to_clipboard_arboard(s: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    clipboard.set_text(s).map_err(|e| e.to_string())
}

/// 日志行用中文时长（与旧版风格一致）；CSV 里只存秒。
fn format_duration_zh(secs: i64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}小时 {m}分钟")
    } else {
        format!("{m}分钟")
    }
}

/// 日志/标题里展示「[类别] 任务」；任务名与类别同名时省略，避免出现「[睡觉] 睡觉」。
fn task_suffix(category: &str, task: &str) -> String {
    if task == category {
        String::new()
    } else {
        format!(" {task}")
    }
}

/// 计时器用时长：H:MM:SS（小时不补零）。
fn format_elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

/// 渲染剪贴板模板：把 `{key}` 占位符替换为实际值，其余字符原样保留。
fn render_clipboard(tpl: &str, vars: &[(&str, &str)]) -> String {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// 启动回填的历史记录行（end 为 "HH:MM:SS"，展示取 HH:MM）。
fn format_loaded_line(r: &Record) -> String {
    let end: String = r.end.chars().take(5).collect();
    format!(
        "{end} 已记录 {} [{}]{}",
        format_duration_zh(r.duration_sec),
        r.category,
        task_suffix(&r.category, &r.task)
    )
}

fn main() -> std::io::Result<()> {
    // 单实例判定必须先于 App::new() 与终端初始化：副实例不触碰任何应用状态文件，
    // 只通过 IPC 通知已有实例后正常退出。
    let instance = match single_instance::acquire(&Paths::resolve())? {
        single_instance::Outcome::Primary(instance) => instance,
        single_instance::Outcome::Notified => {
            println!("timelog-tui 已在运行：已通知现有实例并尝试唤起其窗口。");
            return Ok(());
        }
    };
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &instance);
    ratatui::restore();
    result
}

fn run(terminal: &mut DefaultTerminal, instance: &single_instance::Instance) -> std::io::Result<()> {
    let mut app = App::new();
    loop {
        // 其他启动尝试（副实例）：尽力唤起本窗口 + 状态栏提示
        while let Some(_msg) = instance.try_recv() {
            single_instance::bring_to_front();
            app.on_secondary_launch();
        }

        terminal.draw(|f| draw(f, &app))?;

        // 每 500ms 超时重绘，让右上角计时器走秒；有按键才处理输入
        if event::poll(std::time::Duration::from_millis(500))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                if !app.on_key(key) {
                    return Ok(());
                }
            }
        }
    }
}

fn draw(f: &mut Frame, app: &App) {
    match app.view {
        View::Pie(dim) => {
            let slices = pie::aggregate(&app.records, dim);
            pie::render(f, f.area(), &slices, dim);
        }
        View::Timer => draw_timer(f, app),
    }
}

fn draw_timer(f: &mut Frame, app: &App) {
    // 主视图没有任何输入框（防误触/误粘贴乱码）；文字输入只在「类别菜单」窗口内。
    let [log_area, cat_area, help_area] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    // 只显示能放进记录区的最后几行
    let lines: Vec<Line> = app.log.iter().map(|s| theme::log_line(s)).collect();
    let height = log_area.height.saturating_sub(2) as usize;
    let start = lines.len().saturating_sub(height);
    let visible: Vec<Line> = lines[start..].to_vec();
    // 右上角计时器：当前任务 + 已计时长（走秒，每次重绘刷新）
    let mut log_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(Span::styled(" 记录 ", theme::bold(theme::teal())));
    if let Some((category, task, start)) = &app.current {
        let secs = (Local::now() - *start).num_seconds().max(0);
        log_block = log_block.title(
            Line::from(vec![
                Span::styled(format_elapsed(secs), theme::bold(theme::teal())),
                Span::styled(
                    text::for_terminal(&format!(" [{}]{}", category, task_suffix(category, task))),
                    theme::bold(theme::ink()),
                ),
            ])
            .right_aligned(),
        );
    }
    f.render_widget(Paragraph::new(visible).block(log_block), log_area);

    // 类别选择条：选中项 = 浅蓝药丸 + 深色字；末尾是「类别菜单」二级窗口入口
    let mut spans: Vec<Span> = Vec::new();
    let items = app
        .config
        .categories
        .iter()
        .map(|s| s.as_str())
        .chain(std::iter::once(MENU_LABEL));
    for (i, label) in items.enumerate() {
        let label = text::for_terminal(label);
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        if i == app.selected_category {
            spans.push(Span::styled(
                format!("[{label}]"),
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            ));
        } else if label == MENU_LABEL {
            // 菜单入口用海蓝标出「可操作」
            spans.push(Span::styled(
                format!(" {label} "),
                Style::default().fg(theme::teal()),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {label} "),
                Style::default().fg(theme::muted()),
            ));
        }
    }
    f.render_widget(Paragraph::new(Line::from(spans)), cat_area);

    f.render_widget(Paragraph::new(help_line(app)), help_area);

    // 二级窗口浮层（最后画，盖在记录区之上）
    if app.menu_open {
        draw_menu_window(f, app);
    }
}

/// 「自定义任务类别」二级窗口：居中浮层，模态（on_key 第 2 层接管按键）。
/// 新建类别输入就在本窗口内（adding 时窗口内容换成输入行）——
/// 全程序唯一可输入文字的地方。
fn draw_menu_window(f: &mut Frame, app: &App) {
    use unicode_width::UnicodeWidthStr;
    let items: Vec<String> = MENU_ITEMS.iter().map(|s| text::for_terminal(s)).collect();
    let title = text::for_terminal(MENU_TITLE);
    // 新建类别输入态：窗口内画输入行（块状光标标出输入位置）
    if app.adding {
        let hint = text::for_terminal("Enter 确认添加，Esc 返回菜单");
        let input_w = UnicodeWidthStr::width(app.input.as_str()) + 2;
        let content_w = [input_w, hint.width(), title.width() + 2]
            .into_iter()
            .max()
            .unwrap_or(20);
        let width = (content_w as u16 + 4).min(f.area().width.saturating_sub(2));
        let height = 5u16.min(f.area().height.saturating_sub(2));
        let area = f.area();
        let rect = Rect {
            x: area.x + (area.width.saturating_sub(width)) / 2,
            y: area.y + (area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        f.render_widget(Clear, rect);
        let lines = vec![
            Line::from(vec![
                Span::styled("新建类别：", theme::bold(theme::teal())),
                Span::raw(text::for_terminal(&app.input)),
                Span::styled("▌", Style::default().fg(theme::teal())),
            ]),
            Line::from(Span::styled(hint, Style::default().fg(theme::muted()))),
        ];
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::border())
            .title(Span::styled(
                format!(" {MENU_TITLE} "),
                theme::bold(theme::teal()),
            ));
        f.render_widget(Paragraph::new(lines).block(block), rect);
        return;
    }
    let hint = text::for_terminal(MENU_HINT);
    // 内容宽 = 最宽一行（选中项带 [] 括号、标题上边框、提示行）+ 左右留白
    let content_w = items
        .iter()
        .map(|s| s.width() + 2)
        .chain([hint.width(), title.width() + 2])
        .max()
        .unwrap_or(20);
    let width = (content_w as u16 + 4).min(f.area().width.saturating_sub(2));
    let height = (items.len() as u16 + 3).min(f.area().height.saturating_sub(2));
    let area = f.area();
    let rect = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    f.render_widget(Clear, rect);

    let mut lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(i, label)| {
            if i == app.menu_sel {
                Line::from(Span::styled(
                    format!("[{label}]"),
                    Style::default()
                        .fg(theme::on_accent())
                        .bg(theme::accent())
                        .add_modifier(Modifier::BOLD),
                ))
            } else {
                Line::from(Span::styled(
                    format!(" {label} "),
                    Style::default().fg(theme::muted()),
                ))
            }
        })
        .collect();
    lines.push(Line::from(Span::styled(
        hint,
        Style::default().fg(theme::muted()),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(Span::styled(
            format!(" {MENU_TITLE} "),
            theme::bold(theme::teal()),
        ));
    f.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 底部帮助行：键名加粗、说明弱化；状态栏文案按语义着色。
/// 起停二次确认的详情（「确认开始：[类别] …」）也显示在这里——
/// 主视图已无输入框（防误触），确认提示不再有标题行可挂。
fn help_line(app: &App) -> Line<'static> {
    let mut spans: Vec<Span> = Vec::new();
    let tokens: Vec<&str> = if let Some(pending) = &app.pending {
        match pending {
            Pending::Start { category, task } => {
                spans.push(Span::styled("确认开始：", theme::bold(theme::amber())));
                spans.push(Span::styled(
                    text::for_terminal(&format!("[{category}]{}", task_suffix(category, task))),
                    theme::bold(theme::ink()),
                ));
                if app.current.is_some() {
                    spans.push(Span::styled(
                        "（切换将结束当前任务）",
                        Style::default().fg(theme::muted()),
                    ));
                }
                spans.push(Span::raw("  "));
                vec!["Enter 确认", "Esc 取消"]
            }
            Pending::Stop => {
                let detail = app
                    .current
                    .as_ref()
                    .map(|(category, task, start)| {
                        let secs = (Local::now() - *start).num_seconds();
                        format!(
                            "[{category}]{}  已计 {}",
                            task_suffix(category, task),
                            format_elapsed(secs)
                        )
                    })
                    .unwrap_or_default();
                spans.push(Span::styled("确认结束：", theme::bold(theme::amber())));
                spans.push(Span::styled(
                    text::for_terminal(&detail),
                    theme::bold(theme::ink()),
                ));
                spans.push(Span::raw("  "));
                vec!["Enter 确认", "Esc 取消"]
            }
        }
    } else if app.is_add_mode() {
        // 窗口内新建类别输入（与 menu_open 同时为真，须先于 menu_open 判断）
        vec!["Enter 确认添加类别", "Esc 返回菜单"]
    } else if app.menu_open {
        vec!["↑↓ 选择", "Enter 打开", "Esc 返回"]
    } else if app.is_menu_slot() {
        vec![
            "Enter 打开菜单",
            "s 停止",
            "Tab/Shift+Tab 切换类别",
            "p 饼图",
            "Esc 退出",
        ]
    } else {
        vec![
            "Enter 开始/切换",
            "s 停止",
            "Tab/Shift+Tab 切换类别",
            "p 饼图",
            "Esc 退出",
        ]
    };
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        match token.split_once(' ') {
            Some((key, desc)) => {
                spans.push(Span::styled(key.to_string(), theme::bold(theme::ink())));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    desc.to_string(),
                    Style::default().fg(theme::muted()),
                ));
            }
            None => spans.push(Span::raw((*token).to_string())),
        }
    }
    if let Some(status) = &app.status {
        spans.push(Span::styled("  │  ", Style::default().fg(theme::faint())));
        spans.push(Span::styled(
            text::for_terminal(status),
            theme::status_style(status),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};
    use std::fs;
    use std::path::PathBuf;

    fn tmp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("timelog-main-test-{}-{tag}", std::process::id()))
    }

    fn test_paths(dir: &std::path::Path) -> Paths {
        Paths {
            config: dir.join("config.toml"),
            csv: dir.join("timelog.csv"),
            state: dir.join("state.toml"),
            lock: dir.join("instance.lock"),
            sock: dir.join("instance.sock"),
        }
    }

    fn app(tag: &str) -> (App, PathBuf) {
        let dir = tmp_dir(tag);
        let _ = fs::remove_dir_all(&dir);
        let app = App::with_paths(test_paths(&dir));
        (app, dir)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    /// 走新链路进入「新建类别」输入态：Tab 到类别菜单 → Enter 开二级窗口 → Enter 选添加项。
    /// 输入行就在二级窗口内，窗口保持打开（全程序唯一可输入文字处）。
    fn open_add_mode(app: &mut App) {
        let n = app.config.categories.len();
        for _ in 0..n {
            app.on_key(key(KeyCode::Tab));
        }
        assert!(app.is_menu_slot(), "应停在类别菜单入口");
        app.on_key(key(KeyCode::Enter));
        assert!(app.menu_open, "Enter 应打开二级窗口");
        app.on_key(key(KeyCode::Enter));
        assert!(app.is_add_mode(), "窗口内 Enter 应进入新建类别输入");
        assert!(app.menu_open, "输入就在窗口内，窗口应保持打开");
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
                // 宽字符占两格，第二格是占位格，跳过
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
    fn startup_creates_config_and_csv() {
        let (app, dir) = app("startup");
        assert!(dir.join("config.toml").exists());
        assert!(dir.join("timelog.csv").exists());
        let content = fs::read_to_string(dir.join("timelog.csv")).unwrap();
        assert_eq!(content.trim(), "date,start,end,category,task,duration_sec");
        assert_eq!(
            app.config.categories,
            vec!["睡觉", "学习", "杂务", "娱乐", "其他"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_stop_persists_record_with_category() {
        let (mut app, dir) = app("persist");
        app.start("学习".to_string(), "写代码".to_string());
        assert!(app.current.is_some());
        app.stop();
        assert!(app.current.is_none());
        let records = storage::load_records(&dir.join("timelog.csv")).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].category, "学习");
        assert_eq!(records[0].task, "写代码");
        assert_eq!(records[0].date, chrono::Local::now().date_naive());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_tasks_persists_previous_session() {
        let (mut app, dir) = app("switch");
        app.start("学习".to_string(), "a".to_string());
        app.start("娱乐".to_string(), "b".to_string());
        let records = storage::load_records(&dir.join("timelog.csv")).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].task, "a");
        assert_eq!(records[0].category, "学习");
        assert!(app.current.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_lines_carry_category() {
        let (mut app, dir) = app("logfmt");
        app.start("学习".to_string(), "写代码".to_string());
        assert!(app.log.iter().any(|l| l.contains("已开始 [学习] 写代码")));
        app.stop();
        assert!(app
            .log
            .iter()
            .any(|l| l.contains("已记录") && l.contains("[学习] 写代码")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfills_recent_records_from_csv() {
        let dir = tmp_dir("backfill");
        let _ = fs::remove_dir_all(&dir);
        let csv_path = dir.join("timelog.csv");
        let rec = storage::Record {
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 12).unwrap(),
            start: "09:00:00".to_string(),
            end: "10:00:00".to_string(),
            category: "学习".to_string(),
            task: "复习".to_string(),
            duration_sec: 3600,
        };
        storage::append_record(&csv_path, &rec).unwrap();
        let app = App::with_paths(test_paths(&dir));
        assert_eq!(app.records.len(), 1);
        assert!(app.log.iter().any(|l| l.contains("[学习] 复习")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_starts_with_selected_category_as_task() {
        let (mut app, dir) = app("enter");
        app.selected_category = 1;
        // 主视图不接受任务名输入：乱敲字符不积累（防误触/误粘贴成任务名）
        for c in "写代码".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.input, "", "主视图不应积累字符");
        // 第一次 Enter：只出确认提示，不开始
        assert!(app.on_key(key(KeyCode::Enter)));
        assert!(app.pending.is_some(), "应回车后先出确认提示");
        assert!(app.current.is_none(), "确认前不应开始计时");
        // 第二次 Enter：确认执行，任务名固定为类别名
        assert!(app.on_key(key(KeyCode::Enter)));
        match &app.current {
            Some((cat, task, _)) => {
                assert_eq!(cat, "学习");
                assert_eq!(task, "学习", "任务名应固定为类别名");
            }
            None => panic!("应有进行中的会话"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_cancels_start_confirmation_without_quitting() {
        let (mut app, dir) = app("startcancel");
        // 乱码/误粘贴的字符不进任何输入框
        for c in "乱码x@s".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.input, "", "主视图不应积累字符");
        assert!(app.on_key(key(KeyCode::Enter))); // 出提示
        assert!(app.pending.is_some());
        assert!(app.on_key(key(KeyCode::Esc))); // 取消提示，不退出
        assert!(app.pending.is_none());
        assert!(app.current.is_none(), "取消后不应开始");
        assert!(!app.on_key(key(KeyCode::Esc))); // 再按 Esc 才退出
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_s_stops_session() {
        let (mut app, dir) = app("ctrls");
        app.start("学习".to_string(), "x".to_string());
        // Ctrl+S 先出确认提示，Enter 才落盘
        assert!(app.on_key(ctrl(KeyCode::Char('s'))));
        assert!(app.pending.is_some(), "应先出确认提示");
        assert!(app.current.is_some(), "确认前不应结束");
        assert!(app.on_key(key(KeyCode::Enter)));
        assert!(app.current.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_cancels_stop_confirmation_keeps_running() {
        let (mut app, dir) = app("stopcancel");
        app.start("学习".to_string(), "x".to_string());
        assert!(app.on_key(key(KeyCode::Char('s')))); // 出提示
        assert!(app.pending.is_some());
        assert!(app.on_key(key(KeyCode::Esc))); // 取消提示，不退出
        assert!(app.pending.is_none());
        assert!(app.current.is_some(), "取消后任务应继续计时");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Esc：保存当前状态后退出；重启后按 state.toml 恢复进行中的任务与选中类别
    #[test]
    fn esc_saves_state_and_restart_restores_it() {
        let (mut app, dir) = app("escsave");
        app.selected_category = 1;
        app.start("学习".to_string(), "学习".to_string());
        assert!(!app.on_key(key(KeyCode::Esc)), "Esc 应退出");
        // 退出后 state.toml 应含进行中任务（不结算）
        let st = state::load(&dir.join("state.toml")).unwrap();
        assert!(st.running.is_some(), "Esc 退出不应结算进行中的任务");
        assert_eq!(st.selected_category.as_deref(), Some("学习"));
        // 重启：新 App 按原开始时间恢复计时
        let app2 = App::with_paths(test_paths(&dir));
        assert!(app2.current.is_some(), "重启后应恢复进行中的任务");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 收到重复启动通知只提示状态栏，不动应用状态
    #[test]
    fn secondary_launch_sets_status_only() {
        let (mut app, dir) = app("secondary");
        app.start("学习".to_string(), "x".to_string());
        app.on_secondary_launch();
        assert!(app
            .status
            .as_deref()
            .unwrap_or_default()
            .contains("重复启动"));
        assert!(app.current.is_some(), "通知不应影响进行中的任务");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_and_backtab_cycle_categories_with_wrap() {
        let (mut app, dir) = app("tab");
        let n = app.config.categories.len();
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.selected_category, 1);
        for _ in 0..(n - 1) {
            app.on_key(key(KeyCode::Tab));
        }
        // n 个类别之后是「类别菜单」入口（不直接进建类模式）
        assert!(app.is_menu_slot());
        assert!(!app.is_add_mode());
        assert!(!app.menu_open);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.selected_category, 0);
        app.on_key(key(KeyCode::BackTab));
        assert!(app.is_menu_slot());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn digits_and_chars_ignored_in_timer_view() {
        let (mut app, dir) = app("digits");
        // 主视图无输入框：数字与普通字符都不积累（防误触/误粘贴）
        app.on_key(key(KeyCode::Char('3')));
        app.on_key(key(KeyCode::Char('x')));
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.input, "");
        assert_eq!(app.selected_category, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn p_toggles_pie_view() {
        let (mut app, dir) = app("ptoggle");
        assert!(app.on_key(key(KeyCode::Char('p'))));
        assert!(matches!(app.view, View::Pie(PieDim::Task)));
        app.on_key(key(KeyCode::Char('p')));
        assert!(matches!(app.view, View::Timer));
        // 主视图无字符输入，'p' 不会被当文本吞掉
        assert_eq!(app.input, "");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pie_view_c_switches_dim_and_esc_returns() {
        let (mut app, dir) = app("piekeys");
        app.on_key(key(KeyCode::Char('p')));
        app.on_key(key(KeyCode::Char('c')));
        assert!(matches!(app.view, View::Pie(PieDim::Category)));
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(app.view, View::Timer));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_in_timer_quits_but_not_in_pie() {
        let (mut app, dir) = app("esc");
        app.on_key(key(KeyCode::Char('p')));
        assert!(app.on_key(key(KeyCode::Esc)));
        assert!(!app.on_key(key(KeyCode::Esc)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn category_bar_renders_all_categories_with_highlight() {
        let (mut app, dir) = app("catbar");
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        for cat in &app.config.categories {
            assert!(text.contains(cat), "缺少类别 {cat}:\n{text}");
        }
        assert!(text.contains("[睡觉]"), "默认选中项应带括号:\n{text}");
        app.selected_category = 1;
        terminal.draw(|f| draw(f, &app)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("[学习]"), "选中项应跟随:\n{text}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn title_shows_running_category_and_task() {
        let (mut app, dir) = app("title");
        app.start("学习".to_string(), "写代码".to_string());
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        // 任务信息在记录区右上角（计时器 + [类别] 任务名）；主视图已无输入框标题行
        assert!(
            buf_text.contains("[学习] 写代码"),
            "右上角任务信息不对:\n{buf_text}"
        );
        assert!(!buf_text.contains('▌'), "主视图不应有输入光标:\n{buf_text}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn displayed_slogan_is_terminal_normalized() {
        let (mut app, dir) = app("norm");
        app.start("学习".to_string(), "写代码".to_string());
        let backend = TestBackend::new(70, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        // 显示层把 ﾟ 归一化为组合字符，防止宽度模型不一致导致错位丢字
        assert!(
            buf_text.contains(&text::for_terminal(&app.config.start_slogan)),
            "slogan 未归一化:\n{buf_text}"
        );
        assert!(!buf_text.contains('\u{FF9F}'), "显示层不应残留 ﾟ");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restores_selected_category_from_state() {
        let dir = tmp_dir("state-restore");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("state.toml"), "selected_category = \"学习\"\n").unwrap();
        let app = App::with_paths(test_paths(&dir));
        assert_eq!(app.selected_category, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cycling_category_saves_state() {
        let (mut app, dir) = app("state-save");
        app.on_key(key(KeyCode::Tab));
        let st = state::load(&dir.join("state.toml")).unwrap();
        assert_eq!(st.selected_category.as_deref(), Some("学习"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_saved_category_falls_back_to_first() {
        let dir = tmp_dir("state-stale");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("state.toml"),
            "selected_category = \"已删除的类别\"\n",
        )
        .unwrap();
        let app = App::with_paths(test_paths(&dir));
        assert_eq!(app.selected_category, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_category_via_bar_option_persists_everywhere() {
        let (mut app, dir) = app("addcat");
        open_add_mode(&mut app);
        app.input = "写论文".to_string();
        app.on_key(key(KeyCode::Enter));
        assert!(!app.is_add_mode());
        assert!(!app.menu_open, "确认后类别窗口应关闭");
        assert_eq!(app.current_category(), "写论文");
        assert!(app.input.is_empty());
        // config.toml 与 state.toml 都已持久化
        let cfg = config::load_or_create(&dir.join("config.toml")).unwrap();
        assert_eq!(cfg.categories.last().unwrap(), "写论文");
        let st = state::load(&dir.join("state.toml")).unwrap();
        assert_eq!(st.selected_category.as_deref(), Some("写论文"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_existing_category_switches_instead_of_duplicating() {
        let (mut app, dir) = app("adddup");
        let n = app.config.categories.len();
        open_add_mode(&mut app);
        app.input = "学习".to_string();
        app.on_key(key(KeyCode::Enter));
        assert!(!app.is_add_mode());
        assert_eq!(app.config.categories.len(), n);
        assert_eq!(app.current_category(), "学习");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_empty_name_stays_in_add_mode() {
        let (mut app, dir) = app("addempty");
        let n = app.config.categories.len();
        open_add_mode(&mut app);
        app.input = "  ".to_string();
        app.on_key(key(KeyCode::Enter));
        assert!(app.is_add_mode());
        assert_eq!(app.config.categories.len(), n);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_from_add_mode_returns_to_menu_then_timer() {
        let (mut app, dir) = app("addesc");
        open_add_mode(&mut app);
        app.input = "x".to_string();
        // 第一次 Esc：回二级窗口（上一层），不退出
        assert!(app.on_key(key(KeyCode::Esc)));
        assert!(!app.is_add_mode());
        assert!(app.menu_open, "Esc 应返回二级窗口");
        assert_eq!(app.input, "");
        // 第二次 Esc：关窗口
        assert!(app.on_key(key(KeyCode::Esc)));
        assert!(!app.menu_open);
        // 第三次 Esc 才退出
        assert!(!app.on_key(key(KeyCode::Esc)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn p_shortcut_disabled_in_add_mode() {
        let (mut app, dir) = app("addp");
        open_add_mode(&mut app);
        app.on_key(key(KeyCode::Char('p')));
        assert_eq!(app.input, "p");
        assert!(matches!(app.view, View::Timer));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_slot_enter_opens_window_not_add_mode() {
        let (mut app, dir) = app("menuslot");
        let n = app.config.categories.len();
        for _ in 0..n {
            app.on_key(key(KeyCode::Tab));
        }
        assert!(app.is_menu_slot());
        app.on_key(key(KeyCode::Enter));
        assert!(app.menu_open, "类别菜单入口 Enter 应开二级窗口");
        assert!(!app.is_add_mode(), "不应直接进建类模式");
        // 窗口内 Tab/方向键只动菜单选中项，不动类别条
        let sel = app.selected_category;
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.selected_category, sel, "窗口模态应挡住类别条切换");
        // Esc 关窗口回到计时视图（仍在菜单槽位）
        assert!(app.on_key(key(KeyCode::Esc)));
        assert!(!app.menu_open);
        assert!(app.is_menu_slot());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_window_renders_title_and_add_item() {
        let (mut app, dir) = app("menurender");
        let n = app.config.categories.len();
        for _ in 0..n {
            app.on_key(key(KeyCode::Tab));
        }
        app.on_key(key(KeyCode::Enter));
        assert!(app.menu_open);
        let backend = TestBackend::new(90, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        assert!(
            buf_text.contains(MENU_TITLE),
            "窗口缺少标题 {MENU_TITLE}:\n{buf_text}"
        );
        assert!(
            buf_text.contains(ADD_LABEL),
            "窗口缺少添加项 {ADD_LABEL}:\n{buf_text}"
        );
        assert!(
            buf_text.contains("[+添加自定义类别]"),
            "选中项应带括号高亮:\n{buf_text}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_with_empty_input_starts_with_category_as_task() {
        let (mut app, dir) = app("emptytask");
        app.selected_category = 1;
        app.input = "   ".to_string();
        assert!(app.on_key(key(KeyCode::Enter))); // 先出确认
        assert!(app.pending.is_some());
        assert!(app.on_key(key(KeyCode::Enter))); // 确认
        match &app.current {
            Some((cat, task, _)) => {
                assert_eq!(cat, "学习");
                assert_eq!(task, "学习");
            }
            None => panic!("应有进行中的会话"),
        }
        assert_eq!(app.input, "");
        assert!(app.log.iter().any(|l| l.contains("已开始 [学习]")));
        assert!(!app.log.iter().any(|l| l.contains("[学习] 学习")));
        // CSV task 列用类别名
        app.stop();
        let records = storage::load_records(&dir.join("timelog.csv")).unwrap();
        assert_eq!(records[0].task, "学习");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn title_omits_duplicated_task_name() {
        let (mut app, dir) = app("titlededup");
        app.on_key(key(KeyCode::Enter)); // 空输入 → 先出确认
        app.on_key(key(KeyCode::Enter)); // 确认 → 以「睡觉」开始
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        assert!(buf_text.contains("[睡觉]"), "标题不对:\n{buf_text}");
        assert!(!buf_text.contains("[睡觉] 睡觉"), "任务名重复:\n{buf_text}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_clipboard_templates_match_desired_format() {
        use chrono::TimeZone;
        let cfg = Config::default();
        let start = Local.with_ymd_and_hms(2026, 11, 12, 1, 10, 0).unwrap();
        let t = start.format("%H:%M").to_string();
        assert_eq!(
            render_clipboard(
                &cfg.start_clipboard,
                &[
                    ("time", &t),
                    ("start_time", &t),
                    ("end_time", ""),
                    ("task", "睡眠"),
                    ("category", "睡觉"),
                    ("duration", ""),
                    ("slogan", &cfg.start_slogan),
                ],
            ),
            "01:10. 已开始 睡眠\n(σﾟ∀ﾟ)σ哇！ 记录点滴，快乐！"
        );
        let end = Local.with_ymd_and_hms(2026, 11, 12, 11, 46, 0).unwrap();
        let et = end.format("%H:%M").to_string();
        let st = start.format("%H:%M").to_string();
        assert_eq!(
            render_clipboard(
                &cfg.end_clipboard,
                &[
                    ("time", &et),
                    ("start_time", &st),
                    ("end_time", &et),
                    ("task", "睡眠"),
                    ("category", "睡觉"),
                    ("duration", "12小时 40分钟"),
                    ("slogan", &cfg.end_slogan),
                ],
            ),
            "11:46. 已记录 12小时 40分钟 of 睡眠\n٩( ᐛ )( ᐖ )۶ 完成了"
        );
    }

    #[test]
    fn custom_clipboard_template_keeps_own_text() {
        let out = render_clipboard(
            "【{category}】{time} {task} 开工! {slogan}",
            &[
                ("time", "14:16"),
                ("start_time", "14:16"),
                ("end_time", ""),
                ("task", "杂务"),
                ("category", "杂务"),
                ("duration", ""),
                ("slogan", "冲"),
            ],
        );
        assert_eq!(out, "【杂务】14:16 杂务 开工! 冲");
    }

    #[test]
    fn s_stops_when_running_and_input_empty() {
        let (mut app, dir) = app("s-stop");
        app.start("学习".to_string(), "x".to_string());
        // s 先出确认提示
        assert!(app.on_key(key(KeyCode::Char('s'))));
        assert!(app.pending.is_some(), "s 应先出确认提示");
        assert!(app.current.is_some(), "确认前不应结束");
        assert_eq!(app.input, ""); // s 未被输入
        assert!(app.on_key(key(KeyCode::Enter))); // 确认结束
        assert!(app.current.is_none());
        assert_eq!(app.input, "");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn s_ignored_when_idle_and_prompts_stop_when_running() {
        let (mut app, dir) = app("s-type");
        // 空闲时 s 无副作用（主视图不接受字符输入）
        app.on_key(key(KeyCode::Char('s')));
        assert_eq!(app.input, "");
        assert!(app.pending.is_none());
        // 计时中 s = 请求停止，先出确认提示
        app.start("学习".to_string(), "x".to_string());
        assert!(app.on_key(key(KeyCode::Char('s'))));
        assert!(app.pending.is_some());
        assert!(app.current.is_some());
        // 取消，继续计时
        assert!(app.on_key(key(KeyCode::Esc)));
        // Ctrl+S 别名随时可停——同样先出确认
        assert!(app.on_key(ctrl(KeyCode::Char('s'))));
        assert!(app.pending.is_some());
        assert!(app.current.is_some());
        assert!(app.on_key(key(KeyCode::Enter)));
        assert!(app.current.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_elapsed_hms() {
        assert_eq!(format_elapsed(0), "0:00:00");
        assert_eq!(format_elapsed(4523), "1:15:23");
        assert_eq!(format_elapsed(86399), "23:59:59");
        assert_eq!(format_elapsed(90061), "25:01:01");
        assert_eq!(format_elapsed(-5), "0:00:00");
    }

    #[test]
    fn exit_keeps_running_task_and_restart_resumes() {
        let dir = tmp_dir("resume");
        let _ = fs::remove_dir_all(&dir);
        let mut app = App::with_paths(test_paths(&dir));
        app.start("杂务".to_string(), "收拾房间".to_string());
        let start_time = app.current.as_ref().unwrap().2;
        assert!(!app.on_key(key(KeyCode::Esc))); // 退出（不结束会话）
        assert!(app.current.is_some());
        assert!(storage::load_records(&dir.join("timelog.csv"))
            .unwrap()
            .is_empty());
        // 重启：按原开始时间继续计时
        let mut app2 = App::with_paths(test_paths(&dir));
        let (cat, task, start) = app2.current.clone().unwrap();
        assert_eq!((cat.as_str(), task.as_str()), ("杂务", "收拾房间"));
        assert_eq!(start, start_time);
        assert!(app2
            .log
            .iter()
            .any(|l| l.contains("已开始 [杂务] 收拾房间（重启恢复计时）")));
        // 结束后按完整跨度落盘
        app2.stop();
        let records = storage::load_records(&dir.join("timelog.csv")).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].category, "杂务");
        assert_eq!(records[0].task, "收拾房间");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stop_clears_running_state() {
        let (mut app, dir) = app("stopclear");
        app.start("学习".to_string(), "x".to_string());
        app.stop();
        let st = state::load(&dir.join("state.toml")).unwrap();
        assert!(st.running.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_skips_if_session_already_recorded() {
        let dir = tmp_dir("resume-dedup");
        let _ = fs::remove_dir_all(&dir);
        let mut app = App::with_paths(test_paths(&dir));
        app.start("杂务".to_string(), "收拾房间".to_string());
        let (_, _, start_time) = app.current.clone().unwrap();
        app.stop(); // 已落盘
                    // 模拟「写完 CSV 后、清状态前」崩溃残留：手动补回 running
        let mut st = state::load(&dir.join("state.toml")).unwrap();
        st.running = Some(state::RunningTask {
            category: "杂务".to_string(),
            task: "收拾房间".to_string(),
            start: start_time,
        });
        state::save(&dir.join("state.toml"), &st).unwrap();
        let app2 = App::with_paths(test_paths(&dir));
        assert!(app2.current.is_none(), "已落盘的会话不应重复恢复");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timer_shows_task_and_elapsed_in_corner() {
        let (mut app, dir) = app("timer");
        app.start("杂务".to_string(), "收拾房间".to_string());
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        assert!(buf_text.contains("0:00:0"), "计时器缺失:\n{buf_text}");
        assert!(
            buf_text.contains("[杂务] 收拾房间"),
            "计时器未显示任务:\n{buf_text}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn category_bar_renders_add_option() {
        let (app, dir) = app("addbar");
        let backend = TestBackend::new(90, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let buf_text = buffer_text(terminal.backend().buffer());
        // 一级条只放「类别菜单」入口，添加项收进二级窗口
        assert!(
            buf_text.contains(MENU_LABEL),
            "缺少类别菜单入口:\n{buf_text}"
        );
        assert!(
            !buf_text.contains(ADD_LABEL),
            "添加项不应出现在一级条:\n{buf_text}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
