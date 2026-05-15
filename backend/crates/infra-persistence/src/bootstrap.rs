use argon2::{
    Argon2, Params,
    password_hash::{PasswordHasher, SaltString},
};
use rand_core::OsRng;
use sqlx::PgPool;
use uuid::Uuid;

pub struct BootstrapAdminInput<'a> {
    pub username: &'a str,
    pub email: &'a str,
    pub display_name: &'a str,
    pub password: &'a str,
    pub argon2_memory_cost_kib: u32,
    pub argon2_time_cost: u32,
    pub argon2_parallelism: u32,
}

pub async fn seed_bootstrap_admin(
    pool: &PgPool,
    input: BootstrapAdminInput<'_>,
) -> anyhow::Result<()> {
    let params = Params::new(
        input.argon2_memory_cost_kib,
        input.argon2_time_cost,
        input.argon2_parallelism,
        None,
    )
    .map_err(|err| anyhow::anyhow!("argon2 params: {err}"))?;
    let argon2 = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let salt = SaltString::generate(&mut OsRng);
    let password_hash = argon2
        .hash_password(input.password.as_bytes(), &salt)
        .map_err(|err| anyhow::anyhow!("argon2 hash password: {err}"))?
        .to_string();
    let email_normalized = input.email.trim().to_ascii_lowercase();

    let mut tx = pool.begin().await?;
    let user_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO users (
            id, username, email, email_normalized, display_name,
            role, status, email_verified_at, created_at, updated_at
        ) VALUES (
            gen_random_uuid(), $1, $2, $3, $4,
            'admin', 'active', NOW(), NOW(), NOW()
        )
        ON CONFLICT (username)
        DO UPDATE SET
            email = EXCLUDED.email,
            email_normalized = EXCLUDED.email_normalized,
            display_name = EXCLUDED.display_name,
            role = 'admin',
            status = 'active',
            updated_at = NOW()
        RETURNING id
        "#,
    )
    .bind(input.username)
    .bind(input.email)
    .bind(email_normalized)
    .bind(input.display_name)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO user_credentials (
            user_id, password_hash, password_updated_at, created_at, updated_at
        ) VALUES (
            $1, $2, NOW(), NOW(), NOW()
        )
        ON CONFLICT (user_id)
        DO UPDATE SET
            password_hash = EXCLUDED.password_hash,
            password_updated_at = NOW(),
            updated_at = NOW()
        "#,
    )
    .bind(user_id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
