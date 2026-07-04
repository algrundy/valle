use gumlang::{compile_plan, parse_program, RuntimeCtx};

fn main() -> anyhow::Result<()> {
    let src = r#"
        #{f1}[sec_2025q{.}_num]
        #{f2}[sec_2025q{.}_sub]
        #{f3}[sec_2025q{.}_tag]
        ~{w1}[https://efts.sec.gov/LATEST/search-index?q={subject.cik}]

        fact measurement.sec_reported {
            subject:      company $f2{cik}
            predicate:    reported
            object:       $f3{tlabel, "financial_concept"}
            value_number: $f1{value}
            value_unit:   $f1{uom}
            value_date:   $f1{ddate}
            props:        [$f1{qtrs}, $f1{segments}, $f1{coreg}]
            mentions:     ~w1(ner.org)
            sentiment:    ~w1(classify.sentiment)
            stance:       ~w1(classify.stance -> ["favorable", "critical", "neutral"])
            provenance:   [$f1, $f2, $f3]

            $f1{adsh} == $f2{adsh}
            $f1{tag}  == $f3{tag}

            flag -> value_number ^[0-9]{12,}
            flag -> segments !empty
            flag -> qtrs !(1|2|3|4|8|12)

            +[./gazetteers/sec_companies.txt, 0.9]
            +[./gazetteers/financial_terms.txt, 0.6]
        }
    "#;

    let program = parse_program(src)?;
    let plans = compile_plan(program)?;
    for plan in plans {
        let mut ctx = RuntimeCtx::default();
        plan.run(&mut ctx)?;
        for e in ctx.events {
            println!("{e}");
        }
    }
    Ok(())
}
