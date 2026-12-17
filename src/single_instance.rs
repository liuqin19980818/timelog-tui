//! 单实例守卫：OS 级文件锁 + 本地 IPC 通知。
//!
//! 机制：
//! - **锁**：对 `instance.lock` 加排他文件锁（unix `flock(2)` / windows `LockFileEx`，
//!   标准库 `std::fs::File::try_lock`），锁由持有进程的文件句柄持有到进程退出；
//!   崩溃、`kill -9` 等异常退出由内核自动释放，**不会**留下“幽灵实例”。
//!   锁文件可能残留，但**从不**以“文件是否存在”判活——只有实际拿到锁才是主实例。
//! - **IPC**：主实例在 `instance.sock`（unix 域套接字 / windows 命名管道，由
//!   `interprocess` 按平台统一映射）上监听；副实例连接后发送一行 `ACTIVATE\n`，
//!   主实例收到后唤起宿主终端窗口并给状态栏提示，副实例随即正常退出。
//! - **独占写**：单实例判定发生在 `App::new()` 之前，副实例不创建、不读写
//!   config.toml / timelog.csv / state.toml，应用状态始终只有主实例在写。

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use interprocess::local_socket::{
    prelude::*, ConnectOptions, GenericFilePath, Listener, ListenerOptions, Name, Stream,
};

use crate::paths::Paths;

/// IPC 协议：一行文本消息。当前只有 `ACTIVATE`，未知内容直接忽略（向前兼容）。
const MSG_ACTIVATE: &str = "ACTIVATE";
/// 副实例连接重试次数与间隔（主实例可能刚拿到锁、监听线程尚未就绪）
const CONNECT_RETRIES: u32 = 10;
const CONNECT_INTERVAL: Duration = Duration::from_millis(100);

/// 主实例收到的 IPC 消息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// 用户再次启动了程序：唤起窗口 + 状态栏提示。
    Activate,
}

/// 主实例守卫：持有 OS 级排他锁直到进程退出（句柄 drop 即释放）。
pub struct Instance {
    _lock: File,
    rx: Receiver<Message>,
}

