//! Native panel layout, focus, disclosure and scrolling regressions.
use super::*;
#[test]
fn keyed_links_keep_focus_across_containers_and_do_not_alias_other_panels() {
    let ctx = egui::Context::default();
    let mut link = protocol::Link {
        key: "docs".into(),
        label: "Documentation".into(),
        url: "https://example.com".into(),
    };
    let mut first_id = None;
    for frame in 0..3 {
        link.label = format!("Documentation {frame}");
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui
                    .push_id(format!("container-{frame}"), |ui| {
                        render_link(ui, "first", &link)
                    })
                    .inner;
                let other = render_link(ui, "second", &link);
                assert_ne!(response.id, other.id);
                if let Some(id) = first_id {
                    assert_eq!(response.id, id);
                    assert!(response.has_focus());
                    assert!(!other.has_focus());
                } else {
                    first_id = Some(response.id);
                    response.request_focus();
                }
            });
        });
    }
}
#[test]
fn chart_focus_and_zoom_survive_reparenting_and_stay_isolated_between_panels() {
    use protocol::Content;
    let ctx = egui::Context::default();
    ctx.style_mut(|style| style.animation_time = 0.);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chart-identity.json");
    ui_probe::install_at(&ctx, path.clone());
    let bars: Vec<_> = (0..128)
        .map(|at| serde_json::json!({"at":at,"open":10,"high":10,"low":10,"close":10,"volume":0}))
        .collect();
    let plot: protocol::Chart = serde_json::from_value(serde_json::json!({
        "key":"latency", "title":"Latency", "series":{"name":"Service", "currency":"ms", "exchange":"local", "bars":bars}
    })).unwrap();
    let mut first = Instance {
        id: "first-panel".into(),
        view: View {
            title: "Service".into(),
            charts: vec![plot.clone()],
            sections: vec![protocol::Section {
                key: "details".into(),
                title: "Details".into(),
                collapsible: true,
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut second = Instance {
        id: "second-panel".into(),
        view: View {
            title: "Another service".into(),
            charts: vec![plot],
            content: vec![Content::Chart {
                key: "latency".into(),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut initial = chart::View::default();
    initial.zoom(0.5, 0.5, 128);
    first.chart_views.insert("latency".into(), initial);
    for frame in 0..4 {
        let chart = Content::Chart {
            key: "latency".into(),
        };
        let section = Content::Section {
            key: "details".into(),
        };
        first.view.sections[0].content.clear();
        if matches!(frame, 1 | 2) {
            first.view.content = vec![section];
            first.view.sections[0].content = vec![chart];
        } else {
            first.view.content = vec![chart, section];
        }
        if frame == 2 {
            first.view.charts[0].title = "Renamed latency".into();
            first.view.sections[0].title = "Renamed details".into();
        }
        first.view.validate_version(3).unwrap();
        second.view.validate_version(3).unwrap();
        let before = first.chart_views["latency"];
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 1400.),
                )),
                events: if frame == 1 {
                    vec![egui::Event::Key {
                        key: Key::Plus,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if frame == 0 {
                        ui.memory_mut(|memory| {
                            memory.request_focus(
                                egui::Id::new(("extension-chart-root", "first-panel", "latency"))
                                    .with(("extension-chart", "latency")),
                            )
                        });
                    }
                    let content = first.view.content.clone();
                    ui.push_id(format!("changed-container-{frame}"), |ui| {
                        render_content(
                            ui,
                            &mut first,
                            &content,
                            theme::Palette::default(),
                            &mut None,
                            300.,
                        )
                    });
                    let content = second.view.content.clone();
                    render_content(
                        ui,
                        &mut second,
                        &content,
                        theme::Palette::default(),
                        &mut None,
                        300.,
                    );
                });
            },
        );
        if frame == 1 {
            assert_ne!(
                first.chart_views["latency"], before,
                "Keyboard zoom lost focus after moving into a section"
            );
        } else {
            assert_eq!(first.chart_views["latency"], before);
        }
        assert_eq!(second.chart_views["latency"], chart::View::default());
        let snapshot: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let plots: Vec<_> = snapshot["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|button| button["name"] == "extension-chart:latency")
            .collect();
        assert_eq!(plots.len(), 2);
        assert_eq!(
            plots[0]["focused"], true,
            "Chart lost focus in frame {frame}"
        );
        assert_eq!(
            plots[1]["focused"], false,
            "Another provider inherited chart focus"
        );
    }
}
#[test]
fn ordered_content_interleaves_native_controls_and_preserves_drafts() {
    let ctx = egui::Context::default();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("composition.json");
    ui_probe::install_at(&ctx, path.clone());
    let mut state = Instance {
        id: "test".into(),
        ..Default::default()
    };
    state.view = serde_json::from_value(serde_json::json!({
        "title":"Service",
        "metrics":[{"key":"uptime","label":"Uptime","value":"99.9%"}],
        "fields":[{"key":"region","label":"Region","value":"EU"}],
        "tables":[{"key":"events","title":"Events","columns":["Event"],"rows":[]}],
        "actions":[{"id":"refresh-data","label":"Refresh","enabled":true}],
        "sections":[{"key":"details","title":"Details","content":[{"kind":"fields","keys":["region"]},{"kind":"table","key":"events"},{"kind":"actions","keys":["refresh-data"]}]}],
        "content":[{"kind":"metrics","keys":["uptime"]},{"kind":"section","key":"details"}]
    })).unwrap();
    state.view.validate_version(3).unwrap();
    state.values.insert("region".into(), "US".into());
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800., 1000.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let content = state.view.content.clone();
                render_content(
                    ui,
                    &mut state,
                    &content,
                    theme::Palette::default(),
                    &mut None,
                    800.,
                );
            });
        },
    );
    assert_eq!(state.values["region"], "US");
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let controls = snapshot["buttons"].as_array().unwrap();
    let y = |key| {
        controls.iter().find(|c| c["name"] == key).unwrap()["rect"][1]
            .as_f64()
            .unwrap()
    };
    assert!(y("extension-metric:test:uptime") < y("extension-field:region"));
    assert!(y("extension-field:region") < y("extension-table:test:0"));
    assert!(y("extension-table:test:0") < y("extension-action:refresh-data"));
}
#[test]
fn metric_preferences_wrap_responsively_and_preserve_equal_heights() {
    let mut view = View {
        metrics: (0..4)
            .map(|index| protocol::Metric {
                key: String::new(),
                label: format!("Metric {index}"),
                value: "8.32 h".into(),
                progress: (index == 1).then_some(0.4),
            })
            .collect(),
        ..Default::default()
    };
    let render = |view: &View, width, large_fonts| {
        let ctx = egui::Context::default();
        if large_fonts {
            ctx.style_mut(|style| style.override_font_id = Some(egui::FontId::proportional(28.)));
        }
        let mut cards = vec![];
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 700.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    cards = render_metrics(ui, "test", view, theme::Palette::default());
                });
            },
        );
        assert_eq!(cards.len(), 4);
        assert!(
            cards
                .iter()
                .all(|r| (r.height() - cards[0].height()).abs() < 0.5),
            "Unequal metric cards at width {width}: {cards:?}"
        );
        assert!(cards.iter().all(|r| r.right() <= width));
        cards
    };
    view.layout = Some(protocol::PanelLayout {
        metric_columns: Some(4),
        metric_density: protocol::MetricDensity::Comfortable,
    });
    let comfortable = render(&view, 1300., false);
    view.layout.as_mut().unwrap().metric_density = protocol::MetricDensity::Compact;
    let compact = render(&view, 1300., false);
    assert!(compact[0].height() < comfortable[0].height());
    assert!(compact.iter().all(|r| r.top() == compact[0].top()));
    view.metrics[0].label =
        "A localized label with enough words to wrap onto several lines in a narrow panel".into();
    view.metrics[2].value = "A long formatted value that also wraps".into();
    let narrow = render(&view, 780., false);
    let _ = render(&view, 780., true);
    assert_eq!(narrow[0].top(), narrow[1].top());
    assert!(narrow[2].top() > narrow[0].top());
    view.layout.as_mut().unwrap().metric_columns = Some(1);
    let single = render(&view, 1300., false);
    assert!(single.windows(2).all(|rows| rows[1].top() > rows[0].top()));
}

