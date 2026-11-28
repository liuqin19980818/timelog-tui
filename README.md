# timelog-tui

Ratatui 终端计时记录 TUI。支持 CSV 持久化、可配置 slogan、活动类型、饼图统计。

## 文件结构

```
timelog-tui/
├── Cargo.toml            # 依赖：ratatui, chrono(serde), csv, serde, toml, arboard, interprocess（+ dev: unicode-width）
└── src/
    ├── main.rs           # App 状态机、按键路由（on_key）、计时视图渲染、剪贴板 to_clipboard
    ├── storage.rs        # CSV 持久化：append_record / load_records / ensure_csv（兼容旧 CSV）
    ├── config.rs         # config.toml 加载/默认值（START_SLOGAN/END_SLOGAN 常量即默认值来源）
    ├── paths.rs          # XDG Base Directory 路径解析
    ├── single_instance.rs # 单实例守卫：OS 级文件锁 + 本地 IPC 通知/唤起
    ├── state.rs          # 运行状态 state.toml（上次选中类别）
    ├── pie.rs            # 饼图视图：聚合（按 task/category）+ 方案 A 扇形渲染
    ├── text.rs           # 渲染层文本归一化（宽度模型不一致字符，见下）
    └── theme.rs          # 配色与渲染样式（蓝白航海系，浅色终端底调校）
```

数据按 XDG Base Directory 规范（freedesktop）分布：

| 类型 | 环境变量 | 默认路径 | 放什么 |
| --- | --- | --- | --- |
| 配置 | `XDG_CONFIG_HOME` | `~/.config/timelog-tui/` | `config.toml`（slogan、categories） |
| 业务数据 | `XDG_DATA_HOME` | `~/.local/share/timelog-tui/` | `timelog.csv`（计时记录主库） |
| 运行状态 | `XDG_STATE_HOME` | `~/.local/state/timelog-tui/` | `state.toml`（上次选中类别 + 进行中任务及开始时间）+ `instance.lock` / `instance.sock`（单实例锁与 IPC） |
| 缓存 | `XDG_CACHE_HOME` | `~/.cache/timelog-tui/` | 暂无（无可重建内容，故不创建） |

环境变量须为绝对路径（相对路径按规范忽略，回退默认）。
启动时自动生成缺失的目录/文件；类别切换即写入 state.toml，下次启动恢复。

**跨重启计时**：开始任务时把（类别、任务、本机开始时间）写入 `state.toml`；
`Esc` 退出不结算，重启后按原开始时间继续计时（记录区右上角显示走动的计时器
`H:MM:SS [类别] 任务`），`Ctrl+S` 结束时按开始到现在的完整时长落盘。

`timelog.csv` 时长按秒存储（`duration_sec`），格式化只在渲染层；
旧 CSV 若无 `category` 列，加载时按 `category="未分类"` 兼容。
每次 `start()/stop()` 先把已结束会话追加写入 CSV（flush 落盘），再更新内存日志。

## 单实例

同一时刻只允许一个实例。第一个实例在 `~/.local/state/timelog-tui/instance.lock` 上持有
操作系统级排他文件锁（unix `flock(2)` / windows `LockFileEx`，标准库 `File::try_lock`），
持有到进程退出；崩溃、`kill -9` 等异常退出由内核自动释放，不会留下“幽灵实例”。
锁文件可能残留，但从不以“文件是否存在”判活——只有实际拿到锁才是主实例。

再次启动时：

1. 新进程拿不到锁 → 通过本地 IPC（`instance.sock`，unix 域套接字 / windows 命名管道）
   向主实例发送 `ACTIVATE`，随后正常退出，不创建第二个实例；
2. 主实例收到后在状态栏提示「检测到重复启动」，并尽力把宿主终端窗口唤到前台（macOS）；
3. 副实例在单实例判定之前不创建、不读写 config.toml / timelog.csv / state.toml，
   应用状态与文件写入始终只有主实例在做。

Esc 退出行为不变：退出前把状态落盘（进行中任务不结算），重启后按 `state.toml` 原样恢复。

**新增依赖**：`interprocess`（纯 Rust、零默认依赖）提供跨平台本地 socket
（macOS/Linux unix 域套接字、Windows 命名管道），避免手写 Win32 命名管道代码；
文件锁用标准库 `File::try_lock`（Rust 1.89+，`rust-version` 已声明），无额外依赖。

**平台限制**：

- 唤到前台只在 macOS 实现：按 `TERM_PROGRAM` 映射 bundle id 用 `open -b` 激活终端应用
  （唤起的是终端应用，不是 TUI 所在的具体窗口）；Linux/Windows 需要 wmctrl / Win32
  窗口句柄，暂不支持唤前台——但重复启动仍会被拦截、正常退出并在主实例状态栏提示。
- `TERM_PROGRAM` 未知的宿主（如 tmux/screen 内）不唤前台，仅提示。
- unix 域套接字路径受 `sun_path` 104 字节限制（macOS）；`XDG_STATE_HOME` 过深时
  自动回退到临时目录（socket 文件名带状态目录散列）。
- 文件锁是建议性锁（advisory）：只防 timelog-tui 自身双开，不防其他程序改写数据文件。

## 键位

