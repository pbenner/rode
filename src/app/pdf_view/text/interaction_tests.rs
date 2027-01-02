use super::*;

struct Reader {
    state: State,
    ctx: egui::Context,
    time: f64,
    enabled: bool,
}
impl Reader {
    fn new(link: bool) -> Self {
        let value = "alpha, βeta!\nsecond line";
        let mut x = 40.;
        let mut y = 40.;
        let cells = value
            .char_indices()
            .filter_map(|(start, ch)| {
                if ch == '\n' {
                    x = 40.;
                    y += 40.;
                    return None;
                }
                let rect = [
                    (x - 20.) / 280.,
                    (y - 20.) / 180.,
                    (x - 10.) / 280.,
                    y / 180.,
                ];
                x += 10.;
                Some(pdf::TextCell {
                    range: [start, start + ch.len_utf8()],
                    rect,
                    direction: [1., 0.],
                })
            })
            .collect();
        let mut reader = Self {
            state: State {
                worker: Some(worker::Worker::fixture(worker::Snapshot {
                    pages: [(
                        1,
                        Arc::new(pdf::PageText {
                            text: value.into(),
                            cells,
                            links: if link {
                                vec![pdf::PageLink {
                                    rect: [20. / 280., 20. / 180., 70. / 280., 40. / 180.],
                                    target: pdf::LinkTarget::Page(2),
                                }]
                            } else {
                                vec![]
                            },
                        }),
                    )]
                    .into(),
                    ..Default::default()
                })),
                ..Default::default()
            },
            ctx: egui::Context::default(),
            time: 0.,
            enabled: true,
        };
        reader.frame(vec![], 0.01);
        reader
    }
    fn frame(&mut self, events: Vec<egui::Event>, dt: f64) -> Option<egui::Vec2> {
        self.time += dt;
        let mut edge = None;
        let _ = self.ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 220.),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if !self.enabled {
                        ui.disable();
                    }
                    edge = self.state.begin_frame(ui);
                    let rect =
                        egui::Rect::from_min_max(egui::pos2(20., 20.), egui::pos2(300., 200.));
                    let response = ui.allocate_rect(rect, Sense::click_and_drag());
                    self.state.paint(ui, 1, rect, &response, pdf::Format::Pdf);
                });
            },
        );
        self.state.end_frame(&self.ctx);
        edge
    }
    fn click(&mut self, point: egui::Pos2) {
        self.frame(
            vec![egui::Event::PointerMoved(point), button(point, true)],
            0.02,
        );
        self.frame(vec![button(point, false)], 0.02);
    }
}
fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn double_and_triple_click_select_the_clicked_word_and_line() {
    let mut reader = Reader::new(false);
    // The right half of the last letter resolves to the word's end caret.
    // Selection must still use that letter, rather than the following comma.
    let point = egui::pos2(88., 50.);
    reader.click(point);
    reader.click(point);
    assert_eq!(reader.state.selected_text().as_deref(), Some("alpha"));
    reader.click(point);
    assert_eq!(
        reader.state.selected_text().as_deref(),
        Some("alpha, βeta!\n")
    );
    reader.click(egui::pos2(60., 90.));
    assert_eq!(
        reader.state.selected_text(),
        None,
        "Clicking another line starts a new gesture"
    );
}

#[test]
fn batched_double_clicks_do_not_depend_on_the_previous_canvas_frame() {
    let mut reader = Reader::new(false);
    let point = egui::pos2(88., 50.);
    reader.frame(
        vec![
            egui::Event::PointerMoved(point),
            button(point, true),
            button(point, false),
            button(point, true),
            button(point, false),
        ],
        0.02,
    );
    assert_eq!(reader.state.selected_text().as_deref(), Some("alpha"));
}

