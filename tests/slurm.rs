//! Deterministic scheduler parsing, exact-ID ownership checks and cancellation argument
//! isolation; no real allocation is cancelled.

#[path = "support/native.rs"]
mod native_peer;

use rode::slurm::TargetExt as _;
use rode::{
    files,
    project::{Request, Response},
    slurm,
};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
fn execute(request: &Request, peer: bool) -> anyhow::Result<Response> {
    let mut command = if peer {
        native_peer::command()
    } else {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
        command.arg("--file-helper");
        command
    };
    let mut child = command
        .env("SCANCEL_SIGNAL", "KILL")
        .env("SQUEUE_STATES", "PENDING")
        .env("SINFO_FORMAT", "must-not-leak")
        .env("SLURM_CLUSTERS", "must-not-leak")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&files::Request::Tool {
            request: request.clone(),
        })?)?;
    let out = child.wait_with_output()?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice::<files::Response>(&out.stdout)?
        .tool
        .unwrap())
}
#[test]
fn terminal_compute_uses_the_headless_helper_after_the_desktop_image_is_released() {
    // A stale optional static helper in target/ must not replace Cargo's matching
    // artifact. Set the override in a child, never in the parallel test process.
    if std::env::var_os("RODE_SLURM_HELPER_CHILD").is_none() {
        let copy = tempfile::tempdir().unwrap();
        let executable = copy.path().join("compute-helper");
        native_peer::copy_deployable(
            std::path::Path::new(env!("CARGO_BIN_EXE_rode-sessiond")),
            &executable,
        )
        .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "terminal_compute_uses_the_headless_helper_after_the_desktop_image_is_released",
                "--exact",
                "--nocapture",
            ])
            .env("RODE_SLURM_HELPER_CHILD", "1")
            .env("RODE_SESSION_HELPER", &executable)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let tools = root.path().join("tools");
    fs::create_dir(&tools).unwrap();
    for name in ["squeue", "srun"] {
        let path = tools.join(name);
        fs::write(&path, include_str!("fixtures/slurm.py")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let state = root.path().join("slurm-state");
    fs::create_dir(&state).unwrap();
    fs::write(
        state.join("job.json"),
        r#"{"id":"4242","state":"RUNNING","name":"retained-helper"}"#,
    )
    .unwrap();
    let mise = tools.join("mise");
    fs::write(&mise, "#!/bin/sh\nprintf '%s\\n' '{}'\n").unwrap();
    fs::set_permissions(&mise, fs::Permissions::from_mode(0o700)).unwrap();
    let helper = rode::sandbox::HelperBinary::new().unwrap();
    let desktop = helper.path.clone();
    let plan = rode::sandbox::Plan {
        root: root.path().to_string_lossy().into(),
        native_helper: Some(desktop.to_string_lossy().into()),
        helper: Some(helper),
        environment: rode::environment::Settings {
            mise: true,
            runtimes: std::collections::BTreeMap::from([(
                "mise".into(),
                mise.to_string_lossy().into(),
            )]),
            ..Default::default()
        },
        ..Default::default()
    };
    let target = slurm::Target {
        id: "4242".into(),
        name: "retained-helper".into(),
        queue: tools.join("squeue").to_string_lossy().into(),
        runner: tools.join("srun").to_string_lossy().into(),
    };
    let launch = target.terminal_launch(&plan, "off").unwrap();
    drop(plan);
    assert!(!desktop.exists());
    let mut command = Command::new(&launch.argv[0]);
    command
        .args(&launch.argv[1..])
        .current_dir(root.path())
        .env("SHELL", "/bin/true");
    rode::project::run(command, vec![], std::time::Duration::from_secs(10))
        .unwrap()
        .checked()
        .unwrap();
    assert!(state.join("step.json").exists());
    assert!(
        state.join("job.json").exists(),
        "Ending a consumer cannot release its allocation"
    );
}

#[test]
fn slurm_tres_counts_do_not_double_count_typed_gpu_resources() {
    for (tres, expected) in [
        ("cpu=16,gres/gpu=4,gres/gpu:a100=4", Some(4)),
        ("gres/gpu:a100=2,gres/gpu:h100=3", Some(5)),
        ("gres/gpu:1", Some(1)),
        ("gres/gpu:a100:2,gres/gpu:h100:3", Some(5)),
        ("gres:gpu:a100:2", Some(2)),
        ("gres/gpu", None),
        ("gres:gpu", None),
        ("gres/gpu::2", None),
        ("cpu=16,mem=64G", Some(0)),
        ("", None),
        ("N/A", None),
        ("gres/gpu=bad", None),
    ] {
        assert_eq!(slurm::gpu_count(tres), expected);
    }
    for id in ["12", "12_3", "12+1", "12_3+1"] {
        assert!(slurm::valid_id(id));
    }
    for id in [
        "",
        "--all",
        "12.0",
        "12,13",
        "12_[1-3]",
        "12;echo bad",
        "12_",
        "12++3",
    ] {
        assert!(!slurm::valid_id(id), "{id}");
    }
}

#[test]
fn explicit_gpu_requests_remain_visible_without_gpu_accounting() {
    for (state, accounting, per_job, expected) in [
        (
            "PENDING",
            "cpu=1,mem=80G,node=1,billing=1",
            "gres/gpu:1",
            None,
        ),
        (
            "RUNNING",
            "cpu=1,mem=80G,node=1,billing=1",
            "gres/gpu:1",
            None,
        ),
        ("RUNNING", "cpu=1,gres/gpu=4", "gres/gpu:1", Some(4)),
        ("PENDING", "cpu=1,gres/gpu=1", "gres/gpu:1", None),
    ] {
        let row = format!(
            "14892|{state}|0:00|2:00:00|gpu-test|{accounting}|{per_job}|N/A|cpu=1|N/A|1|1|*|training|project"
        );
        let job = slurm::parse(&row).unwrap().jobs.remove(0);
        assert_eq!(job.cpus(), Some(1));
        assert_eq!(
            job.resource("mem"),
            if accounting.contains("mem=") {
                Some("80G")
            } else {
                None
            }
        );
        assert_eq!(job.requested_gpus, Some(1));
        assert_eq!(job.gpus, expected);
        assert_eq!(job.name, "training|project");
    }
    for (scopes, nodes, tasks, sockets, expected) in [
        (
            ["N/A", "gres/gpu:a100:2", "cpu=1", "N/A"],
            "3",
            "3",
            "*",
            Some(6),
        ),
        (
            ["N/A", "gres:gpu:a100:2", "cpu=1", "N/A"],
            "3",
            "3",
            "*",
            Some(6),
        ),
        (
            ["N/A", "N/A", "cpu=1,gres/gpu:2", "N/A"],
            "1",
            "4",
            "*",
            Some(8),
        ),
        (
            ["N/A", "N/A", "cpu=1", "gres/gpu:2"],
            "3",
            "3",
            "2",
            Some(12),
        ),
        (
            ["gres/gpu:8", "gres/gpu:4", "gres/gpu:2", "N/A"],
            "2",
            "4",
            "*",
            Some(8),
        ),
        (
            ["gres/gpu:a100:1", "gres/gpu:h100:2", "cpu=1", "N/A"],
            "3",
            "3",
            "*",
            Some(7),
        ),
        (
            [
                "gres/gpu:8",
                "gres/gpu:a100:2,gres/gpu:h100:1",
                "cpu=1",
                "N/A",
            ],
            "3",
            "3",
            "*",
            Some(9),
        ),
        (["N/A", "N/A", "cpu=1", "N/A"], "1", "N/A", "*", Some(0)),
        (
            ["N/A", "gres/gpu:2", "cpu=1", "N/A"],
            "N/A",
            "N/A",
            "*",
            None,
        ),
        (["N/A", "N/A", "cpu=1", "gres/gpu:2"], "3", "3", "*", None),
        (["gres/gpu:bad", "N/A", "cpu=1", "N/A"], "1", "1", "*", None),
        (
            ["N/A", "gres/gpu:18446744073709551615", "cpu=1", "N/A"],
            "2",
            "2",
            "*",
            None,
        ),
    ] {
        let row = format!(
            "42|PENDING|0:00|2:00:00|(Resources)|cpu=1|{}|{nodes}|{tasks}|{sockets}|training",
            scopes.join("|")
        );
        let job = slurm::parse(&row).unwrap().jobs.remove(0);
        assert_eq!(job.requested_gpus, expected, "{row}");
        assert_eq!(job.gpus, None);
    }
}

#[test]
fn cpu_counts_do_not_treat_missing_or_malformed_accounting_as_zero() {
    for (accounting, expected) in [
        ("cpu=8,mem=80G", Some(8)),
        ("cpu=0", Some(0)),
        ("billing=8,mem=80G", None),
        ("N/A", None),
        ("cpu=invalid", None),
        ("cpu=", None),
        ("cpu=18446744073709551616", None),
        ("cpufoo=4,gres/cpu=8", None),
    ] {
        let row = format!(
            "42|RUNNING|0:00|2:00:00|gpu-test|{accounting}|N/A|N/A|cpu=1|N/A|1|1|*|training"
        );
        let job = slurm::parse(&row).unwrap().jobs.remove(0);
        assert_eq!(job.cpus(), expected, "{row}");
    }
}
#[test]
fn native_and_remote_slurm_queries_and_releases_use_exact_owned_allocations() {
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue");
    let cancel = root.path().join("cancel");
    let log = root.path().join("cancelled");
    fs::write(&queue, r#"#!/usr/bin/python3
import os,sys
assert 'SLURM_CLUSTERS' not in os.environ
assert 'SQUEUE_STATES' not in os.environ
assert sys.argv[sys.argv.index('--user')+1] == str(os.geteuid())
assert '--local' in sys.argv
assert 'tres-per-job:0|' in sys.argv[sys.argv.index('--Format')+1]
print('12|RUNNING|2:30|1:00:00|gpu01|cpu=16,gres/gpu=4,gres/gpu:a100=4|gres/gpu:4|N/A|cpu=16|N/A|1|1|*|training')
print('13|PENDING|0:00|2:00:00|(Resources)|cpu=1,mem=80G,node=1|gres/gpu:8|N/A|cpu=1|N/A|1|1|*|waiting')
"#).unwrap();
    fs::write(&cancel,format!("#!/usr/bin/python3\nimport os,sys,json\nassert 'SCANCEL_SIGNAL' not in os.environ\nassert 'SLURM_CLUSTERS' not in os.environ\nassert sys.argv[1:4]==['--user',str(os.geteuid()),'--']\nassert sys.argv[4] in ('12','13')\nopen({:?},'w').write(json.dumps(sys.argv[1:]))\n",log.to_str().unwrap())).unwrap();
    for path in [&queue, &cancel] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let request = Request::Slurm {
        root: root.path().to_string_lossy().into(),
        queue: queue.to_string_lossy().into(),
        cancel_program: cancel.to_string_lossy().into(),
        cancel: None,
    };
    let mut previous = None;
    for peer in [false, true] {
        let Response::Slurm(snapshot) = execute(&request, peer).unwrap() else {
            panic!()
        };
        assert_eq!(snapshot.jobs[0].gpus, Some(4));
        assert_eq!(snapshot.jobs[0].requested_gpus, Some(4));
        assert_eq!(snapshot.jobs[1].gpus, None);
        assert_eq!(snapshot.jobs[1].requested_gpus, Some(8));
        assert!(snapshot.jobs[0].allocated());
        assert!(!snapshot.jobs[1].allocated());
        if let Some(previous) = previous {
            assert_eq!(serde_json::to_value(&snapshot).unwrap(), previous);
        }
        previous = Some(serde_json::to_value(snapshot).unwrap());
        for id in ["99", "12.0", "--all"] {
            let mut bad = request.clone();
            if let Request::Slurm { cancel, .. } = &mut bad {
                *cancel = Some(id.into());
            }
            assert!(execute(&bad, peer).is_err());
            assert!(!log.exists());
        }
        for id in ["12", "13"] {
            let mut release = request.clone();
            if let Request::Slurm { cancel, .. } = &mut release {
                *cancel = Some(id.into());
            }
            let Response::Command(result) = execute(&release, peer).unwrap() else {
                panic!()
            };
            assert!(result.success());
            let args: Vec<String> = serde_json::from_slice(&fs::read(&log).unwrap()).unwrap();
            assert_eq!(args.last().unwrap(), id);
            fs::remove_file(&log).unwrap();
        }
    }
}

#[test]
fn allocation_fields_are_literal_and_resource_defaults_are_normalized() {
    let root = tempfile::tempdir().unwrap();
    let allocator = root.path().join("allocator");
    let options = root.path().join("options.json");
    fs::write(
        &allocator,
        format!(
            "#!/usr/bin/python3\nimport json,sys\nopen({:?},'w').write(json.dumps(sys.argv[1:]))\n",
            options.to_str().unwrap()
        ),
    )
    .unwrap();
    fs::set_permissions(&allocator, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = slurm::Allocation {
        allocator: allocator.to_string_lossy().into(),
        account: "science ' $(touch injected) ; echo wrong".into(),
        constraint: "gpu&fast".into(),
        time: "2:30".into(),
        cpus: 4,
        nodes: 2,
        gpus: 2,
        ..Default::default()
    };
    let id = rode_session::new_id().unwrap();
    let launch = settings.reserve(&id).unwrap();
    let output = Command::new(&launch.argv[0])
        .args(&launch.argv[1..])
        .current_dir(root.path())
        .env("SHELL", "/bin/sh")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!root.path().join("injected").exists());
    let args: Vec<String> = serde_json::from_slice(&fs::read(options).unwrap()).unwrap();
    assert!(args.contains(&format!("--account={}", settings.account)));
    assert!(args.contains(&"--constraint=gpu&fast".into()));
    assert!(args.contains(&"--time=2:30:00".into()));
    assert!(args.contains(&"--mem=80G".into()));
    assert!(args.contains(&"--gpus=2".into()));
    assert!(args.contains(&"--cpus-per-task=4".into()));
    assert!(args.contains(&"--ntasks-per-node=1".into()));
    assert!(args.contains(&"--nodes=2".into()));
    assert!(args.contains(&"--kill-command=TERM".into()));
    let command = args.iter().position(|arg| !arg.starts_with("--")).unwrap();
    assert_eq!(&args[command..], ["sleep", "infinity"]);
    for invalid in [
        slurm::Allocation {
            nodes: 0,
            ..Default::default()
        },
        slurm::Allocation {
            allocator: "--no-shell".into(),
            ..Default::default()
        },
        slurm::Allocation {
            account: "line\nbreak".into(),
            ..Default::default()
        },
        slurm::Allocation {
            time: "2:99".into(),
            ..Default::default()
        },
        slurm::Allocation {
            time: "0".into(),
            ..Default::default()
        },
        slurm::Allocation {
            memory: "0".into(),
            ..Default::default()
        },
    ] {
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn compute_steps_revalidate_identity_preserve_stdio_and_enforce_compute_policy() {
    // Exercise Cargo's fallback even when a local validation shell supplies a
    // smaller release helper. Keep environment changes in isolated children.
    if std::env::var_os("RODE_SLURM_NOTEBOOK_HELPER_CHILD").is_none() {
        let mut sources = vec![
            ("Cargo fallback", None),
            (
                "explicit Cargo artifact",
                Some(native_peer::binary().into()),
            ),
        ];
        if let Some(source) = std::env::var_os("RODE_TEST_SESSION_HELPER") {
            sources.push(("configured artifact", Some(source)));
        }
        for (case, source) in sources {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "compute_steps_revalidate_identity_preserve_stdio_and_enforce_compute_policy",
                    "--exact",
                    "--nocapture",
                ])
                .env("RODE_SLURM_NOTEBOOK_HELPER_CHILD", "1")
                .env_remove("RODE_TEST_SESSION_HELPER")
                .env_remove("RODE_SESSION_HELPER")
                .env_remove("RODE_HOST_HELPER");
            if let Some(source) = source {
                command.env("RODE_TEST_SESSION_HELPER", source);
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{case}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let tools = root.path().join("tools");
    fs::create_dir(&tools).unwrap();
    for name in ["srun", "squeue"] {
        let path = tools.join(name);
        fs::write(&path, include_str!("fixtures/slurm.py")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let state = root.path().join("slurm-state");
    fs::create_dir(&state).unwrap();
    let record = state.join("job.json");
    let job =
        serde_json::json!({"id":"4242", "state":"RUNNING", "name":"a ' $(touch injected) | job"});
    fs::write(&record, job.to_string()).unwrap();
    let target = slurm::Target {
        id: "4242".into(),
        name: job["name"].as_str().unwrap().into(),
        queue: "tools/squeue".into(),
        runner: "tools/srun".into(),
    };
    let source = std::env::var_os("RODE_TEST_SESSION_HELPER")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| native_peer::binary().into());
    let original_digest = rode::files::digest(&fs::read(&source).unwrap());
    let helper = root.path().join("compute-helper");
    native_peer::copy_deployable(&source, &helper).unwrap();
    assert_eq!(
        rode::files::digest(&fs::read(&source).unwrap()),
        original_digest
    );
    assert!(helper.metadata().unwrap().len() <= rode_host_protocol::helper::MAX_EXECUTABLE);
    let plan = rode::sandbox::Plan {
        root: root.path().to_string_lossy().into(),
        native_helper: Some(helper.to_string_lossy().into()),
        ..Default::default()
    };
    let runtime = root.path().join("fixture-runtime");
    fs::write(&runtime, "#!/usr/bin/python3\nimport json,os,sys\nrequest=json.loads(sys.stdin.readline())\nprint(json.dumps(dict(request=request,job=os.environ['SLURM_JOB_ID'],gpu=os.environ['CUDA_VISIBLE_DEVICES'],cwd=os.getcwd())))\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    let argv = target
        .notebook_argv(&plan, runtime.to_str().unwrap())
        .unwrap();
    let mut payload: serde_json::Value;
    let execute = |argv: &[String], peer: bool| {
        let mut command = if peer {
            let mut cmd = Command::new(native_peer::binary());
            cmd.arg("--process");
            cmd
        } else {
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..]);
            cmd
        };
        command
            .current_dir(root.path())
            .env("SHELL", &runtime)
            .env("SLURM_JOB_ID", "stale")
            .env("CUDA_VISIBLE_DEVICES", "wrong")
            .env("SALLOC_NO_SHELL", "1")
            .env("SRUN_EXPORT_ENV", "NONE")
            .env("SLURM_CLUSTERS", "wrong-cluster")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A parallel PTY fork may inherit the just-closed copy writer until
        // exec. Match production's bounded ETXTBSY handling for this new helper.
        let until = Instant::now() + Duration::from_secs(2);
        let mut child = loop {
            match command.spawn() {
                Err(error)
                    if error.raw_os_error() == Some(libc::ETXTBSY) && Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => break result.unwrap(),
            }
        };
        let mut input = child.stdin.take().unwrap();
        if peer {
            writeln!(input, "{}", serde_json::json!({"root":plan.root,"prefix":[],"argv":argv,"python":"off","python_program":false,"environment":{}})).unwrap();
        }
        writeln!(input, "{{\"code\":\"hello\"}}").unwrap();
        // Keep the peer's request channel open until its owned child has replied.
        let output = child.wait_with_output().unwrap();
        drop(input);
        output
    };
    let terminal = target.terminal_launch(&plan, "off").unwrap();
    assert_eq!(terminal.job_name, target.name);
    assert_eq!(terminal.argv[1], "--slurm-terminal");
    for (launch, wrong_entry) in [
        (&argv, "--slurm-terminal"),
        (&terminal.argv, "--slurm-step"),
    ] {
        let output = Command::new(&launch[0])
            .arg(wrong_entry)
            .args(&launch[2..])
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("does not match its helper entry point")
        );
    }
    for argv in [argv, terminal.argv] {
        for peer in [false, true] {
            let output = execute(&argv, peer);
            assert!(
                output.status.success(),
                "peer={peer}, status={}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(response["job"], "4242");
            assert_eq!(response["gpu"], "0,1");
            assert_eq!(response["request"]["code"], "hello");
            assert_eq!(response["cwd"], root.path().to_string_lossy().as_ref());
            assert!(!root.path().join("injected").exists());

            for changed in [
                serde_json::json!({"id":"4242", "state":"PENDING", "name":job["name"]}),
                serde_json::json!({"id":"4242", "state":"RUNNING", "name":"reused id"}),
            ] {
                fs::remove_file(state.join("step.json")).unwrap();
                fs::write(&record, changed.to_string()).unwrap();
                let failed = execute(&argv, peer);
                assert!(!failed.status.success());
                assert!(!state.join("step.json").exists());
                assert!(
                    String::from_utf8_lossy(&failed.stderr).contains("no longer your running job")
                );
                fs::write(&record, job.to_string()).unwrap();
                // Restore the marker for the next refusal case.
                fs::write(state.join("step.json"), "").unwrap();
            }
            fs::remove_file(&record).unwrap();
            assert!(!execute(&argv, peer).status.success());
            fs::write(&record, job.to_string()).unwrap();
            let mut sandboxed = argv.clone();
            payload = serde_json::from_str(argv.last().unwrap()).unwrap();
            payload["prefix"] = serde_json::json!(["/bin/false"]);
            *sandboxed.last_mut().unwrap() = payload.to_string();
            let failed = execute(&sandboxed, peer);
            assert!(!failed.status.success());
            assert!(failed.stdout.is_empty());
        }
    }
    for id in ["12_3", "12+1", "--all", "12.0"] {
        let mut invalid = target.clone();
        invalid.id = id.into();
        assert!(invalid.notebook_argv(&plan, "off").is_err());
    }
}

#[test]
fn scheduler_overview_stays_aggregate_and_partial_failures_do_not_hide_available_data() {
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue");
    let info = root.path().join("info");
    fs::write(
        &queue,
        r#"#!/usr/bin/python3
import os, sys
assert 'SQUEUE_STATES' not in os.environ
assert 'SLURM_CLUSTERS' not in os.environ
assert '--user' not in sys.argv and '--local' in sys.argv
assert sys.argv[sys.argv.index('--format')+1] == '%P|%T|%K'
assert os.environ['SLURM_BITSTR_LEN'] == '0'
print('gpu|RUNNING|N/A')
print('gpu,cpu|PENDING|[0-10:2,15%2]')
"#,
    )
    .unwrap();
    fs::write(&info, r#"#!/usr/bin/python3
import os, sys
assert 'SINFO_FORMAT' not in os.environ
assert 'SLURM_CLUSTERS' not in os.environ
assert '--Node' in sys.argv and '--local' in sys.argv
assert sys.argv[sys.argv.index('--Format')+1] == 'PartitionName:0|,NodeList:0|,CPUsState:0|,StateLong:0|,Gres:0|,GresUsed:0|,Available:0'
print('gpu*|n1|2/2/0/4|mixed|gpu:4|gpu:2(IDX:0,1)|up')
print('debug|n1|2/2/0/4|mixed|gpu:4|gpu:2(IDX:0,1)|up')
"#).unwrap();
    for path in [&queue, &info] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let request = Request::SlurmOverview {
        root: root.path().to_string_lossy().into(),
        queue: queue.to_string_lossy().into(),
        info: info.to_string_lossy().into(),
    };
    for peer in [false, true] {
        let Response::SlurmOverview(overview) = execute(&request, peer).unwrap() else {
            panic!()
        };
        assert_eq!(overview.jobs.as_ref().unwrap().queued, 7);
        assert_eq!(overview.capacity.as_ref().unwrap().nodes, 1);
        assert_eq!(overview.capacity.as_ref().unwrap().gpus.total, 4);
        assert_eq!(
            overview
                .partitions
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["cpu", "debug", "gpu"]
        );
        assert!(overview.partitions[0].capacity.is_none());
        let mut capacity_only = request.clone();
        if let Request::SlurmOverview { queue, .. } = &mut capacity_only {
            *queue = root.path().join("missing-squeue").to_string_lossy().into();
        }
        let Response::SlurmOverview(overview) = execute(&capacity_only, peer).unwrap() else {
            panic!()
        };
        assert!(overview.jobs.is_none());
        assert_eq!(overview.capacity.unwrap().gpus.available, 2);
        assert!(overview.partitions.iter().all(|p| p.jobs.is_none()));
        assert!(overview.warning.contains("Queue counts unavailable"));
        let mut partial = request.clone();
        if let Request::SlurmOverview { info, .. } = &mut partial {
            *info = root.path().join("missing-sinfo").to_string_lossy().into();
        }
        let Response::SlurmOverview(overview) = execute(&partial, peer).unwrap() else {
            panic!()
        };
        assert!(overview.capacity.is_none());
        assert_eq!(overview.jobs.unwrap().running, 1);
        assert!(overview.warning.contains("Partition capacity unavailable"));
        if let Request::SlurmOverview { queue, .. } = &mut partial {
            *queue = root.path().join("missing-squeue").to_string_lossy().into();
        }
        assert!(execute(&partial, peer).is_err());
    }
}
