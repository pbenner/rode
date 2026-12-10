//! Colibri's healthy HTTP API can conceal a failed GPU backend. Honor an explicit
//! GPU selection without rejecting ordinary CPU work in hybrid GPU/CPU models.
use anyhow::{Result, ensure};

const FAILURES: [&[u8]; 3] = [
    b"[qtier] no visible CUDA devices -> CPU path",
    b"[qtier] no CUDA devices -> CPU path",
    b"[qtier] coli_cuda_init failed -> CPU path",
];

/// A bounded diagnostic suffix, private to one engine pipe. Colibri currently
/// exposes these failures as diagnostics rather than structured health fields.
#[derive(Default)]
pub(super) struct GpuCheck {
    tail: Vec<u8>,
}
impl GpuCheck {
    pub fn observe(&mut self, bytes: &[u8]) -> Result<()> {
        self.tail.extend_from_slice(bytes);
        let failed = FAILURES.iter().any(|message| {
            self.tail
                .windows(message.len())
                .any(|part| part == *message)
        });
        // A message may straddle any read, including in otherwise unbounded logs.
        let keep = FAILURES.iter().map(|message| message.len()).max().unwrap() - 1;
        self.tail.drain(..self.tail.len().saturating_sub(keep));
        ensure!(
            !failed,
            "Colibri could not use a GPU and fell back to CPU. Check the execution target under Run on and GPU driver/device access on that host, including sandbox grants. See the model server log."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colibri_gpu_failures_survive_every_pipe_split_and_long_diagnostics() {
        for failure in FAILURES {
            for size in 1..=failure.len() {
                let mut check = GpuCheck::default();
                for _ in 0..100 {
                    check.observe("Loading 日本語…\n".as_bytes()).unwrap();
                    assert!(check.tail.len() < 64);
                }
                let mut chunks = failure.chunks(size).peekable();
                while let Some(chunk) = chunks.next() {
                    assert_eq!(check.observe(chunk).is_err(), chunks.peek().is_none());
                }
            }
        }
    }

    #[test]
    fn hybrid_cpu_work_is_not_a_failed_gpu_backend() {
        let mut check = GpuCheck::default();
        for log in [
            "[CUDA] device 0: GPU, 80 GB VRAM\n",
            "[qtier] CUDA: the dense trunk only, the experts of this container stay on the CPU\n",
            "[gpu] dense trunk -> CUDA (the routed experts stay on the CPU)\n",
            "[qtier] resident 100/200 experts | miss(CPU) 10\n",
            "[qtier] fmt=8 decode table not published -> CPU path\n",
        ] {
            check.observe(log.as_bytes()).unwrap();
        }
    }
}
