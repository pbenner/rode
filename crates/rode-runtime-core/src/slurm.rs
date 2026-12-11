//! Captured scheduler identity shared by runtime metadata and host launchers.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// One ordinary allocation and the installed site programs used to address it.
/// This value describes a target; the execution host still verifies ownership
/// and the captured name before every launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// Exact non-array, non-heterogeneous allocation ID.
    pub id: String,
    /// Captured name guards against selecting a different job after ID reuse.
    pub name: String,
    /// Installed squeue executable or site wrapper.
    pub queue: String,
    /// Installed srun executable or site wrapper.
    pub runner: String,
}
impl Target {
    /// Validate bounded launch/discovery metadata without granting an allocation.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 20
                && self.id.bytes().all(|b| b.is_ascii_digit()),
            "Only ordinary Slurm allocations can run project runtimes"
        );
        for program in [&self.queue, &self.runner] {
            ensure!(
                !program.trim().is_empty()
                    && !program.starts_with('-')
                    && program.len() <= 1024
                    && !program.chars().any(char::is_control),
                "Invalid squeue/srun executable"
            );
        }
        ensure!(
            crate::json_size(self)? <= 16 * 1024,
            "Slurm target metadata exceeds its limit"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target() -> Target {
        Target {
            id: "4242".into(),
            name: "rode-allocation-session".into(),
            queue: "/site programs/squeue".into(),
            runner: "/site programs/srun".into(),
        }
    }

    #[test]
    fn target_preserves_existing_wire_metadata_and_rejects_wrong_shapes() {
        let value = json!({
            "id":"4242", "name":"rode-allocation-session",
            "queue":"/site programs/squeue", "runner":"/site programs/srun"
        });
        let decoded: Target = serde_json::from_value(value.clone()).unwrap();
        decoded.validate().unwrap();
        assert_eq!(decoded, target());
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
        let mut missing_runner = value.clone();
        missing_runner.as_object_mut().unwrap().remove("runner");
        assert!(serde_json::from_value::<Target>(missing_runner).is_err());
        let mut non_string_id = value;
        non_string_id["id"] = json!(4242);
        assert!(serde_json::from_value::<Target>(non_string_id).is_err());
    }

    #[test]
    fn target_validation_keeps_native_launch_and_encoded_size_limits() {
        for id in [
            "",
            "4242_1",
            "4242+1",
            "4242.0",
            "-1",
            "123456789012345678901",
        ] {
            assert!(
                Target {
                    id: id.into(),
                    ..target()
                }
                .validate()
                .is_err()
            );
        }
        for program in [
            String::new(),
            "  ".into(),
            "--help".into(),
            "srun\nother".into(),
            "x".repeat(1025),
        ] {
            assert!(
                Target {
                    queue: program.clone(),
                    ..target()
                }
                .validate()
                .is_err()
            );
            assert!(
                Target {
                    runner: program,
                    ..target()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Target {
                name: "\"".repeat(8192),
                ..target()
            }
            .validate()
            .is_err()
        );
        assert!(
            Target {
                name: "界".repeat(6000),
                ..target()
            }
            .validate()
            .is_err()
        );
    }
}
