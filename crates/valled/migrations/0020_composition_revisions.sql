-- Durable Vux compositions: the drawing a person saved, as immutable
-- revisions, and which revision each composer submission deployed.
--
-- `space_id` is supplied by the client and is NOT an authenticated tenant
-- boundary. `owner_id` / `saved_by` are reserved for a future identity
-- system; nothing reads or enforces them yet.

-- One row per composition: where its latest revision is. Saves move
-- `head_revision` with a compare-and-set, which is the optimistic-revision
-- check that keeps two editors from silently overwriting each other.
CREATE TABLE compositions (
    space_id text NOT NULL,
    composition_id text NOT NULL,
    owner_id text,
    head_revision bigint NOT NULL CHECK (head_revision > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (space_id, composition_id)
);

-- Every save is a new row; no row is ever changed. `composition` and
-- `layout` are the protobuf encodings of valle.v1.Composition and
-- valle.v1.CanvasLayout. `content_digest` covers the composition only, so
-- moving a node produces a new revision with the same content digest.
CREATE TABLE composition_revisions (
    space_id text NOT NULL,
    composition_id text NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    composition_version integer NOT NULL,
    title text NOT NULL,
    composition bytea NOT NULL,
    content_digest text NOT NULL,
    layout bytea NOT NULL,
    saved_by text,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (space_id, composition_id, revision),
    FOREIGN KEY (space_id, composition_id) REFERENCES compositions (space_id, composition_id)
);

-- Which saved drawing a composer submission came from. Written in the same
-- transaction as the submission, so a submission Vapi created can always
-- answer "which revision produced this?".
CREATE TABLE composition_submissions (
    submission_id uuid PRIMARY KEY REFERENCES virlang_submissions (id),
    space_id text NOT NULL,
    composition_id text NOT NULL,
    revision bigint NOT NULL,
    content_digest text NOT NULL,
    composition_digest text NOT NULL,
    world_id text NOT NULL,
    catalog_digest text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (space_id, composition_id, revision)
        REFERENCES composition_revisions (space_id, composition_id, revision)
);

CREATE INDEX composition_submissions_by_composition
    ON composition_submissions (space_id, composition_id, created_at DESC);

CREATE FUNCTION reject_composition_history_change()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% rows are immutable', TG_TABLE_NAME
        USING ERRCODE = 'check_violation';
END;
$$;

CREATE TRIGGER composition_revisions_are_immutable
BEFORE UPDATE OR DELETE ON composition_revisions
FOR EACH ROW
EXECUTE FUNCTION reject_composition_history_change();

CREATE TRIGGER composition_submissions_are_immutable
BEFORE UPDATE OR DELETE ON composition_submissions
FOR EACH ROW
EXECUTE FUNCTION reject_composition_history_change();
