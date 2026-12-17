use argon2::password_hash::PasswordHasher;
use argon2::{Argon2, PasswordHash, PasswordVerifier};

/// Hash password dengan Argon2id (format PHC).
pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|err| err.to_string())
}

/// Versi async: Argon2 CPU-heavy sehingga dijalankan di blocking pool.
pub async fn hash_password_async(password: &str) -> Result<String, String> {
    let owned = password.to_owned();
    tokio::task::spawn_blocking(move || hash_password(&owned))
        .await
        .map_err(|err| err.to_string())?
}

/// Verifikasi password terhadap hash PHC. `Ok(false)` = salah,
/// `Err` = hash tersimpan rusak.
pub async fn verify_password_async(plain: &str, hashed: &str) -> Result<bool, String> {
    let plain = plain.to_owned();
    let hashed = hashed.to_owned();
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hashed).map_err(|err| err.to_string())?;
        Ok(Argon2::default()
            .verify_password(plain.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|err| err.to_string())?
}
