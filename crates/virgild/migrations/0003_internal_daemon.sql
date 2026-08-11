-- Vgate inserts here. Virgild is the only writer of compilation results.
CREATE TABLE virlang_submissions (
    id uuid PRIMARY KEY,
    source text NOT NULL,
    source_digest text NOT NULL,
    profile text NOT NULL CHECK (profile IN ('virgil', 'felix')),
    author_plane text NOT NULL CHECK (author_plane IN ('system', 'workspace')),
    tenant_id text,
    submitted_by text NOT NULL,
    status text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'compiling', 'compiled', 'rejected')),
    attempts integer NOT NULL DEFAULT 0,
    claimed_by uuid,
    claimed_until timestamptz,
    manifest_digest text,
    diagnostics jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz
);

CREATE INDEX claimable_virlang_submissions
    ON virlang_submissions (created_at)
    WHERE status IN ('pending', 'compiling');

CREATE FUNCTION notify_virlang_submission() RETURNS trigger AS $$
BEGIN
    PERFORM pg_notify('virlang_submitted', NEW.id::text);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER virlang_submission_inserted
AFTER INSERT ON virlang_submissions
FOR EACH ROW EXECUTE FUNCTION notify_virlang_submission();

-- PostgreSQL owns the searchable copy and exact canonical bytes. Object-store
-- locations are optional rather than required for this internal staging path.
ALTER TABLE system_manifests ALTER COLUMN source_bucket DROP NOT NULL;
ALTER TABLE system_manifests ALTER COLUMN source_key DROP NOT NULL;
ALTER TABLE system_manifests ALTER COLUMN manifest_bucket DROP NOT NULL;
ALTER TABLE system_manifests ALTER COLUMN manifest_key DROP NOT NULL;
ALTER TABLE system_manifests ADD COLUMN manifest_bytes bytea;

ALTER TABLE virlang_submissions
    ADD CONSTRAINT compiled_manifest_exists
    FOREIGN KEY (manifest_digest) REFERENCES system_manifests(digest);
