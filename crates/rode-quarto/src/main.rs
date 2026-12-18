//! Bounded one-shot protocol; diagnostics go to stderr, never protocol stdout.
use anyhow::{Result, ensure};
use std::{env, io::Read};

const HELP: &str = "RODE Quarto provider
Included with RODE; enable Quarto in Extensions.
Usage: rode-quarto --stdio | --manifest | --help";

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--stdio" => {
            let mut input = Vec::new();
            std::io::stdin()
                .take(9 * 1024 * 1024 + 1)
                .read_to_end(&mut input)?;
            ensure!(
                input.len() <= 9 * 1024 * 1024,
                "Request exceeds the extension input budget"
            );
            let reply = rode_quarto::handle(serde_json::from_slice(&input)?)?;
            serde_json::to_writer(std::io::stdout().lock(), &reply)?;
        }
        [flag] if flag == "--manifest" => {
            serde_json::to_writer_pretty(
                std::io::stdout().lock(),
                &rode_quarto::manifest(&env::current_exe()?)?,
            )?;
        }
        [] => println!("{HELP}"),
        [flag] if flag == "--help" || flag == "-h" => println!("{HELP}"),
        _ => anyhow::bail!("{HELP}"),
    }
    Ok(())
}
