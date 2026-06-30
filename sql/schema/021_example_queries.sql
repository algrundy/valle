-- Example: artifacts/documents where people were critical of a target surface string.
SELECT
    document_id,
    target_surface_text,
    polarity,
    score,
    evidence_ref,
    properties_json
FROM gumpla.document_signals
WHERE signal_type = 'stance'
  AND polarity = 'critical'
  AND lowerUTF8(coalesce(target_surface_text, '')) LIKE '%google%'
ORDER BY score DESC
LIMIT 100;

-- Example: most common discovered mention surfaces.
SELECT
    entity_type,
    normalized_text,
    count() AS mentions,
    countDistinct(document_id) AS documents,
    avg(confidence) AS avg_confidence
FROM gumpla.mentions
GROUP BY entity_type, normalized_text
ORDER BY documents DESC, mentions DESC
LIMIT 100;

-- Example: documents with legal/risk keyword hits.
SELECT
    document_id,
    keyword,
    keyword_type,
    score,
    evidence_ref
FROM gumpla.keyword_hits
WHERE keyword_type IN ('risk_term', 'legal_term')
ORDER BY score DESC
LIMIT 100;
