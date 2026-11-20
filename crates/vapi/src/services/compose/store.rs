//! Durable drafts. Every save writes a new immutable revision; the
//! composition row only says which revision is the head.
//!
//! Layout rides along with each revision so a reopened draft looks the way it
//! was left, but `content_digest` covers the composition alone: a save that
//! only moved nodes gets a new revision with the same content digest, and
//! nothing about what it would deploy changes.
//!
//! `space_id` is client-supplied. Nothing here treats it as an authenticated
//! tenant; it is a namespace for a single-operator development setup.

use std::collections::HashMap;

use prost::Message;
use sqlx::{PgPool, Row};
use tokio::sync::Mutex;
use tonic::Status;

use crate::proto::{CanvasLayout, Composition, CompositionDraft};

/// Bounds on what a save may carry, so one request cannot fill the table.
const MAX_ID_BYTES: usize = 200;
const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
pub const DRAFT_LIST_LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct StoredRevision {
    pub composition: Composition,
    pub layout: CanvasLayout,
    pub revision: u64,
    pub latest_revision: u64,
    pub content_digest: String,
    pub saved_at: prost_types::Timestamp,
}

#[derive(Debug, PartialEq)]
pub enum SaveResult {
    Saved {
        revision: u64,
        content_digest: String,
        saved_at: prost_types::Timestamp,
    },
    /// The stored head moved past `base_revision`. `current` is that head,
    /// or `None` when the client named a revision of a draft that does not
    /// exist.
    Conflict { current: Option<StoredRevision> },
}

#[tonic::async_trait]
pub trait CompositionStore: Send + Sync {
    /// `revision: None` loads the head.
    async fn list(&self, space_id: &str) -> Result<Vec<CompositionDraft>, Status>;

    async fn load(
        &self,
        space_id: &str,
        composition_id: &str,
        revision: Option<u64>,
    ) -> Result<Option<StoredRevision>, Status>;

    async fn save(
        &self,
        composition: &Composition,
        layout: &CanvasLayout,
        base_revision: u64,
    ) -> Result<SaveResult, Status>;
}

/// The authored composition's identity. Prost encodes fields in tag order
/// and `Struct` maps in key order, so equal compositions encode equally.
pub fn content_digest(composition: &Composition) -> String {
    blake3::hash(&composition.encode_to_vec())
        .to_hex()
        .to_string()
}

pub fn validate_ids(space_id: &str, composition_id: &str) -> Result<(), Status> {
    for (name, value) in [("space id", space_id), ("composition id", composition_id)] {
        if value.trim().is_empty() || value.len() > MAX_ID_BYTES {
            return Err(Status::invalid_argument(format!(
                "a composition needs a {name} of 1–{MAX_ID_BYTES} bytes"
            )));
        }
    }
    Ok(())
}

/// What a save does, decided from the head alone so both stores agree.
#[derive(Debug, PartialEq)]
enum Decision {
    Write {
        revision: u64,
    },
    /// The head already holds exactly this document: a repeated save or a
    /// retry whose response was lost. Nothing would be overwritten.
    Unchanged {
        revision: u64,
    },
    Conflict,
}

struct Head<'a> {
    revision: u64,
    content_digest: &'a str,
    layout: &'a [u8],
}

fn decide(
    head: Option<Head<'_>>,
    base_revision: u64,
    content_digest: &str,
    layout: &[u8],
) -> Decision {
    let same = |head: &Head<'_>| head.content_digest == content_digest && head.layout == layout;
    match head {
        Some(head) if same(&head) => Decision::Unchanged {
            revision: head.revision,
        },
        Some(head) if head.revision == base_revision => Decision::Write {
            revision: head.revision + 1,
        },
        None if base_revision == 0 => Decision::Write { revision: 1 },
        _ => Decision::Conflict,
    }
}

struct Prepared {
    content_digest: String,
    composition: Vec<u8>,
    layout: Vec<u8>,
}

