#[cfg(test)]
mod tests {
    use gumlang::{parse_program, parse_value};

    #[test]
    fn parses_meaningful_values() {
        let field = parse_value("$f1{value}").unwrap();
        assert_eq!(field.kind, "field");
        assert_eq!(field.source.as_deref(), Some("f1"));
        assert_eq!(field.field.as_deref(), Some("value"));

        let typed = parse_value("$f3{tlabel, \"financial_concept\"}").unwrap();
        assert_eq!(typed.kind, "typed");
        assert_eq!(typed.type_name.as_deref(), Some("financial_concept"));

        let stance = parse_value("~w1(classify.stance -> [\"favorable\", \"critical\"])").unwrap();
        assert_eq!(stance.kind, "classify");
        assert_eq!(stance.path, vec!["classify", "stance"]);
        assert_eq!(stance.labels, vec!["favorable", "critical"]);
    }

    #[test]
    fn parses_thin_program() {
        let src = r#"
            #{f1}[sec_2025q{.}_num]
            #{f2}[sec_2025q{.}_sub]
            ~{w1}[https://efts.sec.gov/LATEST/search-index?q={subject.cik}]

            fact measurement.sec_reported {
                subject: company $f2{cik}
                object: $f1{tag, "financial_concept"}
                mentions: ~w1(ner.org)
                stance: ~w1(classify.stance -> ["favorable", "critical", "neutral"])
                provenance: [$f1, $f2]
                $f1{adsh} == $f2{adsh}
                flag -> value_number ^[0-9]{12,}
                +[./gazetteers/sec_companies.txt, 0.9]
            }
        "#;

        let p = parse_program(src).unwrap();
        assert_eq!(p.sources.len(), 3);
        assert_eq!(p.facts.len(), 1);
        assert_eq!(p.facts[0].assignments().count(), 5);
        assert_eq!(p.facts[0].joins().count(), 1);
        assert_eq!(p.facts[0].flags().count(), 1);
        assert_eq!(p.facts[0].gazetteers().count(), 1);

        let object = p.facts[0]
            .assignments()
            .find(|a| a.key == "object")
            .unwrap();
        assert_eq!(object.value.kind, "typed");
    }
}
