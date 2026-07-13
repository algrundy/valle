use gumpla_pad::{execute_gum_with_registry, MemorySourceRegistry, SourceMetadata};

fn main() -> anyhow::Result<()> {
    let gum = r#"
        #{num}[sec_2025q1_num_enriched]
        fact sec_reported_measurement {
            subject: filing "sec_filing:{sub.adsh}"
            predicate: reported
            value_number: @num(value)
            provenance: [@num]
        }
    "#;

    let mut registry = MemorySourceRegistry::default();
    registry.insert(SourceMetadata::from_json_str(r#"{
        "source_id": "sec_2025q1_num_enriched",
        "source_kind": "structured_dataset",
        "artifact": {
            "bucket": "sec_structured",
            "object_key": "sec-2025q1-num-enriched",
            "big": true
        },
        "input": {
            "format": "delimited",
            "delimiter": "\t",
            "has_headers": true
        }
    }"#)?);

    for event in execute_gum_with_registry(gum, &registry)? {
        println!("{event}");
    }

    Ok(())
}
