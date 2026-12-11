//! Source installation and portable-helper builds, separate from the application.
//! Cargo runs this host tool before it builds the editor and musl helper for their
//! respective targets; no installer work runs during ordinary builds or SSH login.

use anyhow::{Context, Result, bail, ensure};
use std::{env, ffi::OsString, path::PathBuf, process::Command};

mod helper;
mod install;

const HELP: &str = "RODE developer tasks

Usage: cargo xtask install [--root PREFIX]
       cargo xtask build-helper [x86_64|aarch64]

install       Build/install the editor and an automatically discovered static helper.
build-helper  Build/verify a musl helper and print its absolute artifact path.
              Defaults to the current architecture; cross builds need a linker.

Static builds need a musl C toolchain (Debian/Ubuntu: musl-tools), in addition to Rust.
Installation defaults to CARGO_INSTALL_ROOT, CARGO_HOME, or ~/.cargo.
";

/// Capture tools and workspace identity once; every child receives literal arguments.
struct Workspace {
    root: PathBuf,
    cargo: OsString,
    rustup: OsString,
}

impl Workspace {
    fn current() -> Self {
        Self {
            root: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("xtask is inside the workspace")
                .into(),
            cargo: env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
            rustup: env::var_os("RUSTUP").unwrap_or_else(|| "rustup".into()),
        }
    }

    fn cargo(&self) -> Command {
        let mut command = Command::new(&self.cargo);
        // Reuse the workspace's selected Cargo and inherited toolchain. The
        // parent's rustup provenance is not a new implicit choice by this child.
        command
            .current_dir(&self.root)
            .env_remove("RUSTUP_TOOLCHAIN_SOURCE");
        command
    }

    fn target_directory(&self) -> Result<PathBuf> {
        let output = self
            .cargo()
            .args(["metadata", "--locked", "--no-deps", "--format-version=1"])
            .output()
            .context("Cannot read Cargo workspace metadata")?;
        ensure!(
            output.status.success(),
            "Cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        Ok(metadata["target_directory"]
            .as_str()
            .context("Cargo did not report its target directory")?
            .into())
    }
}

/// Reap each build/install command before proceeding to dependent publication.
fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Cannot start {command:?}"))?;
    ensure!(status.success(), "{command:?} failed ({status})");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let Some(task) = args.first() else {
        print!("{HELP}");
        return Ok(());
    };
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    let workspace = Workspace::current();
    if task == "build-helper" {
        ensure!(args.len() <= 2, "{HELP}");
        let architecture = helper::Architecture::parse(
            args.get(1)
                .map(|arg| arg.to_str().context("Architecture must be UTF-8"))
                .transpose()?
                .unwrap_or(env::consts::ARCH),
        )?;
        println!("{}", helper::build(&workspace, architecture)?.display());
    } else if task == "install" {
        let root = match &args[1..] {
            [] => install::default_root(
                env::var_os("CARGO_INSTALL_ROOT"),
                env::var_os("CARGO_HOME"),
                env::var_os("HOME"),
            )?,
            [flag, path] if flag == "--root" => PathBuf::from(path),
            _ => bail!("{HELP}"),
        };
        install::install(&workspace, root)?;
    } else {
        bail!("Unknown task: {}\n{HELP}", task.to_string_lossy());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_cargo_keeps_toolchain_but_drops_parent_provenance() {
        const MODE: &str = "RODE_XTASK_CARGO_ENV_TEST";
        const TEST: &str = "tests::nested_cargo_keeps_toolchain_but_drops_parent_provenance";
        const ACK: &str = "RODE_XTASK_CARGO_ENV_VERIFIED";
        let executable = env::current_exe().unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut command = match env::var(MODE).as_deref() {
            Ok("cargo") => {
                assert_eq!(
                    env::var("RUSTUP_TOOLCHAIN").unwrap(),
                    "selected-workspace-toolchain"
                );
                assert!(env::var_os("RUSTUP_TOOLCHAIN_SOURCE").is_none());
                println!("{ACK}");
                return;
            }
            Ok("parent") => {
                assert_eq!(
                    env::var("RUSTUP_TOOLCHAIN_SOURCE").unwrap(),
                    "toolchain-file"
                );
                Workspace {
                    root: root.path().into(),
                    cargo: executable.into(),
                    rustup: "unused-rustup".into(),
                }
                .cargo()
            }
            _ => {
                let mut command = Command::new(executable);
                command
                    .env("RUSTUP_TOOLCHAIN", "selected-workspace-toolchain")
                    .env("RUSTUP_TOOLCHAIN_SOURCE", "toolchain-file");
                command
            }
        };
        let child = if env::var(MODE).as_deref() == Ok("parent") {
            "cargo"
        } else {
            "parent"
        };
        let output = command
            .args(["--exact", TEST, "--nocapture"])
            .env(MODE, child)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        // A stale test name can exit successfully after running zero tests.
        // Require the innermost probe to acknowledge its environment checks.
        assert!(String::from_utf8_lossy(&output.stdout).contains(ACK));
        println!("{ACK}");
    }
}
