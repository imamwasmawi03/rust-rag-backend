use argon2::password_hash::PasswordHasher;
use argon2::Argon2;
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Seed akun SUPER_ADMIN pertama.
///
/// Kredensial dibaca dari environment (`SUPER_ADMIN_EMAIL`,
/// `SUPER_ADMIN_PASSWORD`, opsional `SUPER_ADMIN_NAME`). Bila tidak diisi,
/// migrasi tidak membuat akun apa pun — tidak ada password default.
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let email = match std::env::var("SUPER_ADMIN_EMAIL") {
            Ok(value) if value.contains('@') => value.trim().to_lowercase(),
            _ => return Ok(()),
        };
        let password = match std::env::var("SUPER_ADMIN_PASSWORD") {
            Ok(value) if value.len() >= 12 => value,
            _ => {
                eprintln!(
                    "[migration] SUPER_ADMIN_PASSWORD kosong/terlalu pendek (<12 karakter); \
                     seed SUPER_ADMIN dilewati."
                );
                return Ok(());
            }
        };
        let full_name = std::env::var("SUPER_ADMIN_NAME")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Super Admin".to_string());

        let hash = Argon2::default()
            .hash_password(password.as_bytes())
            .map_err(|err| DbErr::Custom(format!("hash password gagal: {err}")))?
            .to_string();

        let statement = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO users (full_name, email, password, role, status) \
             VALUES ($1, $2, $3, 'SUPER_ADMIN', 'ACTIVE') \
             ON CONFLICT (email) DO NOTHING",
            [full_name.into(), email.into(), hash.into()],
        );

        manager.get_connection().execute_raw(statement).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Akun seed tidak dihapus otomatis agar tidak menghapus data operasional.
        Ok(())
    }
}
