pub const FIXED_FIFO_PULL: &str = r#"
SELECT *
FROM acquisition_queue
WHERE status = 'pending'
  AND (next_attempt_at IS NULL OR next_attempt_at <= datetime('now'))
ORDER BY priority ASC, id ASC
LIMIT ?;
"#;

pub const PULL_TARGET_PAGE: &str = r#"
SELECT *
FROM target_pages
WHERE status = 'queued'
  AND attempts < max_attempts
  AND available_at <= datetime('now')
ORDER BY priority DESC, available_at ASC, created_at ASC
LIMIT 1;

"#;

pub const PULL_RESOURCE_PAGE: &str = r#"
SELECT *
FROM resources
WHERE status = 'queued'
  AND attempts < max_attempts
  AND available_at <= datetime('now')
ORDER BY priority DESC, available_at ASC, created_at ASC
LIMIT 1;
"#;

pub const PULL_PER_PAGE_CAP: &str = r#"
SELECT COUNT(*)
FROM resources
WHERE page_id = ?;
"#;
