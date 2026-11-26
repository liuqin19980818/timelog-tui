//! 运行状态（`XDG_STATE_HOME/timelog-tui/state.toml`）：
//! 上次选中类别、进行中的任务（含开始时间）等轻量 UI 状态，丢了不影响业务数据。

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// 上次选中的类别（按名字存：config 里类别重排不会错位，改名/删除则回第一个）
    pub selected_category: Option<String>,
    /// 进行中的任务：退出不结算，重启后据此继续计时
    pub running: Option<RunningTask>,
}

/// 进行中的任务。`start` 为本机时间（带时区偏移，如 +08:00），重启后按它累计时长。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunningTask {
    pub category: String,
    pub task: String,
    pub start: DateTime<Local>,
}

pub fn load(path: &Path) -> io::Result<UiState> {
    let text = std::fs::read_to_string(path)?;
    toml::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

pub fn save(path: &Path, state: &UiState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let text = toml::to_string(state).map_err(|e| io::Error::other(e.to_string()))?;
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::fs;

    fn tmp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("timelog-state-test-{}-{tag}", std::process::id()))
    }

    #[test]
    fn save_load_round_trip() {
        let dir = tmp_path("round_trip");
        let path = dir.join("state.toml");
        let _ = fs::remove_dir_all(&dir);
        let st = UiState {
            selected_category: Some("学习".to_string()),
            running: None,
        };
        save(&path, &st).unwrap();
        assert_eq!(load(&path).unwrap(), st);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn running_task_round_trip_keeps_local_time() {
        let dir = tmp_path("running");
        let path = dir.join("state.toml");
        let _ = fs::remove_dir_all(&dir);
        // 东八区本地时间，序列化保留 +08:00 偏移
        let start = Local.with_ymd_and_hms(2026, 11, 12, 14, 4, 40).unwrap();
        let st = UiState {
            selected_category: Some("杂务".to_string()),
            running: Some(RunningTask {
                category: "杂务".to_string(),
                task: "收拾房间".to_string(),
                start,
            }),
        };
        save(&path, &st).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("+08:00"), "start 应带本地时区偏移:\n{text}");
        assert_eq!(load(&path).unwrap(), st);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_file_errors() {
        let path = tmp_path("missing/state.toml");
        let _ = fs::remove_dir_all(tmp_path("missing"));
        assert!(load(&path).is_err());
    }

    #[test]
    fn empty_state_file_parses_to_default() {
        let dir = tmp_path("empty");
        let path = dir.join("state.toml");
        let _ = fs::remove_dir_all(&dir);
        save(&path, &UiState::default()).unwrap();
        assert_eq!(load(&path).unwrap(), UiState::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
