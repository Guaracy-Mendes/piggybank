//! Explicit disposable PostgreSQL support. Required integration tests never skip.
use crate::database::{MIGRATOR, Module, connect};
use anyhow::{Result, ensure};
use sqlx::PgPool;

pub struct TestDatabase {
    pub migrator: PgPool,
    admin: PgPool,
    base: url::Url,
    name: String,
}
impl TestDatabase {
    pub async fn new() -> Result<Self> {
        Self::at_version(
            MIGRATOR
                .iter()
                .map(|m| m.version)
                .max()
                .expect("Embedded migrations required"),
        )
        .await
    }
    /// Create an isolated database at an exact historical version for forward-upgrade tests.
    pub async fn at_version(version: i64) -> Result<Self> {
        ensure!(
            MIGRATOR.iter().any(|m| m.version == version),
            "Known embedded migration version required"
        );
        let configured = std::env::var("BANK_TEST_ADMIN_URL").expect(
            "Real PostgreSQL integration needs BANK_TEST_ADMIN_URL; use make test-integration",
        );
        let base = url::Url::parse(&configured)?;
        let admin = connect(&configured).await?;
        let name = format!("piggybank_test_{}", uuid::Uuid::new_v4().simple());
        // Fixed prefix + generated UUID hex: identifier cannot contain user input.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {name} OWNER bank_migrator"
        )))
        .execute(&admin)
        .await?;
        let mut url = base.clone();
        url.set_path(&format!("/{name}"));
        url.set_username("bank_migrator").unwrap();
        url.set_password(Some("synthetic-local-only")).unwrap();
        let migrator = connect(url.as_str()).await?;
        let selected = sqlx::migrate::Migrator::with_migrations(
            MIGRATOR
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        );
        let result = selected.run(&migrator).await;
        let db = Self {
            migrator,
            admin,
            base,
            name,
        };
        if let Err(error) = result {
            db.close().await?;
            return Err(error.into());
        }
        Ok(db)
    }
    pub fn module_url(&self, module: Module) -> String {
        let mut url = self.base.clone();
        url.set_path(&format!("/{}", self.name));
        url.set_username(&format!("bank_{}", module.name()))
            .unwrap();
        url.set_password(Some(&format!("synthetic-{}-only", module.name())))
            .unwrap();
        url.into()
    }
    pub async fn module(&self, module: Module) -> Result<PgPool> {
        connect(&self.module_url(module)).await
    }
    /// A person's personal-data parts, each read with its owner's own role, composed as documents' export composes
    /// them (P5 step 4C): controls first, then the others asked about the identity links controls reported.
    pub async fn personal_data(&self, person: uuid::Uuid) -> Result<serde_json::Value> {
        let mut parts = serde_json::json!({});
        let mut subject = serde_json::json!({"personId": person});
        for module in crate::facts::PERSONAL {
            let pool = self.module(module).await?;
            let part = crate::facts::module_personal_data(&pool, module, &subject).await;
            pool.close().await;
            crate::facts::merge(&mut parts, part?);
            subject["links"] = parts["links"].clone();
        }
        Ok(parts)
    }
    pub async fn close(self) -> Result<()> {
        self.migrator.close().await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.name
        )))
        .execute(&self.admin)
        .await?;
        self.admin.close().await;
        Ok(())
    }
}
