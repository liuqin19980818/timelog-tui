//! CSV 持久化：`~/local/timelog-tui/timelog.csv`
//!
//! 表头固定为 `date,start,end,category,task,duration_sec`，
//! 时长以秒存储（`duration_sec`），格式化只在 UI/渲染层做。
//! 旧 CSV 若缺少 `category` 列，加载时按 `category="未分类"` 兼容。

use chrono::NaiveDate;
use std::fs::OpenOptions;
use std::io;
use std::path::Path;

pub const DEFAULT_CATEGORY: &str = "未分类";

pub const CSV_HEADER: [&str; 6] = ["date", "start", "end", "category", "task", "duration_sec"];

/// 一条已结束的计时会话。
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Record {
    pub date: NaiveDate,
    pub start: String,
    pub end: String,
    /// 旧 CSV 可能没有该列，缺省为 "未分类"
    #[serde(default = "default_category")]
    pub category: String,
    pub task: String,
    pub duration_sec: i64,
}

pub fn default_category() -> String {
    DEFAULT_CATEGORY.to_string()
}

/// 确保 CSV 文件存在（含父目录）；新建时写入表头。
pub fn ensure_csv(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    if file.metadata()?.len() == 0 {
        let mut wtr = csv::Writer::from_writer(file);
        wtr.write_record(CSV_HEADER)?;
        wtr.flush()?;
    }
    Ok(())
}

/// 追加一条记录并 flush 落盘。
pub fn append_record(path: &Path, record: &Record) -> io::Result<()> {
    ensure_csv(path)?;
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut wtr = csv::Writer::from_writer(file);
    wtr.write_record([
        record.date.format("%Y-%m-%d").to_string(),
        record.start.clone(),
        record.end.clone(),
        record.category.clone(),
        record.task.clone(),
        record.duration_sec.to_string(),
    ])
    .map_err(|e| io::Error::other(e.to_string()))?;
    // 立即冲刷 csv 内部缓冲与底层文件，保证落盘
    wtr.flush()?;
    Ok(())
}

/// 加载全部记录；文件不存在时返回空 Vec。
pub fn load_records(path: &Path) -> io::Result<Vec<Record>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(path)?;
    let mut out = Vec::new();
    for result in rdr.deserialize::<Record>() {
        let record =
            result.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        out.push(record);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("timelog-storage-test-{}-{tag}", std::process::id()))
    }

    fn sample(category: &str, task: &str, duration_sec: i64) -> Record {
        Record {
            date: NaiveDate::from_ymd_opt(2026, 11, 12).unwrap(),
            start: "09:00:00".to_string(),
            end: "10:30:00".to_string(),
            category: category.to_string(),
            task: task.to_string(),
            duration_sec,
        }
    }

    #[test]
    fn append_and_load_round_trip() {
        let path = tmp_path("round_trip.csv");
        let _ = fs::remove_file(&path);
        let rec = sample("学习", "写代码", 5400);
        append_record(&path, &rec).unwrap();
        let loaded = load_records(&path).unwrap();
        assert_eq!(loaded, vec![rec]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn ensure_csv_creates_dirs_and_header() {
        let dir = tmp_path("nested/deep");
        let path = dir.join("timelog.csv");
        let _ = fs::remove_dir_all(&dir);
        ensure_csv(&path).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.trim(), "date,start,end,category,task,duration_sec");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_twice_writes_header_only_once() {
        let path = tmp_path("header_once.csv");
        let _ = fs::remove_file(&path);
        append_record(&path, &sample("学习", "a", 60)).unwrap();
        append_record(&path, &sample("娱乐", "b", 90)).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "date,start,end,category,task,duration_sec");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn old_csv_without_category_column_defaults_to_uncategorized() {
        let path = tmp_path("old_format.csv");
        fs::write(
            &path,
            "date,start,end,task,duration_sec\n2026-11-12,09:00:00,10:00:00,写代码,3600\n",
        )
        .unwrap();
        let loaded = load_records(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].category, DEFAULT_CATEGORY);
        assert_eq!(loaded[0].task, "写代码");
        assert_eq!(loaded[0].duration_sec, 3600);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_missing_file_returns_empty_vec() {
        let path = tmp_path("definitely_missing.csv");
        let _ = fs::remove_file(&path);
        let loaded = load_records(&path).unwrap();
        assert!(loaded.is_empty());
    }
}
