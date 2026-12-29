//! Independent, bounded provider executable; protocol stdout contains JSON only.
use anyhow::{Result, ensure};
use std::{env, io::Read};
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--client" => rode_teamtype::client::run()?,
        [arg] if arg == "--manifest" => serde_json::to_writer_pretty(
            std::io::stdout(),
            &rode_teamtype::manifest(&env::current_exe()?)?,
        )?,
        [arg] if arg == "--stdio" => {
            let mut input = Vec::new();
            std::io::stdin()
                .take(9 * 1024 * 1024 + 1)
                .read_to_end(&mut input)?;
            ensure!(
                input.len() <= 9 * 1024 * 1024,
                "Extension request exceeds its limit"
            );
            let reply = rode_teamtype::handle(serde_json::from_slice(&input)?)?;
            serde_json::to_writer(std::io::stdout(), &reply)?;
        }
        [] => {
            println!("RODE Teamtype provider. Usage: rode-teamtype --client | --stdio | --manifest")
        }
        [arg] if arg == "--help" || arg == "-h" => println!(
            "Enable Teamtype in RODE Extensions, then open Collaboration. Teamtype must be installed separately on the project host."
        ),
        _ => anyhow::bail!("Usage: rode-teamtype --client | --stdio | --manifest"),
    }
    Ok(())
}
