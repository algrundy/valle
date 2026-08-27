-- A manifest owns a set of systems. Runtime and topology records remain
-- system-scoped so reusable component ids can appear in more than one.
CREATE TABLE system_manifest_systems (
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    system_id text NOT NULL,
    ordinal integer NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (manifest_digest, system_id),
    UNIQUE (manifest_digest, ordinal)
);

INSERT INTO system_manifest_systems (manifest_digest, system_id, ordinal)
SELECT digest, system_id, 0
FROM system_manifests;

ALTER TABLE system_nodes DROP CONSTRAINT system_nodes_pkey;
ALTER TABLE system_nodes
    ADD PRIMARY KEY (manifest_digest, system_id, node_id);
ALTER TABLE system_nodes
    ADD CONSTRAINT system_node_system_manifest
    FOREIGN KEY (manifest_digest, system_id)
    REFERENCES system_manifest_systems (manifest_digest, system_id);

ALTER TABLE system_edges ADD COLUMN system_id text;
UPDATE system_edges AS edge
SET system_id = manifest.system_id
FROM system_manifests AS manifest
WHERE manifest.digest = edge.manifest_digest;
ALTER TABLE system_edges ALTER COLUMN system_id SET NOT NULL;
ALTER TABLE system_edges DROP CONSTRAINT system_edges_pkey;
ALTER TABLE system_edges
    ADD PRIMARY KEY (manifest_digest, system_id, contract, producer, consumer);
ALTER TABLE system_edges
    ADD CONSTRAINT system_edge_system_manifest
    FOREIGN KEY (manifest_digest, system_id)
    REFERENCES system_manifest_systems (manifest_digest, system_id);

ALTER TABLE system_resource_owners ADD COLUMN system_id text;
UPDATE system_resource_owners AS owner
SET system_id = manifest.system_id
FROM system_manifests AS manifest
WHERE manifest.digest = owner.manifest_digest;
ALTER TABLE system_resource_owners ALTER COLUMN system_id SET NOT NULL;
ALTER TABLE system_resource_owners DROP CONSTRAINT system_resource_owners_pkey;
ALTER TABLE system_resource_owners
    ADD PRIMARY KEY (manifest_digest, system_id, resource);
ALTER TABLE system_resource_owners
    ADD CONSTRAINT system_resource_system_manifest
    FOREIGN KEY (manifest_digest, system_id)
    REFERENCES system_manifest_systems (manifest_digest, system_id);

ALTER TABLE system_deployments ADD COLUMN system_id text;
UPDATE system_deployments AS deployment
SET system_id = manifest.system_id
FROM system_manifests AS manifest
WHERE manifest.digest = deployment.manifest_digest;
ALTER TABLE system_deployments ALTER COLUMN system_id SET NOT NULL;
CREATE INDEX system_deployments_by_system
    ON system_deployments (manifest_digest, system_id);
ALTER TABLE system_deployments
    ADD CONSTRAINT deployment_system_manifest
    FOREIGN KEY (manifest_digest, system_id)
    REFERENCES system_manifest_systems (manifest_digest, system_id);

ALTER TABLE system_manifests DROP COLUMN system_id;
