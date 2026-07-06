pub const CLAIM_WORK: &str = r#"UPDATE acquisition_queue
            SET status = 'running',
                started_at = datetime('now'),
                attempts = attempts + 1
            WHERE id = ?;"#;

pub const CLAIM_SUCCESS: &str = r#"UPDATE acquisition_queue
SET status = 'completed',
    completed_at = datetime('now'),
    output_path = ?,
    sha256 = ?,
    bytes = ?
WHERE id = ?;"#;

pub const CLAIM_FAILURE: &str = r#"UPDATE acquisition_queue
SET status = CASE
    WHEN attempts >= max_attempts THEN 'failed'
    ELSE 'pending'
    END,
    next_attempt_at = datetime('now', '+30 minutes'),
    last_error = ?
WHERE id = ?;"#;

pub const CLAIM_TARGET_PAGE: &str = r#"

UPDATE target_pages
SET status = 'running',
    attempts = attempts + 1,
    started_at = datetime('now')
WHERE id = ?;

"#;

pub const CLAIM_RESOURCE_PAGE: &str = r#"
UPDATE resources
SET status = 'running',
    attempts = attempts + 1,
    started_at = datetime('now')
WHERE id = ?;
"#;

pub const CLAIM_TARGET_PAGE_COMPLETE: &str = r#"
UPDATE target_pages
SET status = 'completed',
    finished_at = datetime('now'),
    last_error = NULL
WHERE id = ?;
"#;

pub const CLAIM_RESOURCE_PAGE_COMPLETE: &str = r#"
UPDATE resources
SET status = 'completed',
    finished_at = datetime('now'),
    last_error = NULL
WHERE id = ?;
"#;

pub const CLAIM_TARGET_PAGE_FAIL: &str = r#"
UPDATE target_pages
SET status = CASE
        WHEN attempts >= max_attempts THEN 'failed'
        ELSE 'queued'
    END,
    available_at = datetime('now', '+5 minutes'),
    last_error = ?
WHERE id = ?;
"#;

pub const CLAIM_RESOURCE_PAGE_FAIL: &str = r#"
UPDATE resources
SET status = CASE
        WHEN attempts >= max_attempts THEN 'failed'
        ELSE 'queued'
    END,
    available_at = datetime('now', '+10 minutes'),
    last_error = ?
WHERE id = ?;
"#;
