use argon2::{
    Argon2,
    password_hash::{PasswordHasher, SaltString},
};
use rand_core::OsRng;
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{Statement, Value};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let username = match std::env::var("APP__AUTH__BOOTSTRAP_ADMIN_USERNAME") {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        let email = match std::env::var("APP__AUTH__BOOTSTRAP_ADMIN_EMAIL") {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        let display_name = match std::env::var("APP__AUTH__BOOTSTRAP_ADMIN_DISPLAY_NAME") {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        let password = match std::env::var("APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD") {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };

        let email_normalized = email.trim().to_ascii_lowercase();

        let params = argon2::Params::new(19_456, 2, 1, None)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
        let argon2 = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let salt = SaltString::generate(&mut OsRng);
        let password_hash = argon2
            .hash_password(password.as_bytes(), &salt)
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .to_string();

        let backend = manager.get_database_backend();

        manager
            .get_connection()
            .execute(Statement::from_sql_and_values(
                backend,
                r#"
                INSERT INTO users (
                    id, username, email, email_normalized, display_name,
                    role, status, email_verified_at, created_at, updated_at
                ) VALUES (
                    gen_random_uuid(), $1, $2, $3, $4,
                    'admin', 'active', NOW(), NOW(), NOW()
                )
                ON CONFLICT (username) DO NOTHING
                "#,
                vec![
                    Value::from(username.clone()),
                    Value::from(email.clone()),
                    Value::from(email_normalized.clone()),
                    Value::from(display_name.clone()),
                ],
            ))
            .await?;

        manager
            .get_connection()
            .execute(Statement::from_sql_and_values(
                backend,
                r#"
                INSERT INTO user_credentials (
                    user_id, password_hash, password_updated_at, created_at, updated_at
                )
                SELECT u.id, $2, NOW(), NOW(), NOW()
                FROM users u
                WHERE u.username = $1
                ON CONFLICT (user_id)
                DO UPDATE SET
                    password_hash = EXCLUDED.password_hash,
                    password_updated_at = NOW(),
                    updated_at = NOW()
                "#,
                vec![Value::from(username), Value::from(password_hash)],
            ))
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let username = match std::env::var("APP__AUTH__BOOTSTRAP_ADMIN_USERNAME") {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };

        let backend = manager.get_database_backend();

        manager
            .get_connection()
            .execute(Statement::from_sql_and_values(
                backend,
                "DELETE FROM user_credentials WHERE user_id IN (SELECT id FROM users WHERE username = $1)",
                vec![Value::from(username.clone())],
            ))
            .await?;

        manager
            .get_connection()
            .execute(Statement::from_sql_and_values(
                backend,
                "DELETE FROM users WHERE username = $1 AND role = 'admin'",
                vec![Value::from(username)],
            ))
            .await?;

        Ok(())
    }
}
