use sqlx::PgPool;

/// Single persistence boundary with domain-focused implementations in sibling
/// modules. Callers keep one repository without one oversized source file.
#[derive(Clone)]
pub struct PostgresRepository {
    pub(crate) pool: PgPool,
}

impl PostgresRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}
