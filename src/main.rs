use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use migration::MigratorTrait;
use sea_orm::{ConnectOptions, Database};
use tokio::net::TcpListener;
use tokio::signal;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use rag_api::config::app_config::AppConfig;
use rag_api::dtos::dto_app_state::AppState;
use rag_api::routes::app::build_app;
use rag_api::services::rag_provider_service::RagProviderService;

#[tokio::main]
async fn main() {
    dotenv::dotenv().ok();

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,hyper=warn"));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(filter)
        .init();

    if let Err(err) = run().await {
        tracing::error!("[startup] gagal: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = AppConfig::from_env().map_err(|err| {
        format!("konfigurasi tidak valid: {err}. Periksa .env (lihat .env.example).")
    })?;

    if let Err(err) = std::fs::create_dir_all(&config.storage_dir) {
        return Err(format!(
            "gagal membuat direktori storage {}: {err}",
            config.storage_dir.display()
        )
        .into());
    }

    let mut options = ConnectOptions::new(config.database_url.clone());
    options
        .max_connections(config.db_max_connections)
        .min_connections(1)
        .connect_timeout(Duration::from_secs(10))
        .acquire_timeout(Duration::from_secs(10))
        .sqlx_logging(false);

    let db = Database::connect(options)
        .await
        .map_err(|err| format!("gagal terhubung ke PostgreSQL: {err}"))?;

    if config.run_migrations_on_start {
        tracing::info!("[startup] menjalankan migrasi");
        migration::Migrator::up(&db, None).await?;
    }

    let state = AppState::new(db, Arc::new(config.clone()));

    // Backfill provider default per tenant (idempotent). Menangani tenant yang
    // dibuat sebelum fitur bootstrap ada, termasuk SUPER_ADMIN hasil migrasi.
    if config.auto_provider_bootstrap {
        match RagProviderService::bootstrap_all_tenants(&state).await {
            Ok(0) => {}
            Ok(count) => tracing::info!("[startup] {count} provider default tenant dibuat"),
            Err(err) => tracing::warn!("[startup] bootstrap provider default gagal: {err}"),
        }
    }

    // Worker indexing berjalan sebagai task latar belakang; handler HTTP
    // tidak pernah menunggu ekstraksi/embedding.
    let (worker_shutdown, worker_handle) = spawn_workers(&state, config.worker_enabled);

    let app = build_app(state);
    let addr = config.socket_addr();
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| format!("gagal bind {addr}: {err}"))?;

    tracing::info!("[startup] RAG API mendengarkan di http://{addr}");
    tracing::info!("[startup] OpenAPI: http://{addr}/api-docs/openapi.json");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    if let Some(tx) = worker_shutdown {
        let _ = tx.send(true);
    }
    for handle in worker_handle {
        let _ = tokio::time::timeout(Duration::from_secs(10), handle).await;
    }

    tracing::info!("[shutdown] server berhenti pada {}", Utc::now());
    Ok(())
}

/// Spawn worker indexing (dan worker re-embed saat `RAG_EMBEDDING_ENABLED=true`)
/// berbagi satu sinyal shutdown. Graceful shutdown menunggu keduanya selesai.
fn spawn_workers(
    state: &AppState,
    worker_enabled: bool,
) -> (
    Option<tokio::sync::watch::Sender<bool>>,
    Vec<tokio::task::JoinHandle<()>>,
) {
    if !worker_enabled {
        return (None, Vec::new());
    }
    let (handle, tx) = rag_api::services::rag_worker_service::spawn_worker(state.clone());
    (Some(tx), vec![handle])
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut stream) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            stream.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("[shutdown] sinyal diterima, menutup server");
}
