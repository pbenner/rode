use super::*;

fn process(uid: u32) -> Process {
    Process {
        uid: Some(uid),
        user: uid.to_string(),
        ..Default::default()
    }
}

#[test]
fn directory_names_are_batched_cached_and_retried_without_changing_ownership() {
    let now = Instant::now();
    let local = [(1, "local-user".into())].into_iter().collect();
    let mut processes = vec![process(1), process(42), process(42), process(43)];
    processes[0].user = "local-user".into();
    processes[1].own = true;
    let mut cache = Cache::default();
    cache.resolve(&mut processes, &local, now, |uids| {
        assert_eq!(uids, [42, 43]);
        [(42, "directory-user".into())].into_iter().collect()
    });
    assert_eq!(
        processes
            .iter()
            .map(|p| p.user.as_str())
            .collect::<Vec<_>>(),
        ["local-user", "directory-user", "directory-user", "43"]
    );
    assert!(processes[1].own && !processes[2].own);
    assert_eq!(processes[1].uid, Some(42));
    processes[1].user = "42".into(); // The next host sample starts from numeric metadata again.
    cache.resolve(
        &mut processes,
        &local,
        now + MISSING_TTL - Duration::from_millis(1),
        |_| panic!("Use cached names and misses"),
    );
    assert_eq!(processes[1].user, "directory-user");
    cache.resolve(&mut processes, &local, now + MISSING_TTL, |uids| {
        assert_eq!(uids, [43]);
        [(43, "new-user".into())].into_iter().collect()
    });
    assert_eq!(processes[3].user, "new-user");
    cache.resolve(&mut processes, &local, now + FOUND_TTL, |uids| {
        assert_eq!(uids, [42]);
        [(42, "renamed-user".into())].into_iter().collect()
    });
    assert_eq!(processes[1].user, "renamed-user");
    cache.resolve(
        &mut processes,
        &local,
        now + FOUND_TTL + MISSING_TTL,
        |uids| {
            assert_eq!(uids, [43]);
            Default::default()
        },
    );
    assert_eq!(
        processes[3].user, "43",
        "An unsuccessful refresh must clear the old directory name"
    );
    assert_eq!(processes[1].user, "renamed-user");
    processes.push(Process::default());
    cache.resolve(
        &mut processes,
        &local,
        now + FOUND_TTL + MISSING_TTL,
        |_| panic!("Use cached misses"),
    );
    assert_eq!(processes.last().unwrap().user, "Unknown");
    cache.resolve(&mut [], &local, now + FOUND_TTL + MISSING_TTL, |_| {
        panic!("No owners to resolve")
    });
    assert!(cache.entries.is_empty());
}

#[test]
fn nss_lookup_keeps_partial_results_and_ignores_unrequested_or_invalid_accounts() {
    let mut command = Command::new("sh");
    command.args(["-c", r#"
        test "$1" = passwd && test "$2" = 42 && test "$3" = 43 || exit 1
        printf '%s\n' 'alice@example.org:x:42:1:Alice:/home/alice:/bin/sh' 'other-user:x:99:1::/:/bin/sh' ':x:43:1::/:/bin/sh'
        exit 2
    "#, "getent-fixture"]);
    assert_eq!(
        lookup(command, &[42, 43]),
        [(42, "alice@example.org".into())].into_iter().collect()
    );
    let mut command = Command::new("sh");
    command.args(["-c", "printf 'wrong:x:42:1::/:/bin/sh'; exit 1"]);
    assert!(lookup(command, &[42]).is_empty());
    assert!(lookup(Command::new("missing-account-tool"), &[42]).is_empty());
    assert!(lookup(Command::new("missing-account-tool"), &[]).is_empty());
}
