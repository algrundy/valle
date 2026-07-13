use gumpla_pad::run_gum_file;

fn main() -> anyhow::Result<()> {
    let gum = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/gum/bigtest.gum".to_string());
    let out = "../target/facts_debug_new.csv";
    let report = run_gum_file(gum, out)?;
    println!("{report:#?}");
    Ok(())
}
