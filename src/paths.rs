//! XDG Base Directory 路径（freedesktop 规范）
//!
//! | 类型 | 环境变量 | 默认路径 | 本项目放什么 |
//! | --- | --- | --- | --- |
//! | 配置 | `XDG_CONFIG_HOME` | `~/.config/timelog-tui/` | `config.toml` |
//! | 业务数据 | `XDG_DATA_HOME` | `~/.local/share/timelog-tui/` | `timelog.csv` |
//! | 运行状态 | `XDG_STATE_HOME` | `~/.local/state/timelog-tui/` | `state.toml`（上次选中类别）+ `instance.lock` / `instance.sock`（单实例锁与 IPC） |
//! | 缓存 | `XDG_CACHE_HOME` | `~/.cache/timelog-tui/` | 暂无（无可重建内容，故不创建） |

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    /// config.toml
    pub config: PathBuf,
    /// timelog.csv
    pub csv: PathBuf,
    /// state.toml
    pub state: PathBuf,
    /// instance.lock（单实例 OS 级文件锁的载体；不以文件存在与否判活）
    pub lock: PathBuf,
    /// instance.sock（单实例 IPC：unix 域套接字 / windows 命名管道名）
    pub sock: PathBuf,
}

impl Paths {
    /// 按 XDG 规范解析三类路径（缓存暂未使用）。
    pub fn resolve() -> Paths {
        let app = "timelog-tui";
        let state_dir = xdg_dir("XDG_STATE_HOME", ".local/state").join(app);
        Paths {
            config: xdg_dir("XDG_CONFIG_HOME", ".config")
                .join(app)
                .join("config.toml"),
            csv: xdg_dir("XDG_DATA_HOME", ".local/share")
                .join(app)
                .join("timelog.csv"),
            state: state_dir.join("state.toml"),
            lock: state_dir.join("instance.lock"),
            sock: state_dir.join("instance.sock"),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// `$XDG_*_HOME`（须为绝对路径，相对路径按规范视为未设置）+ `/<fallback>`。
fn xdg_dir(env_key: &str, fallback_rel: &str) -> PathBuf {
    if let Some(v) = std::env::var_os(env_key) {
        let p = PathBuf::from(v);
        if p.is_absolute() {
            return p;
        }
    }
    home().join(fallback_rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_env_absolute_overrides_and_relative_is_ignored() {
        // env 是进程级的；本测试只用私有变量名，顺序执行，避免与其他测试互相影响
        std::env::set_var("XDG_TESTCFG", "/tmp/xdg-cfg-test");
        assert_eq!(
            xdg_dir("XDG_TESTCFG", ".config"),
            PathBuf::from("/tmp/xdg-cfg-test")
        );
        std::env::set_var("XDG_TESTCFG", "relative/path");
        assert_eq!(xdg_dir("XDG_TESTCFG", ".config"), home().join(".config"));
        std::env::remove_var("XDG_TESTCFG");
        assert_eq!(xdg_dir("XDG_TESTCFG", ".config"), home().join(".config"));
    }

    #[test]
    fn resolve_puts_files_in_xdg_dirs() {
        let p = Paths::resolve();
        assert!(
            p.config.ends_with("timelog-tui/config.toml"),
            "{:?}",
            p.config
        );
        assert!(p.csv.ends_with("timelog-tui/timelog.csv"), "{:?}", p.csv);
        assert!(p.state.ends_with("timelog-tui/state.toml"), "{:?}", p.state);
        assert!(
            p.lock.ends_with("timelog-tui/instance.lock"),
            "{:?}",
            p.lock
        );
        assert!(
            p.sock.ends_with("timelog-tui/instance.sock"),
            "{:?}",
            p.sock
        );
    }
}