#[test]
fn linked_text_can_be_selected_without_following_its_page_destination() {
    let mut reader = Reader::new(true);
    let point = egui::pos2(88., 50.);
    reader.click(point);
    assert!(reader.state.pending_link.is_some());
    assert_eq!(reader.state.jump, None);
    reader.click(point);
    assert_eq!(reader.state.selected_text().as_deref(), Some("alpha"));
    reader.frame(vec![], 1.);
    assert_eq!(reader.state.jump, None);
    reader.click(point);
    reader.frame(vec![], 0.4);
    assert_eq!(
        reader.state.jump,
        Some(2),
        "A single link click must still navigate"
    );
}

#[test]
fn a_selection_shorter_than_the_click_threshold_does_not_follow_links() {
    let mut reader = Reader::new(true);
    let start = egui::pos2(84., 50.);
    let end = egui::pos2(88., 50.);
    reader.frame(
        vec![egui::Event::PointerMoved(start), button(start, true)],
        0.02,
    );
    reader.frame(vec![egui::Event::PointerMoved(end)], 0.02);
    reader.frame(vec![button(end, false)], 0.02);
    assert_eq!(reader.state.selected_text().as_deref(), Some("a"));
    reader.frame(vec![], 1.);
    assert_eq!(reader.state.jump, None);
    assert!(reader.state.pending_link.is_none());
}

#[test]
fn a_small_pointer_jitter_does_not_break_double_click_word_selection() {
    let mut reader = Reader::new(false);
    let start = egui::pos2(84., 50.);
    let end = egui::pos2(88., 50.);
    reader.frame(
        vec![egui::Event::PointerMoved(start), button(start, true)],
        0.02,
    );
    reader.frame(
        vec![egui::Event::PointerMoved(end), button(end, false)],
        0.02,
    );
    reader.click(end);
    assert_eq!(reader.state.selected_text().as_deref(), Some("alpha"));
}

#[test]
fn hidden_or_disabled_readers_cancel_pending_link_navigation() {
    for hidden in [false, true] {
        let mut reader = Reader::new(true);
        reader.click(egui::pos2(88., 50.));
        assert!(reader.state.pending_link.is_some());
        if hidden {
            for _ in 0..2 {
                let _ = reader.ctx.run(Default::default(), |_| {});
            }
        } else {
            reader.enabled = false;
        }
        reader.frame(vec![], 0.4);
        assert_eq!(reader.state.jump, None);
        assert!(reader.state.pending_link.is_none());
    }
}

#[test]
fn selection_presses_and_inside_margin_drags_do_not_turn_pages() {
    let mut reader = Reader::new(false);
    let point = egui::pos2(50., 24.);
    reader.frame(
        vec![egui::Event::PointerMoved(point), button(point, true)],
        0.02,
    );
    for _ in 0..90 {
        assert_eq!(
            reader.frame(vec![], 1. / 60.),
            Some(egui::Vec2::ZERO),
            "A stationary press must not auto-scroll"
        );
    }
    let inside = egui::pos2(150., 205.);
    assert_eq!(
        reader.frame(vec![egui::Event::PointerMoved(inside)], 0.02),
        Some(egui::Vec2::ZERO),
        "Scrolling within a page must not become a slide turn"
    );
    let outside = egui::pos2(150., 230.);
    assert!(
        reader
            .frame(vec![egui::Event::PointerMoved(outside)], 0.02)
            .unwrap()
            .y
            < 0.,
        "Dragging beyond the viewport can extend a selection to another page"
    );
    reader.frame(vec![button(outside, false)], 0.02);
    assert!(!reader.state.dragging);
}

#[test]
fn wheel_input_can_extend_a_selection_without_moving_the_pointer() {
    let mut reader = Reader::new(false);
    let point = egui::pos2(50., 50.);
    reader.frame(
        vec![egui::Event::PointerMoved(point), button(point, true)],
        0.02,
    );
    let edge = reader
        .frame(
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -50.),
                modifiers: egui::Modifiers::NONE,
            }],
            0.02,
        )
        .unwrap();
    assert!(edge.y < 0.);
    assert!(reader.state.dragging);
}
