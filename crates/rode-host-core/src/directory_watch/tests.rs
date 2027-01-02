use super::*;

fn listing(path: &Path) -> Vec<Entry> {
    files::dispatch(&files::Request::List {
        path: path.to_string_lossy().into(),
    })
    .unwrap()
    .entries
}
fn subscription(path: &Path) -> Subscription {
    Subscription {
        id: 1,
        directories: vec![Directory {
            path: path.to_string_lossy().into(),
            revision: revision(&listing(path)),
        }],
    }
}

#[test]
fn listing_revision_tracks_entry_bindings_without_enumeration_noise() {
    let a = Entry {
        path: "/one/a".into(),
        name: "a".into(),
        dir: false,
    };
    let b = Entry {
        path: "/one/b".into(),
        name: "b".into(),
        dir: true,
    };
    let original = revision(&[a.clone(), b.clone()]);
    assert_eq!(original, revision(&[b.clone(), a.clone()]));
    let mut alias = a.clone();
    alias.path = "/alias/a".into();
    assert_ne!(original, revision(&[b.clone(), alias]));
    assert_ne!(original, revision(std::slice::from_ref(&a)));
    let mut changed = a.clone();
    changed.dir = true;
    assert_ne!(original, revision(&[changed, b.clone()]));
    changed = a;
    changed.name = "renamed".into();
    assert_ne!(original, revision(&[changed, b]));
}

#[test]
fn initial_check_closes_the_gap_between_cached_listing_and_registration() {
    let directory = tempfile::tempdir().unwrap();
    let initial = subscription(directory.path());
    std::fs::write(directory.path().join("created-before-watch"), "contents").unwrap();
    let mut monitor = Monitor::new(true);
    monitor.configure(&initial).unwrap();
    let path = initial.directories[0].path.clone();
    assert_eq!(monitor.check([path.clone()]), vec![path.clone()]);
    assert!(
        monitor.check([path.clone()]).is_empty(),
        "Identical changes must not flood the desktop"
    );
    monitor.configure(&subscription(directory.path())).unwrap();
    assert!(monitor.check([path]).is_empty());
}