| 键 | 行为 |
| --- | --- |
| `Enter` | **先出确认**（帮助行显示「确认开始：[类别]」），再按 `Enter` 才开始/切换任务（自动结束上一个），`Esc` 取消；任务名固定为当前类别名 |
| `s` | **先出结束确认**（帮助行显示「确认结束：… 已计时长」），再按 `Enter` 才落盘；`Ctrl+S` 同（随时可请求停止） |
| `Tab` / `Shift+Tab` | 类别条向前 / 向后循环（首尾相接，含「类别菜单」入口） |
| `Tab` 到「类别菜单」后 `Enter` | 打开居中二级窗口「**自定义任务类别**」（添加自定义类别收进二级，避免计时中误触）；窗口内 `Enter` 进入新建输入态（**全程序唯一可输入文字处**），输入名称后 `Enter` 确认（写入 `config.toml` 并选中），`Esc` 返回菜单项、再 `Esc` 关窗 |
| `p` | 计时视图 ⇄ 饼图视图（`Ctrl+P` 同） |
| `c` | 饼图视图内切换聚合维度（task / category） |
| `Esc` | 饼图视图：返回计时视图；二级菜单：返回计时视图；确认/输入态：取消；计时视图：退出程序（**不结算计时**——进行中的任务写入 `state.toml`，重启后按原开始时间继续） |

主视图**没有任何输入框**：普通字符一律忽略（防误触/误粘贴把乱码存成任务名），
任务名固定为当前类别名；文字输入只存在于「类别菜单 → 添加自定义类别」的窗口内。
类别切换只用 Tab。

## config.toml

```toml
start_slogan = "(σﾟ∀ﾟ)σ哇！ 记录点滴，快乐！"
end_slogan = "٩( ᐛ )( ᐖ )۶ 完成了"

# 剪贴板模板（{...} 会被替换，其余字符原样输出）
start_clipboard = "{time}. 已开始 {task}\n{slogan}"
end_clipboard = "{time}. 已记录 {duration} of {task}\n{slogan}"

# 预设活动类型
categories = ["睡觉", "学习", "杂务", "娱乐", "其他"]
```

首次启动写入上述默认值；缺失字段用内置默认补全。
二级窗口「自定义任务类别」里的「+添加自定义类别」可随时把新类别写回 `config.toml`（保持原版式与注释）。

**剪贴板模板占位符**：`{time}`=本次时间（开始/结束各取自己的时间）、
`{start_time}` / `{end_time}`=起止时间、`{task}`=任务名、`{category}`=类别、
`{duration}`=时长（中文格式，仅结束时有值）、`{slogan}`=对应 slogan。
模板里其余字符（标点、换行、任意文案）原样输出，随时可改成自己想要的格式。默认输出如：

```
01:10. 已开始 睡眠
(σﾟ∀ﾟ)σ哇！ 记录点滴，快乐！
```

剪贴板跨平台：Linux 优先 xclip（fork 常驻，退出后内容仍在，X11/XWayland 通用），xclip 缺失/失败时回退 arboard（纯 Wayland 走 wl-clipboard）；macOS/Windows 直接用 arboard。任何一路失败只在状态栏提示，不影响主流程。

## 配色（theme.rs）

蓝白航海系 / 深邃夜航系双主题，通过配置切换（按浅色/暗色终端底分别调校）：

- `config.toml` 里 `theme = "light"` 或 `"dark"`（默认 light）；
  环境变量 `TIMELOG_THEME` 可临时覆盖，优先级：env > config > 默认。
- light（Konsole enfocado_light 白底）：品牌海蓝 `#289BA1`、选中浅蓝药丸
  `#69B9BD` 底 + 深色字 `#0D2B2F`、边框细淡 `#B4C7CB`、绿 `#2F9E63`。
- dark（enfocado_dark `#181818` 底）：亮海蓝 `#45B6C0`、药丸 `#286983` 底 +
  米白字 `#EBDBB2`、边框 `#504945`、绿 `#98971A`（gruvbox 系，与 enfocado 同族）。
- 两套均：正文用终端默认前景色（高对比），颜色只给强调件；日志动词
  已开始=海蓝 / 已记录=绿，时间戳弱化，slogan 海蓝；状态栏按语义着色
  （错误红 / 成功绿 / 待输入橙）；饼图扇区调色板与主题同族（避开粉/红色系），
  色块字符 + 颜色双重编码。整体调色只动 theme.rs（饼图扇区色在 pie.rs 的
  `palette()`）。

## 渲染层文本归一化（text.rs）

ratatui 的宽度模型（unicode-width）把 `ﾟ` U+FF9F 视为 0 宽并与前一字符合并
成一个字形簇，而 xterm/Konsole/xterm.js 等真实终端按 wcwidth 惯例计 1 列。
两者不一致时 ratatui 的列计算与终端实际光标错位，后续字符会覆盖前面的字符
（默认 slogan 的「哇」会被吃掉）。显示层因此把 `ﾟ/ﾞ` 换成视觉等价的组合字符
U+309A/U+3099（两种模型都算 0 宽），仅影响屏幕显示；CSV 与剪贴板保留原文。

## 饼图（pie.rs，方案 A）

在 `Buffer` 上逐字符画扇形（选它而非 `widgets::Chart` 的理由见文件头注释）：
按 `duration_sec` 聚合，降序，分类 >8 时合并为「其他」（前 7 + 其他）；
图例 `<key>  XX%  (累计 1h23m)`，字符 + 颜色双重区分扇区。
