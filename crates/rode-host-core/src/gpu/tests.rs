use super::*;

#[test]
fn driver_identity_uses_pci_and_minor_numbers_instead_of_local_cuda_ordinals() {
    let gpus = crate::project::parse_nvidia(
        "0,GPU-a,00000000:03:00.0,Card,50,100,1000,40,120\n1,GPU-b,0000:04:00.0,Card,0,0,1000,30,50",
    );
    let xml = concat!(
        "<?xml version=\"1.0\"?><!DOCTYPE nvidia_smi_log SYSTEM \"nvsmi_device_v12.dtd\">",
        "<nvidia_smi_log><gpu id=\"0000:03:00.0\"><uuid>GPU-a</uuid>",
        "<minor_number>3</minor_number></gpu></nvidia_smi_log>"
    );
    let devices = reservations::nvidia_devices(xml).unwrap();
    assert!(devices["/dev/nvidia3"].iter().any(|id| gpus[0].matches(id)));
    assert!(gpus[0].matches("GPU-a"));
    assert!(gpus[0].matches("pci:0000:03:00.0"));
    assert!(!gpus[0].matches("0") && !gpus[0].matches("Card") && !gpus[0].matches(""));
    assert_eq!(pci_id("00000000:03:00.0"), pci_id("0000:03:00.0"));
    for bad in ["", "0000:03:00.8", "0000:03:ff.0", "../../proc", "N/A"] {
        assert!(pci_id(bad).is_none());
    }
    assert!(
        reservations::nvidia_devices(&xml.replace(
            "</nvidia_smi_log>",
            "<gpu><uuid>GPU-other</uuid><minor_number>3</minor_number></gpu></nvidia_smi_log>"
        ))
        .is_err()
    );
}

#[test]
fn gpu_process_records_keep_unknown_memory_and_quoted_names() {
    let mut notes = String::new();
    let processes = processes::parse_nvidia(
        "GPU-a,123,\"python, worker\",1024\nGPU-b,124,another,[Not Supported]\nbad record",
        &mut notes,
    );
    assert_eq!(processes.len(), 2);
    assert_eq!(processes[0].name, "python, worker");
    assert_eq!(processes[0].memory, Some(1024 * 1024 * 1024));
    assert_eq!(processes[1].memory, None);
    assert!(!notes.is_empty());
    assert_eq!(
        processes::job("0::/system.slice/slurmstepd.scope/job_4242/step_0/user/task_0"),
        Some("4242".into())
    );
    assert_eq!(
        processes::job("0::/system.slice/job_4242.scope/step"),
        Some("4242".into())
    );
    assert_eq!(processes::job("0::/job_42wrong/step"), None);
}

#[test]
fn process_owner_survives_unreadable_status_without_overriding_a_visible_real_uid() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("123");
    fs::create_dir(&path).unwrap();
    let owner = fs::metadata(&path).unwrap().uid();
    let mut process = Process {
        pid: 123,
        name: "driver-worker".into(),
        ..Default::default()
    };
    processes::enrich(&mut process, root.path());
    assert_eq!(process.uid, Some(owner));
    assert_eq!(process.own, owner == unsafe { libc::geteuid() });
    assert_eq!(process.name, "driver-worker");

    // Failure to read status must not discard ownership still exposed by /proc.
    fs::create_dir(path.join("status")).unwrap();
    processes::enrich(&mut process, root.path());
    assert_eq!(process.uid, Some(owner));
    fs::remove_dir(path.join("status")).unwrap();

    let real_uid = owner.wrapping_add(1);
    fs::write(
        path.join("status"),
        format!("Uid:\t{real_uid}\t{owner}\t{owner}\t{owner}\n"),
    )
    .unwrap();
    processes::enrich(&mut process, root.path());
    assert_eq!(process.uid, Some(real_uid));
    assert_eq!(process.own, real_uid == unsafe { libc::geteuid() });

    fs::remove_dir_all(path).unwrap();
    processes::enrich(&mut process, root.path());
    assert_eq!(process.uid, None);
    assert!(!process.own);
}