#[test]
fn disclosure_state_survives_replies_and_title_changes_without_losing_drafts() {
    let ctx = egui::Context::default();
    ctx.style_mut(|style| style.animation_time = 0.);
    let mut state = Instance {
        id: "test".into(),
        ..Default::default()
    };
    state.view.fields.push(protocol::Field {
        key: "weight".into(),
        label: "Weight".into(),
        value: "70".into(),
        ..Default::default()
    });
    let mut section = protocol::Section {
        key: "details".into(),
        title: "Details".into(),
        collapsible: true,
        default_open: Some(false),
        fields: vec!["weight".into()],
        ..Default::default()
    };
    let mut rect = egui::Rect::NOTHING;
    for frame in 0..6 {
        if frame == 1 {
            section.default_open = Some(true);
        }
        if frame == 4 {
            section.title = "Updated details".into();
            section.default_open = Some(false);
            state.values.insert("weight".into(), "85".into());
        }
        if frame == 5 {
            // A restarted provider gets its declared default again, even
            // when egui retained an expanded state from the previous run.
            state.section_defaults.clear();
        }
        let mut visible = false;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                events: if matches!(frame, 2 | 3) {
                    vec![
                        egui::Event::PointerMoved(rect.center()),
                        egui::Event::PointerButton {
                            pos: rect.center(),
                            button: egui::PointerButton::Primary,
                            pressed: frame == 2,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = ui
                        .push_id(format!("new-container-{frame}"), |ui| {
                            render_section(
                                ui,
                                &mut state,
                                &section,
                                theme::Palette::default(),
                                &mut None,
                            )
                        })
                        .inner
                        .unwrap();
                    rect = response.header_response.rect;
                    visible = response.body_response.is_some();
                });
            },
        );
        assert_eq!(visible, (3..=4).contains(&frame), "frame {frame}");
        if frame >= 4 {
            assert_eq!(state.values["weight"], "85");
        }
    }
}
#[test]
fn section_inputs_follow_the_providers_declared_order() {
    let ctx = egui::Context::default();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fields.json");
    ui_probe::install_at(&ctx, path.clone());
    let mut state = Instance::default();
    for key in ["a", "b"] {
        state.view.fields.push(protocol::Field {
            key: key.into(),
            label: key.into(),
            ..Default::default()
        });
    }
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            render_fields(
                ui,
                &mut state,
                false,
                &mut None,
                Some(&["b".into(), "a".into()]),
            );
        });
    });
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let controls = snapshot["buttons"].as_array().unwrap();
    let y = |key| {
        controls.iter().find(|c| c["name"] == key).unwrap()["rect"][1]
            .as_f64()
            .unwrap()
    };
    assert!(y("extension-field:b") < y("extension-field:a"));
}
#[test]
fn section_fields_stay_out_of_the_toolbar_and_keep_unsent_edits() {
    let ctx = egui::Context::default();
    let mut state = Instance::default();
    state.view.fields.push(protocol::Field {
        key: "weight".into(),
        label: "Research weight".into(),
        value: "70".into(),
        inline: true,
        ..Default::default()
    });
    let keys = vec!["weight".to_owned()];
    state.view.sections.push(protocol::Section {
        title: "Projects".into(),
        fields: keys.clone(),
        ..Default::default()
    });
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut chosen = None;
            render_fields(ui, &mut state, true, &mut chosen, None);
            assert!(!state.values.contains_key("weight"));
            state.values.insert("weight".into(), "85".into());
            render_fields(ui, &mut state, false, &mut chosen, Some(&keys));
            assert_eq!(state.values["weight"], "85");
        });
    });
}
#[test]
fn end_scroll_stays_at_the_last_row_with_large_interface_controls() {
    assert_table_scroll_survives_layout_changes(false);
}
#[test]
fn keyed_tables_keep_scroll_and_focus_when_storage_order_and_title_change() {
    assert_table_scroll_survives_layout_changes(true);
}
fn assert_table_scroll_survives_layout_changes(keyed: bool) {
    let ctx = egui::Context::default();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("table.json");
    ui_probe::install_at(&ctx, path.clone());
    let mut table = protocol::Table {
        key: if keyed {
            "events".into()
        } else {
            String::new()
        },
        title: "Data".into(),
        row_actions: vec![],
        columns: vec!["Column".into()],
        rows: vec![vec!["Value".into()]; 512],
    };
    for frame in 0..5 {
        let index = usize::from(keyed && frame >= 3);
        if keyed && frame >= 3 {
            table.title = "Renamed events".into();
        }
        let _ =
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 600.),
                    )),
                    events: if frame == 1 {
                        vec![egui::Event::Key {
                            key: Key::End,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        }]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().interact_size.y = 40.;
                        if frame == 0 {
                            let (scope, identity) = if keyed {
                                (
                                    egui::Id::new(("extension-table", "test", "events")),
                                    "key:events",
                                )
                            } else {
                                (ui.id(), "legacy:0")
                            };
                            ui.memory_mut(|m| {
                                m.request_focus(scope.with((
                                    "extension-table-focus",
                                    ("test", identity.to_string()),
                                )))
                            });
                        }
                        if keyed && frame >= 3 {
                            ui.push_id("moved-to-another-section", |ui| {
                                render_table(ui, ("test", index), &table, true, &mut None)
                            });
                        } else {
                            render_table(ui, ("test", index), &table, true, &mut None);
                        }
                    });
                },
            );
        if frame >= 2 {
            let snapshot: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let expected = format!(
                "extension-table-position:test:{index}:{}",
                crate::files::digest(b"end")
            );
            assert!(
                snapshot["buttons"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|b| b["name"] == expected),
                "End scroll moved after layout stabilized"
            );
        }
    }
}
#[test]
fn maximum_size_tables_only_lay_out_visible_rows() {
    let ctx = egui::Context::default();
    let table = protocol::Table {
        key: String::new(),
        title: "Large report".into(),
        row_actions: vec![],
        columns: vec!["Column".into(); 16],
        rows: vec![vec!["Value".into(); 16]; 4096],
    };
    let mut rendered = 0;
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800., 600.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                rendered = render_table(ui, ("test.panel", 0), &table, true, &mut None);
            });
        },
    );
    assert!(
        rendered > 0 && rendered < 40,
        "Layout expanded to {rendered} rows"
    );
}
