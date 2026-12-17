use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter,
};
use uuid::Uuid;

use entity::users;

pub struct UserRepository;

impl UserRepository {
    pub async fn find_by_email(
        db: &DatabaseConnection,
        email: &str,
    ) -> Result<Option<users::Model>, DbErr> {
        users::Entity::find()
            .filter(users::Column::Email.eq(email.trim().to_ascii_lowercase()))
            .one(db)
            .await
    }

    pub async fn find_by_id(
        db: &DatabaseConnection,
        id: Uuid,
    ) -> Result<Option<users::Model>, DbErr> {
        users::Entity::find_by_id(id).one(db).await
    }

    /// ID tenant aktif (OWNER/SUPER_ADMIN) untuk bootstrap provider default.
    pub async fn list_tenant_ids(db: &DatabaseConnection) -> Result<Vec<Uuid>, DbErr> {
        users::Entity::find()
            .filter(users::Column::Status.eq("ACTIVE"))
            .filter(users::Column::Role.is_in(["OWNER", "SUPER_ADMIN"]))
            .all(db)
            .await
            .map(|rows| rows.into_iter().map(|row| row.id).collect())
    }

    pub async fn create(
        db: &DatabaseConnection,
        full_name: &str,
        email: &str,
        password_hash: &str,
        role: &str,
    ) -> Result<users::Model, DbErr> {
        let now = Utc::now().into();
        let model = users::ActiveModel {
            id: ActiveValue::NotSet,
            full_name: ActiveValue::Set(full_name.trim().to_string()),
            email: ActiveValue::Set(email.trim().to_ascii_lowercase()),
            password: ActiveValue::Set(password_hash.to_string()),
            role: ActiveValue::Set(role.to_string()),
            status: ActiveValue::Set("ACTIVE".to_string()),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await
    }
}
