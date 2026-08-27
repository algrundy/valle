-- A manifest owns a set of subsystems. Runtime and topology records remain
-- subsystem-scoped so reusable component ids can appear in more than one.
CREATE TABLE system_manifest_subsystems (
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    subsystem_id text NOT NULL,
    ordinal integer NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (manifest_digest, subsystem_id),
    UNIQUE (manifest_digest, ordinal)
);

INSERT INTO system_manifest_subsystems (manifest_digest, subsystem_id, ordinal)
SELECT digest, subsystem_id, 0
FROM system_manifests;

ALTER TABLE system_nodes DROP CONSTRAINT system_nodes_pkey;
ALTER TABLE system_nodes
    ADD PRIMARY KEY (manifest_digest, subsystem_id, node_id);
ALTER TABLE system_nodes
    ADD CONSTRAINT system_node_subsystem_manifest
    FOREIGN KEY (manifest_digest, subsystem_id)
    REFERENCES system_manifest_subsystems (manifest_digest, subsystem_id);

ALTER TABLE system_edges ADD COLUMN subsystem_id text;
UPDATE system_edges AS edge
SET subsystem_id = manifest.subsystem_id
FROM system_manifests AS manifest
WHERE manifest.digest = edge.manifest_digest;
ALTER TABLE system_edges ALTER COLUMN subsystem_id SET NOT NULL;
ALTER TABLE system_edges DROP CONSTRAINT system_edges_pkey;
ALTER TABLE system_edges
    ADD PRIMARY KEY (manifest_digest, subsystem_id, contract, producer, consumer);
ALTER TABLE system_edges
    ADD CONSTRAINT system_edge_subsystem_manifest
    FOREIGN KEY (manifest_digest, subsystem_id)
    REFERENCES system_manifest_subsystems (manifest_digest, subsystem_id);

ALTER TABLE system_resource_owners ADD COLUMN subsystem_id text;
UPDATE system_resource_owners AS owner
SET subsystem_id = manifest.subsystem_id
FROM system_manifests AS manifest
WHERE manifest.digest = owner.manifest_digest;
ALTER TABLE system_resource_owners ALTER COLUMN subsystem_id SET NOT NULL;
ALTER TABLE system_resource_owners DROP CONSTRAINT system_resource_owners_pkey;
ALTER TABLE system_resource_owners
    ADD PRIMARY KEY (manifest_digest, subsystem_id, resource);
ALTER TABLE system_resource_owners
    ADD CONSTRAINT system_resource_subsystem_manifest
    FOREIGN KEY (manifest_digest, subsystem_id)
    REFERENCES system_manifest_subsystems (manifest_digest, subsystem_id);

ALTER TABLE system_deployments ADD COLUMN subsystem_id text;
UPDATE system_deployments AS deployment
SET subsystem_id = manifest.subsystem_id
FROM system_manifests AS manifest
WHERE manifest.digest = deployment.manifest_digest;
ALTER TABLE system_deployments ALTER COLUMN subsystem_id SET NOT NULL;
CREATE INDEX system_deployments_by_subsystem
    ON system_deployments (manifest_digest, subsystem_id);
ALTER TABLE system_deployments
    ADD CONSTRAINT deployment_subsystem_manifest
    FOREIGN KEY (manifest_digest, subsystem_id)
    REFERENCES system_manifest_subsystems (manifest_digest, subsystem_id);

ALTER TABLE system_manifests DROP COLUMN subsystem_id;