fn prepare(composition: &Composition, layout: &CanvasLayout) -> Result<Prepared, Status> {
    validate_ids(&composition.space_id, &composition.composition_id)?;
    let encoded = composition.encode_to_vec();
    let layout = layout.encode_to_vec();
    if encoded.len() + layout.len() > MAX_DOCUMENT_BYTES {
        return Err(Status::invalid_argument(format!(
            "a saved composition and layout may not exceed {MAX_DOCUMENT_BYTES} bytes"
        )));
    }
    Ok(Prepared {
        content_digest: blake3::hash(&encoded).to_hex().to_string(),
        composition: encoded,
        layout,
    })
}

// ---------------------------------------------------------------------------
// PostgreSQL
// ---------------------------------------------------------------------------

/// Drafts in Valled's database (`compositions`, `composition_revisions`).
pub struct PgCompositionStore {
    pool: PgPool,
}

impl PgCompositionStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn database_error(error: sqlx::Error) -> Status {
    tracing::error!(%error, "composition store operation failed");
    Status::unavailable("The composition database is unavailable. Your draft was not changed.")
}

fn timestamp(at: chrono::DateTime<chrono::Utc>) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: at.timestamp(),
        nanos: at.timestamp_subsec_nanos() as i32,
    }
}

const SELECT_REVISION: &str = r#"
SELECT r.revision, r.composition, r.layout, r.content_digest, r.created_at,
       c.head_revision
FROM compositions c
JOIN composition_revisions r
  ON r.space_id = c.space_id
 AND r.composition_id = c.composition_id
 AND r.revision = COALESCE($3, c.head_revision)
WHERE c.space_id = $1 AND c.composition_id = $2
"#;

