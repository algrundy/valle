use gumpla_pad::run_gum_file;

fn main() -> anyhow::Result<()> {
    let gum = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/gum/prune.gum".to_string());
    let out = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "../target/facts.csv".to_string());
    let report = run_gum_file(gum, out)?;
    println!("{report:#?}");
    Ok(())
}
