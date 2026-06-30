CREATE TABLE IF NOT EXISTS gumpla.facts
(
    fact_id String,

    fact_type LowCardinality(String),

    artifact_id String,

    subject_type LowCardinality(String),
    subject_id String,

    predicate LowCardinality(String),

    object_type LowCardinality(String),
    object_id String,

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_unit Nullable(String),
    value_date Nullable(DateTime64(3)),

    confidence Float32,

    source_kind LowCardinality(String),
    source_id String,

    artifact_id String,
    evidence_ref String,

    observed_at DateTime64(3),

    properties_json String
)
ENGINE = MergeTree
ORDER BY (fact_type, subject_id, predicate, observed_at, fact_id)
SETTINGS allow_nullable_key = 1;


--	fec_person:WINKLEVOSS CAPITAL FUND, LLC:WILMINGTON:DE:19801--
--
-- C00911610|N|YE|P|202601309794556522|10|ORG|WINKLEVOSS CAPITAL FUND, LLC|WILMINGTON|DE|19801|||08182025|52865||SA11AI.4130|1938407|||4030420261386079127
-- C00911610|N|YE|P|202601309794556522|10|ORG|WINKLEVOSS CAPITAL FUND, LLC|WILMINGTON|DE|19801|||08192025|19636543||SA11AI.4131|1938407|||4030420261386079128
-- C00911610|N|YE|P|202601309794556523|10|ORG|WINKLEVOSS CAPITAL FUND, LLC|WILMINGTON|DE|19801|||08202025|1600316||SA11AI.4132|1938407|||4030420261386079129