async fn load_pg<'e, E>(
    executor: E,
    space_id: &str,
    composition_id: &str,
    revision: Option<u64>,
) -> Result<Option<StoredRevision>, Status>
where
    E: sqlx::PgExecutor<'e>,
{
    let row = sqlx::query(SELECT_REVISION)
        .bind(space_id)
        .bind(composition_id)
        .bind(revision.map(|revision| revision as i64))
        .fetch_optional(executor)
        .await
        .map_err(database_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let decode = |error: prost::DecodeError| {
        tracing::error!(%error, space_id, composition_id, "stored composition does not decode");
        Status::internal("A stored composition revision could not be read.")
    };
    let composition_bytes: Vec<u8> = row.try_get("composition").map_err(database_error)?;
    let layout_bytes: Vec<u8> = row.try_get("layout").map_err(database_error)?;
    let revision: i64 = row.try_get("revision").map_err(database_error)?;
    let head: i64 = row.try_get("head_revision").map_err(database_error)?;
    Ok(Some(StoredRevision {
        composition: Composition::decode(composition_bytes.as_slice()).map_err(decode)?,
        layout: CanvasLayout::decode(layout_bytes.as_slice()).map_err(decode)?,
        revision: revision as u64,
        latest_revision: head as u64,
        content_digest: row.try_get("content_digest").map_err(database_error)?,
        saved_at: timestamp(row.try_get("created_at").map_err(database_error)?),
    }))
}

#[tonic::async_trait]
impl CompositionStore for PgCompositionStore {
    async fn list(&self, space_id: &str) -> Result<Vec<CompositionDraft>, Status> {
        let rows = sqlx::query_as::<_, (String, String, i64, chrono::DateTime<chrono::Utc>)>(
            "SELECT c.composition_id, r.title, r.revision, c.updated_at
             FROM compositions c JOIN composition_revisions r
             ON r.space_id = c.space_id AND r.composition_id = c.composition_id
             AND r.revision = c.head_revision
             WHERE c.space_id = $1 ORDER BY c.updated_at DESC, c.composition_id LIMIT $2",
        )
        .bind(space_id)
        .bind((DRAFT_LIST_LIMIT + 1) as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?;
        Ok(rows.into_iter().map(|(composition_id, title, revision, updated_at)| CompositionDraft {
            composition_id, title, revision: revision as u64, updated_at: Some(timestamp(updated_at)),
        }).collect())
    }

    async fn load(
        &self,
        space_id: &str,
        composition_id: &str,
        revision: Option<u64>,
    ) -> Result<Option<StoredRevision>, Status> {
        load_pg(&self.pool, space_id, composition_id, revision).await
    }

    async fn save(
        &self,
        composition: &Composition,
        layout: &CanvasLayout,
        base_revision: u64,
    ) -> Result<SaveResult, Status> {
        let prepared = prepare(composition, layout)?;
        let (space_id, composition_id) = (&composition.space_id, &composition.composition_id);
        let mut transaction = self.pool.begin().await.map_err(database_error)?;

        // A new draft claims its row first; a concurrent creator waits on the
        // primary key and then inserts nothing, so it sees the winner's head.
        if base_revision == 0 {
            sqlx::query(
                "INSERT INTO compositions (space_id, composition_id, head_revision) \
                 VALUES ($1, $2, 1) ON CONFLICT DO NOTHING",
            )
            .bind(space_id)
            .bind(composition_id)
            .execute(&mut *transaction)
            .await
            .map_err(database_error)?;
        }
        // Lock the head so concurrent saves of one draft serialize here.
        let head: Option<i64> = sqlx::query_scalar(
            "SELECT head_revision FROM compositions \
             WHERE space_id = $1 AND composition_id = $2 FOR UPDATE",
        )
        .bind(space_id)
        .bind(composition_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(database_error)?;
        let has_revision: bool = match head {
            Some(head) => sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM composition_revisions \
                 WHERE space_id = $1 AND composition_id = $2 AND revision = $3)",
            )
            .bind(space_id)
            .bind(composition_id)
            .bind(head)
            .fetch_one(&mut *transaction)
            .await
            .map_err(database_error)?,
            None => false,
        };
        // The row this transaction just claimed has no revision yet.
        let current = if has_revision {
            load_pg(&mut *transaction, space_id, composition_id, None).await?
        } else {
            None
        };
        let current_layout = current.as_ref().map(|stored| stored.layout.encode_to_vec());
        let decision = decide(
            current.as_ref().map(|stored| Head {
                revision: stored.revision,
                content_digest: &stored.content_digest,
                layout: current_layout.as_deref().unwrap_or_default(),
            }),
            base_revision,
            &prepared.content_digest,
            &prepared.layout,
        );

        let revision = match decision {
            Decision::Conflict => {
                transaction.rollback().await.map_err(database_error)?;
                return Ok(SaveResult::Conflict { current });
            }
            Decision::Unchanged { revision } => {
                transaction.rollback().await.map_err(database_error)?;
                let stored = current.expect("an unchanged save has a head");
                return Ok(SaveResult::Saved {
                    revision,
                    content_digest: stored.content_digest,
                    saved_at: stored.saved_at,
                });
            }
            Decision::Write { revision } => revision,
        };

        sqlx::query(
            "UPDATE compositions SET head_revision = $3, updated_at = now() \
             WHERE space_id = $1 AND composition_id = $2",
        )
        .bind(space_id)
        .bind(composition_id)
        .bind(revision as i64)
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        let saved_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "INSERT INTO composition_revisions \
             (space_id, composition_id, revision, composition_version, title, \
              composition, content_digest, layout) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING created_at",
        )
        .bind(space_id)
        .bind(composition_id)
        .bind(revision as i64)
        .bind(composition.composition_version as i32)
        .bind(&composition.title)
        .bind(&prepared.composition)
        .bind(&prepared.content_digest)
        .bind(&prepared.layout)
        .fetch_one(&mut *transaction)
        .await
        .map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;

        Ok(SaveResult::Saved {
            revision,
            content_digest: prepared.content_digest,
            saved_at: timestamp(saved_at),
        })
    }
}

// ---------------------------------------------------------------------------
// In memory
// ---------------------------------------------------------------------------

/// Same rules, no durability. Used by tests, and by a Vapi started without
/// `VAPI_DATABASE_URL`, where drafts are lost on restart.
#[derive(Default)]
pub struct MemoryCompositionStore {
    revisions: Mutex<HashMap<(String, String), Vec<StoredRevision>>>,
}

