CREATE TABLE component_releases (
    digest_hex      TEXT PRIMARY KEY,
    component_id    TEXT NOT NULL,
    version         TEXT NOT NULL,
    signing_key_id  TEXT NOT NULL,
    publisher_id    TEXT NOT NULL,
    -- Raw bytes of the ComponentRelease JSON exactly as received, so a
    -- retried publish can be compared byte-for-byte rather than trusting a
    -- re-serialization to match.
    release_json    BLOB NOT NULL,
    received_at_unix INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_component_releases_component_version
    ON component_releases (component_id, version);
