use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use tracing::info;

/// 初始化数据库连接池并执行迁移
pub async fn init_db(path: &str) -> anyhow::Result<SqlitePool> {
    // 确保数据库目录存在
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("PRAGMA foreign_keys=ON;").execute(conn).await?;
                Ok(())
            })
        })
        .connect(&format!("sqlite:{}?mode=rwc", path))
        .await?;

    // 启用 WAL 模式和 foreign keys
    sqlx::query("PRAGMA journal_mode=WAL;")
        .execute(&pool)
        .await?;
    info!("数据库连接已建立: {}", path);

    // 执行建表迁移
    run_migrations(&pool).await?;

    Ok(pool)
}

/// 执行数据库迁移（建表）
async fn run_migrations(pool: &SqlitePool) -> anyhow::Result<()> {
    let migrations = vec![
        // users 表
        r#"
        CREATE TABLE IF NOT EXISTS users (
            id TEXT PRIMARY KEY,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'user',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        "#,
        r#"
        CREATE TABLE IF NOT EXISTS mcp_keys (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            scope TEXT NOT NULL CHECK (scope IN ('read', 'execute', 'plans')),
            prefix TEXT NOT NULL,
            token_hash BLOB NOT NULL UNIQUE,
            created_at TEXT NOT NULL
        );
        "#,
        "CREATE INDEX IF NOT EXISTS mcp_keys_by_user ON mcp_keys(user_id, created_at DESC)",
        // system_setting 表
        r#"
        CREATE TABLE IF NOT EXISTS system_setting (
            id TEXT PRIMARY KEY,
            key TEXT NOT NULL UNIQUE,
            value TEXT NOT NULL,
            description TEXT,
            updated_at TEXT NOT NULL
        );
        "#,
        // metric_definition 表
        r#"
        CREATE TABLE IF NOT EXISTS metric_definition (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL,
            category TEXT NOT NULL,
            collector TEXT NOT NULL,
            description TEXT,
            cost_level TEXT DEFAULT 'low',
            default_enable INTEGER DEFAULT 1
        );
        "#,
        // metric_profile 表
        r#"
        CREATE TABLE IF NOT EXISTS metric_profile (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT,
            metric_ids TEXT NOT NULL DEFAULT '[]',
            user_id TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id)
        );
        "#,
    ];

    for sql in migrations {
        sqlx::query(sql).execute(pool).await?;
    }

    // 种子数据：默认指标定义
    seed_metric_definitions(pool).await?;

    crate::measurement::repository::ensure_schema(pool)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    info!("数据库迁移完成");
    Ok(())
}

/// 种子数据：插入默认指标定义（幂等）
async fn seed_metric_definitions(pool: &SqlitePool) -> anyhow::Result<()> {
    let count: i32 = sqlx::query_scalar("SELECT COUNT(*) FROM metric_definition")
        .fetch_one(pool)
        .await?;
    if count > 0 {
        return Ok(());
    }

    let defs = [
        (
            "dns_time",
            "DNS解析时延",
            "network",
            "DnsEngine",
            "DNS 解析耗时",
        ),
        (
            "tcp_time",
            "TCP连接时延",
            "network",
            "HttpEngine",
            "TCP 握手耗时",
        ),
        (
            "tls_time",
            "TLS握手时延",
            "network",
            "HttpEngine",
            "TLS 握手耗时",
        ),
        (
            "ttfb",
            "首包时延",
            "network",
            "HttpEngine",
            "首字节响应时间",
        ),
        (
            "http_status",
            "HTTP状态码",
            "network",
            "HttpEngine",
            "HTTP 状态码",
        ),
        (
            "fcp",
            "首屏时延(FCP)",
            "page",
            "PageCollector",
            "First Contentful Paint",
        ),
        (
            "dom_load",
            "DOM加载时延",
            "page",
            "PageCollector",
            "DOMContentLoaded",
        ),
        (
            "load_time",
            "首页时延",
            "page",
            "PageCollector",
            "Load Event 时间",
        ),
        (
            "lcp",
            "最大内容绘制",
            "performance",
            "TraceCollector",
            "Largest Contentful Paint",
        ),
        (
            "cls",
            "累计布局偏移",
            "performance",
            "TraceCollector",
            "Cumulative Layout Shift",
        ),
        (
            "total_size",
            "页面总大小",
            "resource",
            "NetworkCollector",
            "所有资源总大小",
        ),
        (
            "html_size",
            "HTML大小",
            "resource",
            "NetworkCollector",
            "HTML 文档大小",
        ),
        (
            "css_size",
            "CSS大小",
            "resource",
            "NetworkCollector",
            "样式表总大小",
        ),
        (
            "js_size",
            "JS大小",
            "resource",
            "NetworkCollector",
            "脚本总大小",
        ),
        (
            "img_size",
            "图片大小",
            "resource",
            "NetworkCollector",
            "图片总大小",
        ),
        (
            "requests",
            "请求数量",
            "resource",
            "NetworkCollector",
            "总 HTTP 请求数",
        ),
    ];

    for (name, display, cat, collector, desc) in &defs {
        let id = uuid::Uuid::new_v4().to_string();
        let _ = sqlx::query(
            "INSERT OR IGNORE INTO metric_definition (id,name,display_name,category,collector,description) VALUES (?,?,?,?,?,?)"
        ).bind(&id).bind(name).bind(display).bind(cat).bind(collector).bind(desc).execute(pool).await;
    }
    info!("种子数据: 已插入 {} 条指标定义", defs.len());
    Ok(())
}
