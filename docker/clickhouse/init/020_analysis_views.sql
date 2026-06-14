-- Analysis helpers. These are intentionally normal views for now.
-- Materialize later when the query patterns stabilize.

CREATE VIEW IF NOT EXISTS gumpla.entity_document_counts AS
SELECT
    entity_type,
    candidate_entity_id AS entity_id,
    countDistinct(document_id) AS document_count,
    count() AS mention_count
FROM gumpla.mentions
WHERE candidate_entity_id IS NOT NULL
GROUP BY entity_type, entity_id;

CREATE VIEW IF NOT EXISTS gumpla.mention_surface_counts AS
SELECT
    entity_type,
    normalized_text,
    countDistinct(document_id) AS document_count,
    count() AS mention_count,
    avg(confidence) AS avg_confidence
FROM gumpla.mentions
GROUP BY entity_type, normalized_text;

CREATE VIEW IF NOT EXISTS gumpla.targeted_stance_counts AS
SELECT
    target_entity_id,
    target_surface_text,
    polarity,
    countDistinct(document_id) AS document_count,
    count() AS signal_count,
    avg(score) AS avg_score
FROM gumpla.document_signals
WHERE signal_type = 'stance'
GROUP BY target_entity_id, target_surface_text, polarity;
