//! 日志系统初始化
//!
//! 支持：
//! - 落地到文件（按日/按小时/不切割）
//! - 同时输出到控制台（可关闭）
//! - text（默认）或 json 格式
//! - 通过 `[log]` 配置段控制所有选项

use std::path::Path;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use tracing_appender::{
    non_blocking,
    non_blocking::WorkerGuard,
    rolling::{self, Rotation},
};
use tracing_subscriber::{
    fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter,
};

/// `[log]` 配置段
#[derive(Debug, Deserialize)]
pub struct LogConf {
    /// 日志级别：trace | debug | info | warn | error（默认 info）
    pub level: Option<String>,
    /// 日志目录（默认 `logs`）
    pub dir: Option<String>,
    /// 日志文件名前缀（默认 `renet`），切割后格式：`renet.2024-01-01`
    pub filename: Option<String>,
    /// 切割策略：daily | hourly | never（默认 daily）
    pub rotation: Option<String>,
    /// 日志格式：text | json（默认 text）
    pub format: Option<String>,
    /// 是否同时输出到控制台（默认 true）
    pub console: Option<bool>,
}

impl Default for LogConf {
    fn default() -> Self {
        Self {
            level: Some("info".into()),
            dir: Some("logs".into()),
            filename: Some("renet".into()),
            rotation: Some("daily".into()),
            format: Some("text".into()),
            console: Some(true),
        }
    }
}

/// 初始化全局日志系统，返回 `WorkerGuard`。
///
/// **必须将返回值绑定到 `main` 中的变量**（不能用 `_`），否则后台写入线程会
/// 立即停止，文件日志无法正常落盘：
///
/// ```rust,ignore
/// let _guard = init_logging(&cfg)?;
/// ```
pub fn init_logging(cfg: &LogConf) -> Result<WorkerGuard> {
    let level = cfg.level.as_deref().unwrap_or("info");
    let dir = cfg.dir.as_deref().unwrap_or("logs");
    let filename = cfg.filename.as_deref().unwrap_or("renet");
    let rotation_str = cfg.rotation.as_deref().unwrap_or("daily");
    let json_format = cfg.format.as_deref().unwrap_or("text") == "json";
    let show_console = cfg.console.unwrap_or(true);

    // 创建日志目录
    std::fs::create_dir_all(dir)
        .with_context(|| format!("logging: cannot create log dir `{}`", dir))?;

    // 日志切割策略
    let rotation = match rotation_str {
        "hourly" => Rotation::HOURLY,
        "never" => Rotation::NEVER,
        _ => Rotation::DAILY,
    };

    // 文件 Appender（非阻塞）
    let appender = rolling::RollingFileAppender::new(rotation, dir, filename);
    let (file_writer, guard) = non_blocking(appender);

    // 日志过滤
    let env_filter = EnvFilter::try_new(level).unwrap_or_else(|_| {
        eprintln!("[logging] invalid log level `{}`, falling back to info", level);
        EnvFilter::new("info")
    });

    // 构建 subscriber
    // 四种组合：(json|text) x (console|no console)
    let log_dir_display = Path::new(dir)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(dir).to_path_buf())
        .display()
        .to_string();

    match (json_format, show_console) {
        (true, true) => {
            tracing_subscriber::registry()
                .with(env_filter)
                // 文件 JSON 层
                .with(
                    fmt::layer()
                        .json()
                        .with_writer(file_writer)
                        .with_ansi(false)
                        .with_current_span(true)
                        .with_span_list(false),
                )
                // 控制台 JSON 层
                .with(
                    fmt::layer()
                        .json()
                        .with_ansi(false)
                        .with_current_span(true)
                        .with_span_list(false),
                )
                .init();
        }
        (true, false) => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(
                    fmt::layer()
                        .json()
                        .with_writer(file_writer)
                        .with_ansi(false)
                        .with_current_span(true)
                        .with_span_list(false),
                )
                .init();
        }
        (false, true) => {
            tracing_subscriber::registry()
                .with(env_filter)
                // 文件 text 层（无颜色，带目标模块 + 线程 ID）
                .with(
                    fmt::layer()
                        .with_writer(file_writer)
                        .with_ansi(false)
                        .with_target(true)
                        .with_thread_ids(true)
                        .with_thread_names(false),
                )
                // 控制台 text 层（带颜色）
                .with(
                    fmt::layer()
                        .with_ansi(true)
                        .with_target(true),
                )
                .init();
        }
        (false, false) => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(
                    fmt::layer()
                        .with_writer(file_writer)
                        .with_ansi(false)
                        .with_target(true)
                        .with_thread_ids(true)
                        .with_thread_names(false),
                )
                .init();
        }
    }

    eprintln!(
        "[logging] initialized: level={} dir={} rotation={} format={} console={}",
        level,
        log_dir_display,
        rotation_str,
        if json_format { "json" } else { "text" },
        show_console
    );

    Ok(guard)
}
