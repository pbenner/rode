use super::*;

#[test]
fn queue_counts_arrays_and_multi_partition_jobs_without_exposing_job_details() {
    let (total, partitions) =
        jobs("gpu|RUNNING|N/A\ngpu,cpu|PENDING|[0-10:2,15%3]\ncpu|CONFIGURING|N/A\n").unwrap();
    assert_eq!(
        total,
        JobCounts {
            running: 1,
            queued: 7,
            other: 1
        }
    );
    assert_eq!(partitions["gpu"].queued, 7);
    assert_eq!(partitions["cpu"].queued, 7);
    for (text, n) in [
        ("N/A", 1),
        ("0", 1),
        ("[0-999999%50]", 1_000_000),
        ("2-8:3", 3),
        ("[1,3,7-9]", 5),
    ] {
        assert_eq!(tasks(text).unwrap(), n, "{text}");
    }
    for text in ["1-3:0", "10-2", "1-...", "0-18446744073709551615", "bad"] {
        assert!(tasks(text).is_err(), "{text}");
    }
    assert!(jobs("gpu|RUNNING").is_err());
}

#[test]
fn capacity_deduplicates_shared_nodes_and_excludes_drained_idle_resources() {
    let text = "gpu|n1|24/8/0/32|mixed|gpu:a100:4(S:0-1)|gpu:a100:3(IDX:0,1,2)|up\ndebug|n1|24/8/0/32|mixed|gpu:a100:4(S:0-1)|gpu:a100:3(IDX:0,1,2)|up\ngpu|n2|16/16/0/32|mixed+drain|gpu:4|gpu:1(IDX:0)|up\ncpu|n3|0/64/0/64|idle|(null)|(null)|up\n";
    let (total, partitions) = nodes(text).unwrap();
    assert_eq!(total.nodes, 3);
    assert_eq!(total.idle_nodes, 1);
    assert_eq!(total.unavailable_nodes, 1);
    assert_eq!(
        total.cpus,
        Usage {
            total: 128,
            reserved: 40,
            available: 72
        }
    );
    assert_eq!(
        total.gpus,
        Usage {
            total: 8,
            reserved: 4,
            available: 1
        }
    );
    assert_eq!(partitions["debug"].gpus.total, 4);
    assert_eq!(partitions["gpu"].gpus.total, 8);
    assert_eq!(partitions["cpu"].cpus.total, 64);
    assert!(nodes("gpu|n1|3/4/0/9|idle|gpu:4|gpu:0|up").is_err());
    let (unknown, _) = nodes("gpu|n1|0/4/0/4|idle|gpu:a100:4|gpu:unknown|up").unwrap();
    assert_eq!(unknown.unknown_gpu_nodes, 1);
    assert_eq!(unknown.cpus.available, 4);
}

#[test]
fn gpu_gres_handles_types_indices_and_unknowns_without_double_counting() {
    for (gres, n) in [
        ("gpu:4,gpu:a100:4", Some(4)),
        ("gpu:a100:2(IDX:0,2),gpu:h100:1(IDX:1)", Some(3)),
        ("mps:100,shard:8", Some(0)),
        ("(null)", Some(0)),
        ("gpu:a100:bad", None),
        ("gpu:2(IDX:0,1", None),
    ] {
        assert_eq!(gpu_gres(gres), n, "{gres}");
    }
}

#[test]
fn closed_partitions_do_not_offer_idle_resources_but_shared_up_partitions_do() {
    let closed = "closed|n1|0/32/0/32|idle|gpu:4|gpu:0|down\n";
    let open = "open|n1|0/32/0/32|idle|gpu:4|gpu:0|up\n";
    let (total, _) = nodes(closed).unwrap();
    assert_eq!(total.cpus.available, 0);
    assert_eq!(total.gpus.available, 0);
    assert_eq!(total.unavailable_nodes, 1);
    assert_eq!(total.idle_nodes, 0);
    for text in [format!("{closed}{open}"), format!("{open}{closed}")] {
        let (total, partitions) = nodes(&text).unwrap();
        assert_eq!(total.nodes, 1);
        assert_eq!(total.cpus.available, 32);
        assert_eq!(total.gpus.available, 4);
        assert_eq!(total.unavailable_nodes, 0);
        assert_eq!(total.idle_nodes, 1);
        assert_eq!(partitions["closed"].cpus.available, 0);
    }
}
