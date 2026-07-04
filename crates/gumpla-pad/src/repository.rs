use anyhow::{anyhow, Context, Result};
use gumlang::{parse_program, Program};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File-aware event from capture/extract into pad.
///
/// Upstream only says "this source object exists". It does not know which
/// gumlang rules can run from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceReadyEnvelope {
    pub source_key: String,
    pub bucket: String,
    pub object_key: String,
    pub local_path: Option<PathBuf>,
    pub format: Option<String>,
    pub delimiter: Option<String>,
    pub has_headers: bool,
    pub content_sha256: Option<String>,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectRecord {
    pub source_key: String,
    pub bucket: String,
    pub object_key: String,
    pub local_path: Option<PathBuf>,
    pub format: Option<String>,
    pub delimiter: Option<String>,
    pub has_headers: bool,
    pub content_sha256: Option<String>,
    pub observed_at: String,
}

impl From<SourceReadyEnvelope> for ObjectRecord {
    fn from(value: SourceReadyEnvelope) -> Self {
        Self {
            source_key: value.source_key,
            bucket: value.bucket,
            object_key: value.object_key,
            local_path: value.local_path,
            format: value.format,
            delimiter: value.delimiter,
            has_headers: value.has_headers,
            content_sha256: value.content_sha256,
            observed_at: value.observed_at,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuleRecord {
    pub rule_id: String,
    pub family: String,
    pub name: String,
    pub gum_path: PathBuf,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct RuleSourceRecord {
    pub rule_id: String,
    pub alias: String,
    pub source_pattern: String,
}

/// Tiny SQLite-backed repository for pad coordination.
///
/// This is deliberately file-aware. It records objects that exist and gumlang
/// rules that depend on source-key patterns. It does not know fact semantics.
pub struct PadRepository {
    conn: Connection,
}

impl PadRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        let repo = Self { conn };
        repo.init()?;
        Ok(repo)
    }

    pub fn init(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS objects (
                source_key TEXT PRIMARY KEY,
                bucket TEXT NOT NULL,
                object_key TEXT NOT NULL,
                local_path TEXT,
                format TEXT,
                delimiter TEXT,
                has_headers INTEGER NOT NULL DEFAULT 1,
                content_sha256 TEXT,
                observed_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS rules (
                rule_id TEXT PRIMARY KEY,
                family TEXT NOT NULL,
                name TEXT NOT NULL,
                gum_path TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS rule_sources (
                rule_id TEXT NOT NULL,
                alias TEXT NOT NULL,
                source_pattern TEXT NOT NULL,
                PRIMARY KEY (rule_id, alias),
                FOREIGN KEY (rule_id) REFERENCES rules(rule_id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_rule_sources_pattern ON rule_sources(source_pattern);
            CREATE INDEX IF NOT EXISTS idx_objects_observed_at ON objects(observed_at);
            "#,
        )?;
        Ok(())
    }

    pub fn upsert_object(&self, object: &ObjectRecord) -> Result<()> {
        self.conn.execute(
            r#"
            INSERT INTO objects (
                source_key, bucket, object_key, local_path, format, delimiter,
                has_headers, content_sha256, observed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(source_key) DO UPDATE SET
                bucket=excluded.bucket,
                object_key=excluded.object_key,
                local_path=excluded.local_path,
                format=excluded.format,
                delimiter=excluded.delimiter,
                has_headers=excluded.has_headers,
                content_sha256=excluded.content_sha256,
                observed_at=excluded.observed_at
            "#,
            params![
                object.source_key,
                object.bucket,
                object.object_key,
                object
                    .local_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                object.format,
                object.delimiter,
                object.has_headers as i64,
                object.content_sha256,
                object.observed_at,
            ],
        )?;
        Ok(())
    }

    pub fn register_rule_file(
        &self,
        rule_id: &str,
        gum_path: impl AsRef<Path>,
    ) -> Result<RuleRecord> {
        let gum_path = gum_path.as_ref();
        let gum_source = std::fs::read_to_string(gum_path)
            .with_context(|| format!("failed to read gum rule `{}`", gum_path.display()))?;
        let program = parse_program(&gum_source)?;
        self.register_rule_program(rule_id, gum_path, &program)
    }

    pub fn register_rule_program(
        &self,
        rule_id: &str,
        gum_path: impl AsRef<Path>,
        program: &Program,
    ) -> Result<RuleRecord> {
        let first_fact = program
            .facts
            .first()
            .ok_or_else(|| anyhow!("gum rule `{rule_id}` declares no facts"))?;
        let (family, name) = split_family_name(&first_fact.family_name);
        let gum_path = gum_path.as_ref().to_path_buf();

        self.conn.execute(
            r#"
            INSERT INTO rules (rule_id, family, name, gum_path, enabled)
            VALUES (?1, ?2, ?3, ?4, 1)
            ON CONFLICT(rule_id) DO UPDATE SET
                family=excluded.family,
                name=excluded.name,
                gum_path=excluded.gum_path,
                enabled=1
            "#,
            params![
                rule_id,
                family,
                name,
                gum_path.to_string_lossy().to_string()
            ],
        )?;
        self.conn.execute(
            "DELETE FROM rule_sources WHERE rule_id = ?1",
            params![rule_id],
        )?;

        for source in &program.sources {
            let pattern = normalize_source_pattern(&source.locator);
            self.conn.execute(
                r#"
                INSERT INTO rule_sources (rule_id, alias, source_pattern)
                VALUES (?1, ?2, ?3)
                "#,
                params![rule_id, source.alias, pattern],
            )?;
        }

        Ok(RuleRecord {
            rule_id: rule_id.to_string(),
            family,
            name,
            gum_path,
            enabled: true,
        })
    }

    pub fn rules_matching_source_key(&self, source_key: &str) -> Result<Vec<RuleRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT DISTINCT r.rule_id, r.family, r.name, r.gum_path, r.enabled
            FROM rules r
            JOIN rule_sources rs ON r.rule_id = rs.rule_id
            WHERE r.enabled = 1
              AND ?1 LIKE rs.source_pattern
            ORDER BY r.rule_id
            "#,
        )?;
        let rows = stmt.query_map(params![source_key], row_to_rule)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn rule_sources(&self, rule_id: &str) -> Result<Vec<RuleSourceRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT rule_id, alias, source_pattern
            FROM rule_sources
            WHERE rule_id = ?1
            ORDER BY alias
            "#,
        )?;
        let rows = stmt.query_map(params![rule_id], |row| {
            Ok(RuleSourceRecord {
                rule_id: row.get(0)?,
                alias: row.get(1)?,
                source_pattern: row.get(2)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Resolve each gum source alias to the latest known object matching its
    /// registered source pattern. Missing aliases mean the rule is not ready.
    pub fn resolve_rule_objects(
        &self,
        rule_id: &str,
    ) -> Result<Option<std::collections::BTreeMap<String, ObjectRecord>>> {
        let sources = self.rule_sources(rule_id)?;
        let mut resolved = std::collections::BTreeMap::new();
        for source in sources {
            let object = self.latest_object_for_pattern(&source.source_pattern)?;
            match object {
                Some(object) => {
                    resolved.insert(source.alias, object);
                }
                None => return Ok(None),
            }
        }
        Ok(Some(resolved))
    }

    pub fn latest_object_for_pattern(&self, pattern: &str) -> Result<Option<ObjectRecord>> {
        self.conn
            .query_row(
                r#"
                SELECT source_key, bucket, object_key, local_path, format, delimiter,
                       has_headers, content_sha256, observed_at
                FROM objects
                WHERE source_key LIKE ?1
                ORDER BY observed_at DESC, source_key DESC
                LIMIT 1
                "#,
                params![pattern],
                row_to_object,
            )
            .optional()
            .map_err(Into::into)
    }
}

fn row_to_rule(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuleRecord> {
    Ok(RuleRecord {
        rule_id: row.get(0)?,
        family: row.get(1)?,
        name: row.get(2)?,
        gum_path: PathBuf::from(row.get::<_, String>(3)?),
        enabled: row.get::<_, i64>(4)? != 0,
    })
}

fn row_to_object(row: &rusqlite::Row<'_>) -> rusqlite::Result<ObjectRecord> {
    Ok(ObjectRecord {
        source_key: row.get(0)?,
        bucket: row.get(1)?,
        object_key: row.get(2)?,
        local_path: row.get::<_, Option<String>>(3)?.map(PathBuf::from),
        format: row.get(4)?,
        delimiter: row.get(5)?,
        has_headers: row.get::<_, i64>(6)? != 0,
        content_sha256: row.get(7)?,
        observed_at: row.get(8)?,
    })
}

pub fn normalize_source_pattern(locator: &str) -> String {
    locator.replace('*', "%")
}

fn split_family_name(fact_name: &str) -> (String, String) {
    fact_name
        .split_once('.')
        .map(|(family, name)| (family.to_string(), name.to_string()))
        .unwrap_or_else(|| ("general".to_string(), fact_name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_rules_from_source_ready_key() -> Result<()> {
        let repo = PadRepository::open(":memory:")?;
        let gum = r#"
            #{num}[sec.num.%]
            #{sub}[sec.sub.%]
            fact measurement.sec_reported {
                subject: company "sec_company:{$sub{cik}}" $sub{name}
                predicate: reported
                value_number: $num{value}
                provenance: [$num, $sub]
                $num{adsh} == $sub{adsh}
            }
        "#;
        let program = parse_program(gum)?;
        repo.register_rule_program("sec_measurements", "rules/sec.gum", &program)?;
        repo.upsert_object(&ObjectRecord {
            source_key: "sec.num.2025q1".into(),
            bucket: "sec".into(),
            object_key: "2025q1/num.tsv".into(),
            local_path: None,
            format: Some("delimited".into()),
            delimiter: Some("\t".into()),
            has_headers: true,
            content_sha256: None,
            observed_at: "2026-01-01T00:00:00Z".into(),
        })?;

        let matches = repo.rules_matching_source_key("sec.num.2025q1")?;
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].rule_id, "sec_measurements");
        assert!(repo.resolve_rule_objects("sec_measurements")?.is_none());

        repo.upsert_object(&ObjectRecord {
            source_key: "sec.sub.2025q1".into(),
            bucket: "sec".into(),
            object_key: "2025q1/sub.tsv".into(),
            local_path: None,
            format: Some("delimited".into()),
            delimiter: Some("\t".into()),
            has_headers: true,
            content_sha256: None,
            observed_at: "2026-01-01T00:00:00Z".into(),
        })?;
        assert!(repo.resolve_rule_objects("sec_measurements")?.is_some());
        Ok(())
    }
}