#[test]
fn drm_clients_are_deduplicated_and_enriched_without_reading_environments() {
    let root = tempfile::tempdir().unwrap();
    let pid = root.path().join("123");
    fs::create_dir_all(pid.join("fdinfo")).unwrap();
    let info =
        "drm-driver: amdgpu\ndrm-pdev: 0000:03:00.0\ndrm-client-id: 7\ndrm-memory-vram: 1024 KiB\n";
    fs::write(pid.join("fdinfo/1"), info).unwrap();
    fs::write(pid.join("fdinfo/2"), info).unwrap();
    fs::write(
        pid.join("status"),
        format!("Uid:\t{}\t0\t0\t0\n", unsafe { libc::geteuid() }),
    )
    .unwrap();
    fs::write(pid.join("cgroup"), "0::/slurm/job_42/step_0").unwrap();
    fs::write(pid.join("comm"), "worker\n").unwrap();
    let mut activity = Activity::default();
    processes::drm(root.path(), &mut activity, 8192);
    assert_eq!(activity.processes.len(), 1);
    assert!(activity.processes[0].own);
    assert_eq!(activity.processes[0].job.as_deref(), Some("42"));
    assert_eq!(activity.processes[0].memory, Some(1024 * 1024));
    assert_eq!(activity.processes[0].gpu, "pci:0000:03:00.0");

    let mut limited = Activity::default();
    processes::drm(root.path(), &mut limited, 1);
    assert_eq!(
        limited.processes.len(),
        1,
        "Keep the already discovered client when the scan budget is reached"
    );
    assert_eq!(limited.processes[0].memory, activity.processes[0].memory);
    assert!(limited.note.contains("incomplete"));
}

#[test]
fn scheduler_bitmap_positions_follow_verified_file_order_not_diagnostic_index() {
    let devices = reservations::device_order(concat!(
        "slurmd: Gres Name=gpu Type=a100 Count=1 Index=3 ID=7 File=/dev/nvidia3 Links=-1,0\n",
        "slurmd: Gres Name=gpu Type=a100 Count=1 Index=0 ID=7 File=/dev/nvidia0 Links=0,-1\n"
    ))
    .unwrap();
    assert_eq!(devices, ["/dev/nvidia3", "/dev/nvidia0"]);
    assert!(
        reservations::device_order("slurmd: Gres Name=gpu Count=2 File=/dev/nvidia[0-1]").is_ok()
    );
    assert!(
        reservations::device_order("slurmd: Gres Name=gpu Count=1 File=/dev/nvidia-caps/cap1")
            .is_err()
    );
    assert!(reservations::device_order("slurmd: Gres Name=gpu Count=1 File=/dev/nvidia0\nslurmd: Gres Name=gpu Count=1 File=/dev/nvidia0").is_err());
}

#[test]
fn only_the_owned_jobs_local_node_is_allowed_to_mark_a_reservation() {
    let job = "JobId=42 UserId=person(1234) JobState=RUNNING NodeList=gpu[01-02]\n Nodes=gpu01 CPU_IDs=0-7 GRES=gpu:a100:1(IDX:0)\n Nodes=gpu02 CPU_IDs=8-15 GRES=gpu:a100:1(IDX:1)\n";
    assert_eq!(
        reservations::local_indices(job, "gpu01", 1234).unwrap(),
        [0].into_iter().collect()
    );
    assert_eq!(
        reservations::local_indices(job, "gpu02", 1234).unwrap(),
        [1].into_iter().collect()
    );
    assert!(
        reservations::local_indices(job, "login", 1234)
            .unwrap()
            .is_empty()
    );
    assert!(reservations::local_indices(job, "gpu01", 5678).is_err());
    assert!(
        reservations::local_indices(&job.replace("RUNNING", "PENDING"), "gpu01", 1234)
            .unwrap()
            .is_empty()
    );
    let shared = "JobId=42 UserId=person(1234) JobState=RUNNING NodeList=gpu[01-02]\n Nodes=gpu[01-02] GRES=gpu:a100:1(IDX:0)\n";
    assert_eq!(
        reservations::local_indices(shared, "gpu01.example.org", 1234).unwrap(),
        [0].into_iter().collect()
    );
}