#[tonic::async_trait]
impl CompositionStore for MemoryCompositionStore {
    async fn list(&self, space_id: &str) -> Result<Vec<CompositionDraft>, Status> {
        let revisions = self.revisions.lock().await;
        let mut drafts: Vec<_> = revisions.iter()
            .filter(|((space, _), _)| space == space_id)
            .filter_map(|((_, id), history)| history.last().map(|revision| CompositionDraft {
                composition_id: id.clone(), title: revision.composition.title.clone(),
                revision: revision.revision, updated_at: Some(revision.saved_at),
            }))
            .collect();
        let timestamp_key = |value: &Option<prost_types::Timestamp>| {
            value.as_ref().map(|time| (time.seconds, time.nanos))
        };
        drafts.sort_by(|a, b| timestamp_key(&b.updated_at).cmp(&timestamp_key(&a.updated_at)).then_with(|| a.composition_id.cmp(&b.composition_id)));
        drafts.truncate(DRAFT_LIST_LIMIT + 1);
        Ok(drafts)
    }

    async fn load(
        &self,
        space_id: &str,
        composition_id: &str,
        revision: Option<u64>,
    ) -> Result<Option<StoredRevision>, Status> {
        let revisions = self.revisions.lock().await;
        let Some(history) = revisions.get(&(space_id.to_owned(), composition_id.to_owned())) else {
            return Ok(None);
        };
        let latest = history.len() as u64;
        let index = revision.unwrap_or(latest);
        Ok(index
            .checked_sub(1)
            .and_then(|index| history.get(index as usize))
            .map(|stored| StoredRevision {
                latest_revision: latest,
                ..stored.clone()
            }))
    }

    async fn save(
        &self,
        composition: &Composition,
        layout: &CanvasLayout,
        base_revision: u64,
    ) -> Result<SaveResult, Status> {
        let prepared = prepare(composition, layout)?;
        let mut revisions = self.revisions.lock().await;
        let history = revisions
            .entry((
                composition.space_id.clone(),
                composition.composition_id.clone(),
            ))
            .or_default();
        let current = history.last().cloned().map(|stored| StoredRevision {
            latest_revision: stored.revision,
            ..stored
        });
        let current_layout = current.as_ref().map(|stored| stored.layout.encode_to_vec());
        let decision = decide(
            current.as_ref().map(|stored| Head {
                revision: stored.revision,
                content_digest: &stored.content_digest,
                layout: current_layout.as_deref().unwrap_or_default(),
            }),
            base_revision,
            &prepared.content_digest,
            &prepared.layout,
        );
        match decision {
            Decision::Conflict => Ok(SaveResult::Conflict { current }),
            Decision::Unchanged { revision } => {
                let stored = current.expect("an unchanged save has a head");
                Ok(SaveResult::Saved {
                    revision,
                    content_digest: stored.content_digest,
                    saved_at: stored.saved_at,
                })
            }
            Decision::Write { revision } => {
                let saved_at = super::aux::now();
                history.push(StoredRevision {
                    composition: composition.clone(),
                    layout: layout.clone(),
                    revision,
                    latest_revision: revision,
                    content_digest: prepared.content_digest.clone(),
                    saved_at: saved_at.clone(),
                });
                Ok(SaveResult::Saved {
                    revision,
                    content_digest: prepared.content_digest,
                    saved_at,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head<'a>(revision: u64, digest: &'a str, layout: &'a [u8]) -> Option<Head<'a>> {
        Some(Head {
            revision,
            content_digest: digest,
            layout,
        })
    }

    #[test]
    fn saves_advance_only_from_the_current_head() {
        assert_eq!(decide(None, 0, "a", b""), Decision::Write { revision: 1 });
        assert_eq!(decide(None, 3, "a", b""), Decision::Conflict);
        assert_eq!(
            decide(head(2, "a", b"x"), 2, "b", b"x"),
            Decision::Write { revision: 3 }
        );
        assert_eq!(decide(head(2, "a", b"x"), 1, "b", b"x"), Decision::Conflict);
        assert_eq!(decide(head(2, "a", b"x"), 0, "b", b"x"), Decision::Conflict);
    }

    #[test]
    fn saving_what_is_already_stored_loses_nothing_and_writes_nothing() {
        // A retry after a lost response arrives with the old base revision.
        assert_eq!(
            decide(head(2, "a", b"x"), 1, "a", b"x"),
            Decision::Unchanged { revision: 2 }
        );
        // Moving a node is a real change to the document.
        assert_eq!(
            decide(head(2, "a", b"x"), 2, "a", b"y"),
            Decision::Write { revision: 3 }
        );
    }
}