impl Instance {
    /// 非阻塞取一条 IPC 消息（主循环每帧调用）。
    pub fn try_recv(&self) -> Option<Message> {
        match self.rx.try_recv() {
            Ok(msg) => Some(msg),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }
}

/// [`acquire`] 的结果。
pub enum Outcome {
    /// 本进程是主实例：持有锁与 IPC 监听。
    Primary(Instance),
    /// 已有主实例在运行；已尽力通过 IPC 通知它（通知失败也照样退出，绝不双开）。
    Notified,
}

/// 抢占单实例锁。
///
/// 拿到锁 → [`Outcome::Primary`]（锁持有到进程退出，异常退出由内核自动释放）；
/// 没拿到 → 尽力通知已有实例后返回 [`Outcome::Notified`]，调用方应直接退出。
pub fn acquire(paths: &Paths) -> io::Result<Outcome> {
    if let Some(parent) = paths.lock.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&paths.lock)?;
    match lock.try_lock() {
        Ok(()) => Ok(Outcome::Primary(start_instance(lock, paths))),
        Err(TryLockError::WouldBlock) => {
            // 已有主实例：通知它（尽力而为），本进程正常退出
            let _ = notify(paths);
            Ok(Outcome::Notified)
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// 副实例 → 主实例：连接 IPC 发送 `ACTIVATE`（短重试覆盖主实例启动窗口）。
pub fn notify(paths: &Paths) -> io::Result<()> {
    let sock = sock_path(paths);
    let mut last_err = None;
    for _ in 0..CONNECT_RETRIES {
        match connect(&sock) {
            Ok(mut stream) => {
                stream.write_all(format!("{MSG_ACTIVATE}\n").as_bytes())?;
                let _ = stream.flush();
                return Ok(());
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(CONNECT_INTERVAL);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("notify: connect failed")))
}

/// 尽力把宿主终端窗口唤到前台（best-effort，失败不影响主流程）。
///
/// TUI 寄生在终端窗口内，拿不到自己的窗口句柄，只能唤起整个终端应用：
/// macOS 按 `TERM_PROGRAM` 映射 bundle id 用 `open -b` 激活；Linux/Windows
/// 需要 wmctrl / Win32 窗口句柄，暂不支持（见 README「单实例」）。
pub fn bring_to_front() {
    #[cfg(target_os = "macos")]
    {
        let bundle = match std::env::var("TERM_PROGRAM").as_deref() {
            Ok("Apple_Terminal") => Some("com.apple.Terminal"),
            Ok("iTerm.app") => Some("com.googlecode.iterm2"),
            Ok("WezTerm") => Some("com.github.wez.wezterm"),
            Ok("vscode") => Some("com.microsoft.VSCode"),
            Ok("Alacritty") => Some("org.alacritty"),
            Ok("kitty") => Some("net.kovidgian.kitty"),
            Ok("WarpTerminal") => Some("dev.warp.Warp-Stable"),
            _ => None,
        };
        if let Some(b) = bundle {
            let _ = std::process::Command::new("open").args(["-b", b]).status();
        }
    }
}

/// 拿到锁后启动 IPC 监听线程。监听失败（如文件系统不支持套接字）不致命：
/// 锁已保证单实例，只是少了被副实例唤起的能力。
fn start_instance(lock: File, paths: &Paths) -> Instance {
    let (tx, rx) = mpsc::channel();
    if let Some(listener) = bind_listener(&sock_path(paths)) {
        std::thread::spawn(move || {
            for conn in listener {
                let Ok(mut stream) = conn else { continue };
                if recv_message(&mut stream) == Some(Message::Activate) {
                    // 主实例已退出（receiver 被 drop）时结束监听线程
                    if tx.send(Message::Activate).is_err() {
                        break;
                    }
                }
            }
        });
    }
    Instance { _lock: lock, rx }
}

/// 绑定 IPC 监听；崩溃残留的 socket 文件（unix）删掉重建一次——
/// 此刻本进程已持有锁，不可能有活实例在监听。
fn bind_listener(sock: &Path) -> Option<Listener> {
    for attempt in 0..2 {
        match sock_name(sock) {
            None => return None,
            Some(name) => match ListenerOptions::new().name(name).create_sync() {
                Ok(listener) => return Some(listener),
                Err(_) if attempt == 0 => {
                    #[cfg(unix)]
                    let _ = fs::remove_file(sock);
                }
                Err(_) => return None,
            },
        }
    }
    None
}

fn connect(sock: &Path) -> io::Result<Stream> {
    let name = sock_name(sock).ok_or_else(|| io::Error::other("notify: invalid socket name"))?;
    ConnectOptions::new().name(name).connect_sync()
}

fn recv_message(stream: &mut Stream) -> Option<Message> {
    let mut buf = [0u8; 64];
    let n = stream.read(&mut buf).ok()?;
    let line = std::str::from_utf8(&buf[..n]).ok()?.trim();
    (line == MSG_ACTIVATE).then_some(Message::Activate)
}

/// `GenericFilePath` 把文件路径映射为平台本地 socket 名：
/// unix 直接是套接字文件路径，windows 映射为命名管道名——一套代码跨平台。
fn sock_name(sock: &Path) -> Option<Name<'_>> {
    sock.to_fs_name::<GenericFilePath>().ok()
}

fn sock_path(paths: &Paths) -> PathBuf {
    #[cfg(unix)]
    {
        // unix(4)：sockaddr_un.sun_path 仅 104 字节（macOS），超长路径回退临时目录，
        // 文件名带路径散列防多用户/多实例目录冲突。
        const MAX_LEN: usize = 100;
        if paths.sock.as_os_str().len() > MAX_LEN {
            return std::env::temp_dir().join(format!(
                "timelog-tui-{:08x}.sock",
                fnv1a(&paths.sock.to_string_lossy())
            ));
        }
    }
    paths.sock.clone()
}

/// FNV-1a 32 位散列（仅用于 socket 回退文件名，无密码学用途）。
fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn tmp_paths(tag: &str) -> Paths {
        let dir = std::env::temp_dir().join(format!("timelog-si-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Paths {
            config: dir.join("config.toml"),
            csv: dir.join("timelog.csv"),
            state: dir.join("state.toml"),
            lock: dir.join("instance.lock"),
            sock: dir.join("instance.sock"),
        }
    }

    fn cleanup(paths: &Paths) {
        if let Some(parent) = paths.lock.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    /// 同一时刻只有一个进程能拿到锁：第二个 acquire 必须是 Notified
    #[test]
    fn second_acquire_is_notified_while_primary_holds_lock() {
        let paths = tmp_paths("exclusive");
        let first = acquire(&paths).unwrap();
        assert!(matches!(first, Outcome::Primary(_)));
        let second = acquire(&paths).unwrap();
        assert!(matches!(second, Outcome::Notified));
        drop(first);
        cleanup(&paths);
    }

    /// 锁随句柄释放：模拟 Esc 退出/崩溃后重启，能重新成为主实例
    #[test]
    fn lock_released_on_drop_allows_restart() {
        let paths = tmp_paths("restart");
        let first = acquire(&paths).unwrap();
        drop(first);
        match acquire(&paths).unwrap() {
            Outcome::Primary(_) => {}
            Outcome::Notified => panic!("锁已释放，应能再次成为主实例"),
        }
        cleanup(&paths);
    }

    /// 异常退出残留的锁文件（无锁被持有）不得永久误判为已有实例
    #[test]
    fn stale_lock_file_does_not_block_startup() {
        let paths = tmp_paths("stale");
        fs::create_dir_all(paths.lock.parent().unwrap()).unwrap();
        fs::write(&paths.lock, b"").unwrap();
        assert!(matches!(acquire(&paths).unwrap(), Outcome::Primary(_)));
        cleanup(&paths);
    }

    /// 副实例的 IPC 通知应送达主实例
    #[test]
    fn notify_delivers_activate_to_primary() {
        let paths = tmp_paths("ipc");
        let inst = match acquire(&paths).unwrap() {
            Outcome::Primary(i) => i,
            Outcome::Notified => panic!("应拿到锁"),
        };
        notify(&paths).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(Message::Activate) = inst.try_recv() {
                break;
            }
            assert!(Instant::now() < deadline, "主实例未收到 Activate");
            std::thread::sleep(Duration::from_millis(50));
        }
        cleanup(&paths);
    }

    /// 主实例监听不可用时（如文件系统不支持套接字），副实例仍正常退出而不是双开
    #[test]
    fn secondary_exits_even_if_notify_fails() {
        let paths = tmp_paths("notify-fail");
        // 只占锁、不建监听，模拟监听异常的主实例
        fs::create_dir_all(paths.lock.parent().unwrap()).unwrap();
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&paths.lock)
            .unwrap();
        lock.try_lock().unwrap();
        let outcome = acquire(&paths).unwrap();
        assert!(matches!(outcome, Outcome::Notified));
        drop(lock);
        cleanup(&paths);
    }
}
