use std::sync::Arc;

use sea_orm::DatabaseConnection;
use validator::Validate;

use crate::config::app_config::AppConfig;
use crate::dtos::dto_auth::{AuthOutput, LoginDto, MeOutput, RegisterDto, UserOutput};
use crate::dtos::dto_common::validation_message;
use crate::helpers::password::{hash_password_async, verify_password_async};
use crate::middlewares::jwt;
use crate::middlewares::role::ROLE_OWNER;
use crate::repositories::user_repository::UserRepository;
use crate::services::error::ServiceError;
use crate::services::rag_provider_service::RagProviderService;

pub struct AuthService;

impl AuthService {
    pub async fn register(
        db: &DatabaseConnection,
        config: &Arc<AppConfig>,
        payload: &RegisterDto,
    ) -> Result<AuthOutput, ServiceError> {
        payload
            .validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let email = jwt::normalize_email(&payload.email);

        if UserRepository::find_by_email(db, &email)
            .await
            .map_err(ServiceError::db)?
            .is_some()
        {
            return Err(ServiceError::Conflict("Email sudah terdaftar".to_string()));
        }

        let password_hash = hash_password_async(&payload.password)
            .await
            .map_err(ServiceError::internal)?;

        let user =
            UserRepository::create(db, &payload.full_name, &email, &password_hash, ROLE_OWNER)
                .await
                .map_err(|err| {
                    if err.to_string().to_ascii_lowercase().contains("unique") {
                        ServiceError::Conflict("Email sudah terdaftar".to_string())
                    } else {
                        ServiceError::db(err)
                    }
                })?;

        // Best-effort: tenant baru langsung punya provider sendiri. Bila gagal,
        // registrasi tetap berhasil dan fallback environment masih dipakai;
        // backfill startup akan mencoba lagi.
        if config.auto_provider_bootstrap {
            match RagProviderService::ensure_tenant_defaults(db, config, user.id).await {
                Ok(0) => {}
                Ok(count) => tracing::info!(
                    "[auth] {count} provider default dibuat untuk tenant {}",
                    user.id
                ),
                Err(err) => tracing::error!(
                    "[auth] gagal membuat provider default tenant {}: {err}",
                    user.id
                ),
            }
        }

        let token = jwt::encode_access_token(
            &config.jwt_secret,
            user.id,
            &user.email,
            &user.role,
            config.jwt_expiry_hours,
        )
        .map_err(|err| ServiceError::internal(err.message))?;

        Ok(AuthOutput {
            status: "success".to_string(),
            message: "Registrasi berhasil".to_string(),
            token,
            token_type: "Bearer".to_string(),
            expires_in: config.jwt_expiry_hours * 3_600,
            user: UserOutput::from(&user),
        })
    }

    pub async fn login(
        db: &DatabaseConnection,
        config: &Arc<AppConfig>,
        payload: &LoginDto,
    ) -> Result<AuthOutput, ServiceError> {
        payload
            .validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let email = jwt::normalize_email(&payload.email);

        let user = UserRepository::find_by_email(db, &email)
            .await
            .map_err(ServiceError::db)?
            .ok_or_else(|| ServiceError::Unauthorized("Email atau password salah".to_string()))?;

        let valid = verify_password_async(&payload.password, &user.password)
            .await
            .map_err(ServiceError::internal)?;

        if !valid {
            return Err(ServiceError::Unauthorized(
                "Email atau password salah".to_string(),
            ));
        }

        if !user.status.eq_ignore_ascii_case("ACTIVE") {
            return Err(ServiceError::Forbidden("Akun tidak aktif".to_string()));
        }

        let token = jwt::encode_access_token(
            &config.jwt_secret,
            user.id,
            &user.email,
            &user.role,
            config.jwt_expiry_hours,
        )
        .map_err(|err| ServiceError::internal(err.message))?;

        Ok(AuthOutput {
            status: "success".to_string(),
            message: "Login berhasil".to_string(),
            token,
            token_type: "Bearer".to_string(),
            expires_in: config.jwt_expiry_hours * 3_600,
            user: UserOutput::from(&user),
        })
    }

    pub fn me(user: &crate::auth::AuthUser) -> MeOutput {
        MeOutput {
            status: "success".to_string(),
            data: UserOutput {
                id: user.id,
                full_name: user.full_name.clone(),
                email: user.email.clone(),
                role: user.role.clone(),
                status: "ACTIVE".to_string(),
            },
        }
    }
}

impl From<&entity::users::Model> for UserOutput {
    fn from(model: &entity::users::Model) -> Self {
        Self {
            id: model.id,
            full_name: model.full_name.clone(),
            email: model.email.clone(),
            role: model.role.clone(),
            status: model.status.clone(),
        }
    }
}
