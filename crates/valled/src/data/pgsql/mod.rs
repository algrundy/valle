mod manifest;
pub mod pgpieces;

pub mod postgres;

mod queries;

/// Valled's schema. Every process that shares this database (the daemon, the
/// CLI, and Vapi's composer store) applies the same embedded migrations.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