#[cfg(target_os = "linux")]
fn notification(monitor: &mut Monitor) -> BTreeSet<String> {
    let mut fd = libc::pollfd {
        fd: monitor.native.fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert!(fd.fd >= 0, "inotify unavailable in this test environment");
    assert_eq!(
        unsafe { libc::poll(&mut fd, 1, 2000) },
        1,
        "Expected a filesystem event"
    );
    monitor.notified().unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn native_notifications_detect_create_rename_and_delete_without_polling() {
    let directory = tempfile::tempdir().unwrap();
    let mut monitor = Monitor::new(true);
    let initial = subscription(directory.path());
    let path = initial.directories[0].path.clone();
    monitor.configure(&initial).unwrap();
    assert!(monitor.check([path.clone()]).is_empty());
    for action in 0..3 {
        match action {
            0 => std::fs::write(directory.path().join("a"), "content").unwrap(),
            1 => std::fs::rename(directory.path().join("a"), directory.path().join("b")).unwrap(),
            _ => std::fs::remove_file(directory.path().join("b")).unwrap(),
        }
        let paths = notification(&mut monitor);
        assert!(paths.contains(&path));
        assert_eq!(monitor.check(paths), vec![path.clone()]);
        monitor.configure(&subscription(directory.path())).unwrap();
        assert!(monitor.check([path.clone()]).is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn subscriptions_are_nonrecursive_and_collapsed_folders_release_their_watch() {
    let directory = tempfile::tempdir().unwrap();
    let child = directory.path().join("child");
    std::fs::create_dir(&child).unwrap();
    let mut monitor = Monitor::new(true);
    let mut expanded = subscription(directory.path());
    expanded
        .directories
        .extend(subscription(&child).directories);
    monitor.configure(&expanded).unwrap();
    let child_path = child.to_string_lossy().into_owned();
    std::fs::write(child.join("a"), "a").unwrap();
    assert_eq!(notification(&mut monitor), BTreeSet::from([child_path]));
    monitor.configure(&subscription(directory.path())).unwrap();
    std::fs::write(child.join("b"), "b").unwrap();
    assert!(monitor.notified().unwrap().is_empty());
}

#[test]
fn polling_recovers_missing_and_recreated_directories_without_repeated_errors() {
    let parent = tempfile::tempdir().unwrap();
    let directory = parent.path().join("directory");
    std::fs::create_dir(&directory).unwrap();
    let initial = subscription(&directory);
    let path = initial.directories[0].path.clone();
    let mut monitor = Monitor::new(false);
    monitor.configure(&initial).unwrap();
    assert!(monitor.polling());
    assert!(monitor.check([path.clone()]).is_empty());
    std::fs::write(directory.join("new"), "a").unwrap();
    File::open(&directory)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(10)),
        )
        .unwrap();
    assert_eq!(monitor.poll_changes(), vec![path.clone()]);
    assert!(monitor.poll_changes().is_empty());
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(monitor.poll_changes(), vec![path.clone()]);
    assert!(monitor.poll_changes().is_empty());
    std::fs::create_dir(&directory).unwrap();
    assert!(
        monitor.poll_changes().is_empty(),
        "Restored original contents need no refresh"
    );
    std::fs::write(directory.join("again"), "a").unwrap();
    // Filesystems can coalesce timestamps for rapid operations. The bounded
    // full check must recover even when the metadata shortcut misses a change.
    monitor.paths.get_mut(&path).unwrap().checked = Instant::now() - FULL_POLL_INTERVAL;
    assert_eq!(monitor.poll_changes(), vec![path]);
}

#[test]
fn invalid_subscriptions_are_rejected_before_host_work() {
    let mut monitor = Monitor::new(false);
    for path in ["relative", "", "~/project"] {
        assert!(
            monitor
                .configure(&Subscription {
                    id: 1,
                    directories: vec![Directory {
                        path: path.into(),
                        revision: "a".repeat(64),
                    }]
                })
                .is_err()
        );
    }
    assert!(
        monitor
            .configure(&Subscription {
                id: 1,
                directories: vec![Directory {
                    path: "/tmp".into(),
                    revision: "not a digest".into(),
                }]
            })
            .is_err()
    );
    assert!(
        monitor
            .configure(&Subscription {
                id: 1,
                directories: vec![
                    Directory {
                        path: "/tmp".into(),
                        revision: "a".repeat(64),
                    };
                    MAX_DIRECTORIES + 1
                ]
            })
            .is_err()
    );
}

#[test]
fn replacing_a_directory_symlink_refreshes_its_expanded_descendants() {
    let root = tempfile::tempdir().unwrap();
    for (name, entry) in [("first", "old.txt"), ("second", "new.txt")] {
        let nested = root.path().join(name).join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(entry), "content").unwrap();
    }
    let link = root.path().join("current");
    std::os::unix::fs::symlink(root.path().join("first"), &link).unwrap();
    let mut expanded = subscription(&link);
    expanded
        .directories
        .extend(subscription(&link.join("nested")).directories);
    let mut monitor = Monitor::new(true);
    monitor.configure(&expanded).unwrap();
    let paths = expanded
        .directories
        .iter()
        .map(|directory| directory.path.clone())
        .collect::<Vec<_>>();
    assert!(monitor.check(paths.clone()).is_empty());
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(root.path().join("second"), &link).unwrap();
    assert_eq!(
        monitor.poll_changes(),
        paths,
        "The parent names are unchanged, but its expanded descendant changed host inodes"
    );
    // The retarget can also happen between the GUI's listing and registration.
    monitor.configure(&expanded).unwrap();
    assert_eq!(monitor.check(paths.clone()), paths);
}

#[test]
fn normal_mode_arguments_use_the_host_helper_without_a_project_environment() {
    let arguments = scoped_arguments("/tmp".into(), vec![]).unwrap();
    assert_eq!(
        arguments,
        [
            std::env::current_exe().unwrap().to_string_lossy().as_ref(),
            FLAG
        ]
    );
    assert!(scoped_arguments("/tmp".into(), vec!["broken-prefix".into()]).is_err());
}
