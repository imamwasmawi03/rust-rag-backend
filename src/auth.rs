use axum::{extract::FromRequestParts, http::request::Parts};
use uuid::Uuid;

use crate::middlewares::api_error::APIError;
use crate::middlewares::role::{ROLE_OWNER, ROLE_SUPER_ADMIN};

/// Identitas pemanggil yang sudah diverifikasi middleware `role_guard`.
///
/// Tenant pemanggil = `tenant_id` (id user OWNER). Nilai ini **tidak pernah**
/// diambil dari body/query/path request.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: Uuid,
    pub email: String,
    pub full_name: String,
    pub role: String,
}

impl AuthUser {
    pub fn from_model(model: &entity::users::Model) -> Self {
        Self {
            id: model.id,
            email: model.email.clone(),
            full_name: model.full_name.clone(),
            role: model.role.clone(),
        }
    }

    /// Scope tenant. SUPER_ADMIN pun memiliki tenant sendiri; tidak ada
    /// akses lintas-tenant ke konten privat.
    pub fn tenant_id(&self) -> Uuid {
        self.id
    }

    pub fn is_super_admin(&self) -> bool {
        self.role.eq_ignore_ascii_case(ROLE_SUPER_ADMIN)
    }

    pub fn is_owner(&self) -> bool {
        self.role.eq_ignore_ascii_case(ROLE_OWNER)
    }
}

impl FromRequestParts<crate::dtos::dto_app_state::AppState> for AuthUser {
    type Rejection = APIError;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &crate::dtos::dto_app_state::AppState,
    ) -> Result<Self, Self::Rejection> {
        let model = parts
            .extensions
            .get::<entity::users::Model>()
            .ok_or_else(|| APIError::unauthorized("Unauthorized"))?;

        Ok(Self::from_model(model))
    }
}
