CREATE TABLE component_releases (
    -- Immutable release identity and searchable signed metadata.
    digest_hex        TEXT PRIMARY KEY,
    component_id      TEXT NOT NULL,
    version           TEXT NOT NULL,
    catalog_ref       TEXT NOT NULL,
    display_name      TEXT NOT NULL,
    component_kind    TEXT NOT NULL CHECK (
        component_kind IN ('target', 'extractor', 'fact', 'indexer', 'service')
    ),
    execution_mode    TEXT NOT NULL CHECK (execution_mode IN ('job', 'resident')),
    signing_key_id    TEXT NOT NULL,
    publisher_id      TEXT NOT NULL,

    -- Mutable registry policy. The release document remains immutable; these
    -- columns decide whether and to whom VGate advertises it.
    status             TEXT NOT NULL DEFAULT 'active' CHECK (
        status IN ('pending', 'active', 'deprecated', 'revoked', 'quarantined')
    ),
    channel            TEXT NOT NULL DEFAULT 'development' CHECK (
        channel IN ('development', 'preview', 'stable')
    ),
    visibility         TEXT NOT NULL DEFAULT 'private' CHECK (
        visibility IN ('private', 'space', 'public')
    ),
    is_current         INTEGER NOT NULL DEFAULT 1 CHECK (is_current IN (0, 1)),

    -- Complete signed ComponentRelease document. SQLite's BLOB support keeps
    -- this byte-safe while the columns above support policy/index queries.
    release_json       BLOB NOT NULL,

    received_at_unix   INTEGER NOT NULL,
    activated_at_unix  INTEGER,
    deprecated_at_unix INTEGER,
    revoked_at_unix    INTEGER,
    updated_at_unix    INTEGER NOT NULL,

    UNIQUE (component_id, version)
) STRICT;

CREATE INDEX idx_component_releases_catalog
    ON component_releases (status, visibility, component_kind, component_id);

CREATE INDEX idx_component_releases_channel
    ON component_releases (channel, component_id, version);

CREATE UNIQUE INDEX idx_component_releases_one_current
    ON component_releases (component_id)
    WHERE is_current = 1;

CREATE UNIQUE INDEX idx_component_releases_one_current_catalog_ref
    ON component_releases (catalog_ref)
    WHERE is_current = 1;
