use anyhow::Result;
use gumlang::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
struct MemorySources {
    rows: HashMap<String, Vec<SourceRow>>,
}

impl SourceProvider for MemorySources {
    fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        Ok(self.rows.get(alias).cloned().unwrap_or_default())
    }

    fn lookup_source(&mut self, alias: &str, field: &str, value: &str) -> Result<Vec<SourceRow>> {
        Ok(self
            .rows
            .get(alias)
            .into_iter()
            .flatten()
            .filter(|row| row.get(field).map(String::as_str) == Some(value))
            .cloned()
            .collect())
    }
}

// struct IndexedSourceProvider {
//     // source alias → field name → field value → matching rows
//     indexes: HashMap<String, HashMap<String, HashMap<String, Vec<SourceRow>>>>,
//     raw: HashMap<String, Vec<SourceRow>>,
// }

// impl IndexedSourceProvider {
//     fn build_index(&mut self, alias: &str, field: &str) {
//         let rows = self.raw.get(alias).cloned().unwrap_or_default();
//         let index = self
//             .indexes
//             .entry(alias.to_string())
//             .or_default()
//             .entry(field.to_string())
//             .or_default();
//         for row in rows {
//             let key = row.get(field).cloned().unwrap_or_default();
//             index.entry(key).or_default().push(row);
//         }
//     }
// }

#[derive(Default)]
struct PrintSink;

impl FactSink for PrintSink {
    fn emit_fact(&mut self, fact: FactRecord) -> Result<()> {
        println!("FACT {fact:#?}");
        Ok(())
    }
}

fn row(xs: &[(&str, &str)]) -> BTreeMap<String, String> {
    xs.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn main() -> Result<()> {
    let gum = r#"
        #{num}[num.tsv]
        #{sub}[sub.tsv]
        #{tag}[tag.tsv]

        fact measurement.sec_reported {
            subject: company "sec_company:{$sub{cik}}" $sub{name}
            predicate: reported
            object: financial_concept "sec_concept:{$num{tag}}:{$num{version}}" $tag{tlabel}
            value_number: $num{value}
            value_unit: $num{uom}
            value_date: $num{ddate}
            props: [$num{qtrs}, $num{segments}, $num{coreg}]
            provenance: [$num, $sub, $tag]

            $num{adsh} == $sub{adsh}
            $num{tag} == $tag{tag}
            $num{version} == $tag{version}
        }
    "#;

    let program = parse_program(gum)?;
    let mut sources = MemorySources::default();
    sources.rows.insert(
        "num".into(),
        vec![row(&[
            ("adsh", "0001"),
            ("tag", "Assets"),
            ("version", "v1"),
            ("value", "42"),
            ("uom", "USD"),
            ("ddate", "20250331"),
            ("qtrs", "1"),
            ("segments", ""),
            ("coreg", ""),
        ])],
    );
    sources.rows.insert(
        "sub".into(),
        vec![row(&[("adsh", "0001"), ("cik", "123"), ("name", "MDB")])],
    );
    sources.rows.insert(
        "tag".into(),
        vec![row(&[
            ("tag", "Assets"),
            ("version", "v1"),
            ("tlabel", "Assets"),
        ])],
    );

    let mut sink = PrintSink::default();
    let stats = FactExecutor::execute_program(&program, &mut sources, &mut sink)?;
    println!("stats={stats:#?}");
    Ok(())
}
