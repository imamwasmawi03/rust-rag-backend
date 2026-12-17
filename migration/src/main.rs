use migration::{Migrator, MigratorTrait};
use sea_orm_migration::sea_orm::{ConnectOptions, Database};
use std::time::Duration;

#[tokio::main]
async fn main() {
    dotenv::dotenv().ok();
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://rag:rag@127.0.0.1:5433/rag_db".to_string());

    let mut options = ConnectOptions::new(url);
    options
        .max_connections(5)
        .connect_timeout(Duration::from_secs(10))
        .sqlx_logging(false);

    let db = Database::connect(options)
        .await
        .expect("gagal terhubung ke PostgreSQL");

    match std::env::args().nth(1).as_deref() {
        Some("down") => {
            Migrator::down(&db, None).await.expect("migrasi down gagal");
            println!("migrasi down selesai");
        }
        Some("status") => {
            let pending = Migrator::get_pending_migrations(&db)
                .await
                .expect("gagal membaca status migrasi");
            println!("migrasi pending: {}", pending.len());
        }
        Some("redo") => {
            Migrator::refresh(&db).await.expect("migrasi refresh gagal");
            println!("migrasi refresh selesai");
        }
        _ => {
            Migrator::up(&db, None).await.expect("migrasi up gagal");
            println!("migrasi up selesai");
        }
    }
}
