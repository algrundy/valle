```rust
// MN PCA Provider Investigation
// Find PCA provider organizations in Minnesota,
// inspect billing patterns, audit mentions, relationship flows,
// timelines, comparisons, and statistical outliers.

from entities {
    entity_type = organization
    jurisdiction = MN
    topic = pca_provider
    first_seen >= 2019-01-01
    last_seen <= 2024-12-31
}
-> profile {
    include = [mentions, facts]
    relationships = [registered_as]
    depth = 2
    limit = 100
}

// Find billing and registration facts

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN
}
-> facts {
    predicate in [billed_medicaid, registered_as]

    where value_number >= 100000
    time observed_at between 2019-01-01 and 2024-12-31

    group_by = subject_id
    metric = sum(value_number)

    sort = metric desc
    threshold = 10
    limit = 50
}

// Surface mentions in audit documents

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN
    link_confidence >= 0.85
}
-> mentions {
    source in [
        mn_legislative_auditor,
        cms_audit,
        oig_hhs
    ]

    time observed_at between 2019-01-01 and 2024-12-31
    interval = year

    sort = observed_at desc
    limit = 200
}

// Find ownership and registration-adjacent connections

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN
}
-> flows {
    predicate in [
        owned_by,
        registered_agent_of,
        shares_address_with
    ]

    depth = 2

    group_by = object_id
    metric = count()

    sort = metric desc
    threshold = 2
    limit = 50
}

// Timeline of audit findings against providers

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN
}
-> timeline {
    predicate in [
        cited_in_audit,
        sanctioned_by,
        investigated_by
    ]

    time observed_at between 2019-01-01 and 2024-12-31
    interval = quarter

    group_by = predicate
}

// Compare high-billing providers against audit-cited providers

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN

    fact.predicate = billed_medicaid
    fact.value_number >= 500000
}
-> compare {
    against entities {
        entity_type = organization
        topic = pca_provider
        jurisdiction = MN

        mention.source = mn_legislative_auditor
    }

    by = subject_id
    emit = [shared, only_in_each]
    limit = 100
}

// Outliers — providers billing way above peers

from entities {
    entity_type = organization
    topic = pca_provider
    jurisdiction = MN
}
-> outliers {
    metric = fact.value_number
    predicate = billed_medicaid

    method = zscore
    threshold = 2.5

    time observed_at between 2020-01-01 and 2024-12-31

    limit = 25
}

render {
    default_view = timeline
    color_by = topic
    allow_drilldown = true
    show_confidence = true
}
```
