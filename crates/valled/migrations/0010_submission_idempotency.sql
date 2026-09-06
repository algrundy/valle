-- Local/admin submission inbox support: caller-supplied idempotency keys and
-- a claimed timestamp for observability. Existing rows predate idempotency, so
-- each receives a unique legacy key before the constraint is introduced.
ALTER TABLE virlang_submissions
    ADD COLUMN idempotency_key text,
    ADD COLUMN claimed_at timestamptz;

UPDATE virlang_submissions
SET idempotency_key = 'legacy:' || id::text
WHERE idempotency_key IS NULL;

ALTER TABLE virlang_submissions
    ALTER COLUMN idempotency_key SET NOT NULL;

-- One in-flight meaning per (submitter, key): a repeated key with identical
-- submission data replays the original row; different data conflicts.
CREATE UNIQUE INDEX virlang_submissions_idempotency
    ON virlang_submissions (submitted_by, idempotency_key);
