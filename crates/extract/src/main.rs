use anyhow::{Result, anyhow};
use extractlib::{ExtractConfig, ExtractInput, extract_once};
use std::{env, path::PathBuf};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let args = Args::parse()?;
    let bytes = tokio::fs::read(&args.path).await?;

    let output = extract_once(
        &ExtractConfig::default(),
        ExtractInput {
            source_doc_id: args.source_doc_id,
            url: args.url,
            content_type: args.content_type,
            bytes,
        },
    )?;

    println!("{}", serde_json::to_string_pretty(&output)?);

    Ok(())
}

#[derive(Debug)]
struct Args {
    path: PathBuf,
    source_doc_id: String,
    url: Option<String>,
    content_type: Option<String>,
}

impl Args {
    fn parse() -> Result<Self> {
        let mut path = None;
        let mut source_doc_id = None;
        let mut url = None;
        let mut content_type = None;

        let mut iter = env::args().skip(1);
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--path" => path = Some(PathBuf::from(next_value(&mut iter, "--path")?)),
                "--source-doc-id" => {
                    source_doc_id = Some(next_value(&mut iter, "--source-doc-id")?)
                }
                "--url" => url = Some(next_value(&mut iter, "--url")?),
                "--content-type" => content_type = Some(next_value(&mut iter, "--content-type")?),
                "-h" | "--help" => {
                    print_help();
                    std::process::exit(0);
                }
                other => return Err(anyhow!("unknown argument: {other}")),
            }
        }

        let path = path.ok_or_else(|| anyhow!("missing required --path"))?;
        let source_doc_id = source_doc_id.unwrap_or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("stdin")
                .to_string()
        });

        Ok(Self {
            path,
            source_doc_id,
            url,
            content_type,
        })
    }
}

fn next_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    iter.next()
        .ok_or_else(|| anyhow!("missing value for {flag}"))
}

fn print_help() {
    eprintln!(
        "gumpla-extract\n\nUsage:\n  gumpla-extract --path <file> [--source-doc-id <id>] [--url <url>] [--content-type <mime>]"
    );
}
