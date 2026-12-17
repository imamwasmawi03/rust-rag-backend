use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RegisterDto {
    #[validate(length(min = 2, max = 150, message = "nama minimal 2 karakter"))]
    pub full_name: String,

    #[validate(email(message = "format email tidak valid"), length(max = 200))]
    pub email: String,

    #[validate(length(min = 8, max = 128, message = "password minimal 8 karakter"))]
    pub password: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct LoginDto {
    #[validate(email(message = "format email tidak valid"))]
    pub email: String,

    #[validate(length(min = 1, max = 128))]
    pub password: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserOutput {
    pub id: Uuid,
    pub full_name: String,
    pub email: String,
    pub role: String,
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthOutput {
    pub status: String,
    pub message: String,
    pub token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub user: UserOutput,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MeOutput {
    pub status: String,
    pub data: UserOutput,
}
