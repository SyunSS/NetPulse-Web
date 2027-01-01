mod api;
mod capture;
mod config;
mod database;
mod engines;
mod executor;
mod login_browser;
mod measurement;
mod models;
mod plans;
mod platforms;
mod report;
mod services;
mod storage;
mod utils;
mod v2;
mod worker;

use std::net::SocketAddr;
use std::sync::Arc;

use tokio::sync::{broadcast, mpsc};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};

use crate::config::AppConfig;
use crate::database::init_db;
use crate::utils::ratelimit::RateLimiter;
use crate::utils::response::AppState;
use crate::worker::TaskWorker;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // 确保 config/config.toml 存在，不存在则写入默认配置
    let config_dir = std::path::Path::new("config");
    let config_file = config_dir.join("config.toml");
    if !config_file.exists() {
        std::fs::create_dir_all(config_dir)?;
        let default_config = include_str!("../config.toml");
        // 用随机生成的密钥替换默认 JWT secret
        let random_secret = uuid::Uuid::new_v4().to_string();
        let config_content = default_config.replace(
            "secret = \"netpulse-jwt-secret-change-in-production\"",
            &format!("secret = \"{}\"", random_secret),
        );
        std::fs::write(&config_file, config_content)?;
        println!(
            "默认配置文件已创建: {}（JWT 密钥已随机生成）",
            config_file.display()
        );
    }

    let config = AppConfig::load()?;

    init_logging(&config.logging);

    info!("NetPulse Web 启动中...");

    info!("配置加载完成，监听地址: {}", config.server_addr());

    crate::storage::StorageManager::ensure_dir(&config.storage.screenshot_dir)?;
    crate::storage::StorageManager::ensure_dir(&config.storage.excel_dir)?;
    crate::storage::StorageManager::ensure_dir(&config.storage.secure_dir)?;

    let db_pool = init_db(config.database_path()).await?;
    info!("数据库初始化完成");
    let legacy_plans = crate::plans::import_legacy_plans(&db_pool).await?;
    info!(
        "旧计划迁移完成: 新增 {} 个计划、{} 个目标项；跳过 {} 个计划",
        legacy_plans.imported_plans,
        legacy_plans.imported_items,
        legacy_plans.skipped_plans
    );

    let (task_tx, task_rx) = mpsc::channel::<crate::utils::response::TaskJob>(32);
    let (progress_tx, _) = broadcast::channel::<crate::utils::response::ProgressMessage>(256);
    let (cancel_tx, _) = broadcast::channel::<String>(64);
    info!("消息通道已创建");

    let cancel_rx = cancel_tx.subscribe();
    let worker = TaskWorker::new(
        db_pool.clone(),
        Arc::new(config.clone()),
        task_rx,
        progress_tx.clone(),
        cancel_rx,
    );
    worker.start();
    info!("TaskWorker 已启动");

    let rate_limiter = std::sync::Arc::new(RateLimiter::new(10, 60)); // 每分钟10次

    let executor = match crate::executor::Executor::new(
        db_pool.clone(),
        crate::executor::ExecutorConfig::from_app_config(&config),
    ) {
        Ok(executor) => {
            let executor = Arc::new(executor);
            match executor.start().await {
                Ok(()) => {
                    info!("V2 Executor 已启动");
                    Some(executor)
                }
                Err(error) => {
                    warn!("V2 Executor 启动失败: {error}");
                    None
                }
            }
        }
        Err(error) => {
            warn!("V2 Executor 初始化失败: {error}");
            None
        }
    };
    let task_executor: Option<Arc<dyn crate::v2::executor::TaskExecutor>> = executor
        .as_ref()
        .map(|executor| executor.clone() as Arc<dyn crate::v2::executor::TaskExecutor>);
    let plan_scheduler = crate::plans::scheduler::spawn(db_pool.clone(), task_executor.clone());
    info!("V2 PlanScheduler 已启动");

    let state = AppState {
        db: db_pool,
        config: config.clone(),
        task_tx,
        progress_tx,
        cancel_tx,
        rate_limiter,
        task_executor,
    };
    let login_browser = Arc::new(crate::login_browser::LoginBrowserManager::new(
        crate::login_browser::LoginBrowserConfig::from_app_config(&config),
    ));

    // The development server uses Vite's same-origin proxy. Do not reflect
    // arbitrary origins; deployments that need cross-origin access should
    // terminate CORS at their trusted reverse proxy.
    let app = api::build_router_with_login_browser(state, login_browser.clone())
        .layer(CorsLayer::new().allow_methods(Any).allow_headers(Any));

    let app = if std::path::Path::new("frontend-dist").exists() {
        info!("前端静态文件模式已启用 (frontend-dist/)");
        app.fallback_service(
            ServeDir::new("frontend-dist").fallback(ServeFile::new("frontend-dist/index.html")),
        )
    } else {
        app
    };

    let addr: SocketAddr = config.server_addr().parse()?;
    info!("服务器启动: http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let serve_result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await;
    if let Some(executor) = executor {
        if let Err(error) = executor.shutdown().await {
            warn!("V2 Executor 关闭失败: {error}");
        }
    }
    plan_scheduler.abort();
    login_browser.shutdown().await;
    serve_result?;

    Ok(())
}

