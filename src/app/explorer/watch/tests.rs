use super::*;

fn entry(path: &str, dir: bool) -> Entry {
    Entry {
        path: path.into(),
        name: ssh::display_name(path).into(),
        dir,
    }
}

#[test]
fn watch_set_uses_reachable_expanded_directories_and_never_hidden_subtrees() {
    let mut state = model::State::default();
    state.directories.insert(
        "/project".into(),
        vec![
            entry("/project/open", true),
            entry("/project/closed", true),
            entry("/project/.hidden", true),
        ],
    );
    state.directories.insert(
        "/project/open".into(),
        vec![entry("/project/open/child", true)],
    );
    for path in ["/project/open/child", "/project/closed", "/project/.hidden"] {
        state.directories.insert(path.into(), vec![]);
        state.expanded.insert(path.into());
    }
    let paths = |state: &model::State, hidden| {
        state
            .watched("/project", hidden)
            .into_iter()
            .map(|dir| dir.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(&state, false), ["/project", "/project/closed"]);
    state.expanded.insert("/project/open".into());
    assert_eq!(
        paths(&state, false),
        [
            "/project",
            "/project/closed",
            "/project/open",
            "/project/open/child"
        ]
    );
    assert_eq!(paths(&state, true).len(), 5);
    state.expanded.remove("/project/open");
    assert_eq!(paths(&state, false), ["/project", "/project/closed"]);
}

#[test]
fn late_notifications_cannot_reload_a_replaced_or_unsubscribed_directory() {
    let mut watch = State::default();
    watch.replace(vec![Directory {
        path: "/project".into(),
        revision: "a".repeat(64),
    }]);
    let old = watch.id;
    watch.event(Event::Ready {
        id: old,
        polling: false,
    });
    assert!(watch.ready());
    watch.replace(vec![Directory {
        path: "/other".into(),
        revision: "b".repeat(64),
    }]);
    watch.event(Event::Ready {
        id: old,
        polling: false,
    });
    watch.event(Event::Changed {
        id: old,
        paths: vec!["/project".into()],
    });
    assert!(!watch.ready());
    assert!(watch.changed.is_empty());
    watch.event(Event::Changed {
        id: watch.id,
        paths: vec!["/other".into(), "/unwatched".into(), "/other".into()],
    });
    assert_eq!(watch.changed, BTreeSet::from(["/other".into()]));
    watch.stop();
    assert!(watch.changed.is_empty());
    assert!(watch.directories.is_empty());
    assert!(watch.dirty);
}

#[test]
fn an_unchanged_listing_does_not_restart_the_subscription() {
    let directories = vec![Directory {
        path: "/project".into(),
        revision: "a".repeat(64),
    }];
    let mut watch = State::default();
    watch.replace(directories.clone());
    let id = watch.id;
    watch.event(Event::Ready { id, polling: false });
    watch.outgoing = None;
    watch.invalidate();
    watch.replace(directories);
    assert_eq!(watch.id, id);
    assert!(watch.ready());
    assert!(watch.outgoing.is_none());
}
