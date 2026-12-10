//! Engine-specific argv and environment; transport, ownership and endpoints stay shared.
use super::*;
use rode_runtime_core::inference::{Backend, Profile};
use std::ffi::OsString;

fn model(profile: &Profile) -> Result<OsString> {
    let path = rode_host_core::files::expand_home(&profile.model);
    if profile.backend == Backend::Colibri
        || path.exists()
        || path.is_absolute()
        || profile.model.starts_with(['.', '~'])
    {
        let path = path
            .canonicalize()
            .context("Model folder is unavailable on the execution host")?;
        ensure!(path.is_dir(), "Choose a prepared model folder");
        return Ok(path.into_os_string());
    }
    // vLLM may download a named model only after the explicit Start action.
    // Path-like invalid identifiers must not silently become Hub requests.
    let parts: Vec<_> = profile.model.split('/').collect();
    ensure!(
        (1..=2).contains(&parts.len())
            && parts.iter().all(|part| {
                !part.is_empty()
                    && *part != "."
                    && *part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            }),
        "Choose a local model folder or Hugging Face model ID (owner/model)"
    );
    Ok(profile.model.clone().into())
}

pub(super) fn command(profile: &Profile, key: &str, port: u16) -> Result<Command> {
    let program =
        rode_host_core::command::resolve_program(&std::env::current_dir()?, &profile.executable);
    let mut command = Command::new(program);
    let model = model(profile)?;
    command.arg("serve");
    match profile.backend {
        Backend::Colibri => {
            command
                .arg("--model")
                .arg(model)
                .args([
                    "--model-id",
                    &profile.model_id,
                    "--ctx",
                    &profile.context.to_string(),
                    "--ngen",
                    &profile.output.to_string(),
                    "--gpu",
                    if profile.gpu { "auto" } else { "none" },
                ])
                .env("COLI_API_KEY", key)
                .env_remove("VLLM_API_KEY");
        }
        Backend::Vllm => {
            command
                .arg(model)
                .args([
                    "--served-model-name",
                    &profile.model_id,
                    "--max-model-len",
                    &profile.context.to_string(),
                    "--generation-config",
                    "vllm",
                    "--override-generation-config",
                    &serde_json::json!({"max_new_tokens": profile.output}).to_string(),
                    "--tensor-parallel-size",
                    &profile.vllm.tensor_parallel.to_string(),
                    "--distributed-executor-backend",
                    "mp",
                    "--gpu-memory-utilization",
                    &(f64::from(profile.vllm.memory_percent) / 100.).to_string(),
                    "--dtype",
                    &profile.vllm.dtype,
                    "--enable-auto-tool-choice",
                    "--tool-call-parser",
                    &profile.vllm.tool_parser,
                ])
                .env("VLLM_API_KEY", key)
                .env_remove("COLI_API_KEY");
            if !profile.vllm.reasoning_parser.is_empty() {
                command.args(["--reasoning-parser", &profile.vllm.reasoning_parser]);
            }
            if !profile.gpu {
                // CPU selection requires vLLM's CPU build. A GPU build must fail,
                // rather than quietly consuming a GPU in a CPU-selected profile.
                for name in [
                    "CUDA_VISIBLE_DEVICES",
                    "HIP_VISIBLE_DEVICES",
                    "ROCR_VISIBLE_DEVICES",
                ] {
                    command.env(name, "");
                }
            }
        }
    }
    command.args(["--host", "127.0.0.1", "--port", &port.to_string()]);
    Ok(command)
}

pub(super) fn spawn(profile: &Profile, key: &str, port: u16) -> Result<Child> {
    command(profile, key, port)?
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|error| {
            let backend = profile.backend.label();
            let help = match error.kind() {
                std::io::ErrorKind::NotFound => format!("Install {backend} there or select its full executable path. If it is installed, check its interpreter and sandbox access."),
                std::io::ErrorKind::PermissionDenied => "Check executable permissions and project sandbox access.".into(),
                _ => format!("Check the {backend} installation and project sandbox access."),
            };
            anyhow::Error::new(error).context(format!("Cannot start {backend} '{}' on the execution host. {help}", profile.executable))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vllm_launch_keeps_keys_out_of_argv_and_preserves_gpu_visibility() {
        let mut profile = Profile {
            backend: Backend::Vllm,
            executable: "vllm".into(),
            model: "Qwen/model".into(),
            ..Default::default()
        };
        profile.vllm.tool_parser = "hermes".into();
        profile.vllm.reasoning_parser = "deepseek_r1".into();
        profile.vllm.tensor_parallel = 2;
        let gpu = command(&profile, "private-capability", 1234).unwrap();
        let argv: Vec<_> = gpu
            .get_args()
            .map(|v| v.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&argv[..2], &["serve", "Qwen/model"]);
        assert!(
            argv.windows(2)
                .any(|p| p == ["--tensor-parallel-size", "2"])
        );
        assert!(argv.windows(2).any(|p| p == ["--host", "127.0.0.1"]));
        assert!(
            argv.windows(2)
                .any(|p| p == ["--reasoning-parser", "deepseek_r1"])
        );
        assert!(argv.iter().all(|v| !v.contains("private-capability")));
        assert!(!gpu.get_envs().any(|(k, _)| k == "CUDA_VISIBLE_DEVICES"));
        assert!(
            gpu.get_envs()
                .any(|(k, v)| k == "VLLM_API_KEY" && v == Some("private-capability".as_ref()))
        );
        profile.gpu = false;
        let cpu = command(&profile, "private-capability", 1234).unwrap();
        assert!(
            cpu.get_envs()
                .any(|(k, v)| k == "CUDA_VISIBLE_DEVICES" && v == Some("".as_ref()))
        );
        profile.model = "/missing/local/model".into();
        assert!(command(&profile, "key", 1234).is_err());
        profile.model = "owner/model/invalid".into();
        assert!(command(&profile, "key", 1234).is_err());
    }
}