fn init_logging(log_cfg: &crate::config::LoggingConfig) {
    use tracing_appender::rolling;
    use tracing_subscriber::{fmt, prelude::*, EnvFilter};

    let mut filter: EnvFilter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&log_cfg.level));
    filter = filter
        .add_directive("tungstenite=warn".parse().unwrap())
        .add_directive("chromiumoxide=off".parse().unwrap());

    let is_json = log_cfg.format.as_str() == "json";

    match (log_cfg.console, log_cfg.file) {
        (true, true) => {
            let console_layer: Box<dyn tracing_subscriber::Layer<_> + Send + Sync> = if is_json {
                Box::new(
                    fmt::layer()
                        .json()
                        .with_target(false)
                        .with_writer(std::io::stdout),
                )
            } else {
                Box::new(
                    fmt::layer()
                        .compact()
                        .with_target(false)
                        .with_writer(std::io::stdout),
                )
            };
            let file_layer: Box<dyn tracing_subscriber::Layer<_> + Send + Sync> = if is_json {
                let file = rolling::daily(&log_cfg.file_dir, "netpulse.log");
                Box::new(fmt::layer().json().with_target(false).with_writer(file))
            } else {
                let file = rolling::daily(&log_cfg.file_dir, "netpulse.log");
                Box::new(
                    fmt::layer()
                        .with_target(false)
                        .with_ansi(false)
                        .with_writer(file),
                )
            };
            tracing_subscriber::registry()
                .with(console_layer)
                .with(file_layer)
                .with(filter)
                .init();
        }
        (true, false) => {
            if is_json {
                tracing_subscriber::registry()
                    .with(
                        fmt::layer()
                            .json()
                            .with_target(false)
                            .with_writer(std::io::stdout),
                    )
                    .with(filter)
                    .init();
            } else {
                tracing_subscriber::registry()
                    .with(
                        fmt::layer()
                            .compact()
                            .with_target(false)
                            .with_writer(std::io::stdout),
                    )
                    .with(filter)
                    .init();
            }
        }
        (false, true) => {
            if is_json {
                let file = rolling::daily(&log_cfg.file_dir, "netpulse.log");
                tracing_subscriber::registry()
                    .with(fmt::layer().json().with_target(false).with_writer(file))
                    .with(filter)
                    .init();
            } else {
                let file = rolling::daily(&log_cfg.file_dir, "netpulse.log");
                tracing_subscriber::registry()
                    .with(
                        fmt::layer()
                            .with_target(false)
                            .with_ansi(false)
                            .with_writer(file),
                    )
                    .with(filter)
                    .init();
            }
        }
        (false, false) => {
            tracing_subscriber::registry().with(filter).init();
        }
    }
}
