//! Browser input belongs to the canvas hit target. Native overlays keep their
//! clicks, and the canvas retains Tab/arrows while a form or page has focus.
use super::*;

impl View {
    pub(super) fn input(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        rect: egui::Rect,
    ) {
        // Layout can be rebuilt in the same native frame. Browser input is a
        // side effect, so it must not replay with the presentation pass.
        let frame = (ctx.viewport_id(), ctx.cumulative_frame_nr());
        if self.input_frame == Some(frame) {
            return;
        }
        self.input_frame = Some(frame);
        if response.has_focus() {
            ctx.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
        }
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                egui::Event::PointerMoved(pos) if response.hovered() || self.buttons != 0 => {
                    self.pointer = egui::Pos2::ZERO + (pos - rect.min) / self.zoom;
                    let button = if self.buttons & 1 != 0 {
                        "left"
                    } else if self.buttons & 4 != 0 {
                        "middle"
                    } else {
                        "none"
                    };
                    self.mouse("mouseMoved", button, 0, ctx.input(|i| i.modifiers));
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if pressed
                    && rect.contains(pos)
                    && (response.is_pointer_button_down_on()
                        || response.clicked_by(button)
                        || response.drag_started_by(button))
                    || !pressed && self.buttons != 0 =>
                {
                    let (button, mask) = match button {
                        egui::PointerButton::Primary => ("left", 1),
                        egui::PointerButton::Middle => ("middle", 4),
                        _ => continue, // Native context menus own right clicks.
                    };
                    self.pointer = egui::Pos2::ZERO + (pos - rect.min) / self.zoom;
                    if pressed {
                        self.buttons |= mask;
                        response.request_focus();
                    } else {
                        self.buttons &= !mask;
                    }
                    self.mouse(
                        if pressed {
                            "mousePressed"
                        } else {
                            "mouseReleased"
                        },
                        button,
                        if response.double_clicked() { 2 } else { 1 },
                        modifiers,
                    );
                }
                egui::Event::WindowFocused(false) => self.release_pointer(),
                egui::Event::Copy if response.has_focus() => {
                    self.enqueue("rode.selection", json!({}))
                }
                egui::Event::Text(text) | egui::Event::Paste(text) if response.has_focus() => {
                    self.enqueue("Input.insertText", json!({"text":text}));
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if response.has_focus() => {
                    if let Some((name, code)) = web_key(key) {
                        let text = if pressed
                            && key == Key::Enter
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && !modifiers.mac_cmd
                        {
                            "\r"
                        } else {
                            ""
                        };
                        self.enqueue("Input.dispatchKeyEvent", json!({"type":if pressed{"keyDown"}else{"keyUp"},"key":name,"windowsVirtualKeyCode":code,"modifiers":modifiers_bits(modifiers),"text":text}));
                    }
                }
                _ => {}
            }
        }
        if response.hovered() {
            // egui normalizes line/page wheel units, trackpad precision and
            // Shift-wheel axes. Forward its point deltas once, including the
            // following smoothing frames, instead of treating raw lines as pixels.
            let (delta, zoom, modifiers, pos) = ctx.input_mut(|input| {
                input.raw_scroll_delta = egui::Vec2::ZERO;
                (
                    std::mem::take(&mut input.smooth_scroll_delta),
                    input.zoom_delta(),
                    input.modifiers,
                    input.pointer.hover_pos(),
                )
            });
            if zoom != 1. {
                self.zoom = (self.zoom * zoom).clamp(0.25, 4.);
                ctx.request_repaint();
            }
            if delta != egui::Vec2::ZERO
                && let Some(pos) = pos
            {
                self.enqueue("Input.dispatchMouseEvent",json!({"type":"mouseWheel","x":(pos.x-rect.left())/self.zoom,"y":(pos.y-rect.top())/self.zoom,"deltaX":-delta.x/self.zoom,"deltaY":-delta.y/self.zoom,"modifiers":modifiers_bits(modifiers)}));
            }
        }
        let hover = ctx
            .input(|input| input.pointer.hover_pos())
            .filter(|_| response.hovered())
            .map(|pos| egui::Pos2::ZERO + (pos - rect.min) / self.zoom);
        if let Some(renderer) = &self.renderer {
            renderer.hover(hover);
        }
    }

    fn mouse(&mut self, kind: &str, button: &str, clicks: u8, modifiers: egui::Modifiers) {
        self.enqueue("Input.dispatchMouseEvent", json!({"type":kind,"x":self.pointer.x,"y":self.pointer.y,"buttons":self.buttons,"button":button,"clickCount":clicks,"modifiers":modifiers_bits(modifiers)}));
    }

    pub(super) fn release_pointer(&mut self) {
        for (button, mask) in [("left", 1), ("middle", 4)] {
            if self.buttons & mask != 0 {
                self.buttons &= !mask;
                self.mouse("mouseReleased", button, 1, egui::Modifiers::NONE);
            }
        }
    }
}

fn modifiers_bits(modifiers: egui::Modifiers) -> u8 {
    u8::from(modifiers.alt)
        + 2 * u8::from(modifiers.ctrl)
        + 4 * u8::from(modifiers.mac_cmd)
        + 8 * u8::from(modifiers.shift)
}

fn web_key(key: Key) -> Option<(&'static str, u16)> {
    Some(match key {
        Key::A => ("a", 65),
        Key::Space => (" ", 32),
        Key::ArrowDown => ("ArrowDown", 40),
        Key::ArrowUp => ("ArrowUp", 38),
        Key::ArrowLeft => ("ArrowLeft", 37),
        Key::ArrowRight => ("ArrowRight", 39),
        Key::Home => ("Home", 36),
        Key::End => ("End", 35),
        Key::PageDown => ("PageDown", 34),
        Key::PageUp => ("PageUp", 33),
        Key::Enter => ("Enter", 13),
        Key::Tab => ("Tab", 9),
        Key::Backspace => ("Backspace", 8),
        Key::Delete => ("Delete", 46),
        Key::Escape => ("Escape", 27),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(
        unit: egui::MouseWheelUnit,
        delta: egui::Vec2,
        modifiers: egui::Modifiers,
        zoom: f32,
        point: egui::Pos2,
    ) -> View {
        let ctx = egui::Context::default();
        ctx.options_mut(|options| {
            options.input_options.line_scroll_speed = 40.;
            options.input_options.scroll_zoom_speed = 1. / 200.;
        });
        let mut view = View {
            zoom,
            ..Default::default()
        };
        // Advance synthetic frames rather than sleeping: line-wheel smoothing
        // must continue after the single native event, while trackpad deltas
        // retain their fractional point precision.
        for frame in 0..60 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640., 480.),
                    )),
                    time: Some(frame as f64 / 60.),
                    modifiers,
                    events: if frame == 0 {
                        vec![egui::Event::PointerMoved(point)]
                    } else if frame == 1 {
                        vec![egui::Event::MouseWheel {
                            unit,
                            delta,
                            modifiers,
                        }]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let rect = ui.available_rect_before_wrap();
                        let response = ui.allocate_rect(rect, Sense::click_and_drag());
                        view.input(ctx, &response, rect);
                    });
                    if frame == 2 && ctx.current_pass_index() == 0 {
                        ctx.request_discard("HTML scroll layout retry");
                    }
                },
            );
        }
        view
    }

    fn total_wheel(view: &View) -> egui::Vec2 {
        view.pending
            .iter()
            .filter(|(_, params)| params["type"] == "mouseWheel")
            .map(|(_, params)| {
                egui::vec2(
                    params["deltaX"].as_f64().unwrap() as f32,
                    params["deltaY"].as_f64().unwrap() as f32,
                )
            })
            .fold(egui::Vec2::ZERO, |sum, delta| sum + delta)
    }

    #[test]
    fn rebuilding_a_layout_does_not_repeat_a_browser_click() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let point = egui::pos2(100., 100.);
        for frame in 0..2 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640., 480.),
                    )),
                    time: Some(frame as f64 / 60.),
                    events: if frame == 0 {
                        vec![egui::Event::PointerMoved(point)]
                    } else {
                        [true, false]
                            .into_iter()
                            .map(|pressed| egui::Event::PointerButton {
                                pos: point,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            })
                            .collect()
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let rect = ui.available_rect_before_wrap();
                        let response = ui.allocate_rect(rect, Sense::click_and_drag());
                        view.input(ctx, &response, rect);
                        view.input(ctx, &response, rect);
                    });
                },
            );
        }
        assert_eq!(
            view.pending
                .iter()
                .filter(|(_, p)| p["type"] == "mousePressed")
                .count(),
            1
        );
        assert_eq!(
            view.pending
                .iter()
                .filter(|(_, p)| p["type"] == "mouseReleased")
                .count(),
            1
        );
    }

    #[test]
    fn find_activation_does_not_replay_enter_into_the_page() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640., 480.),
                )),
                events: [true, false]
                    .into_iter()
                    .map(|pressed| egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .collect(),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    view.find(ctx, false);
                    view.canvas(ui, 1, false, false);
                });
            },
        );
        assert!(
            !view
                .pending
                .iter()
                .any(|(method, params)| method == "Input.dispatchKeyEvent"
                    && params["type"] == "keyDown")
        );
        assert!(!view.focus_preview);
    }

    #[test]
    fn selection_drags_keep_the_pressed_button_and_modifiers_outside_the_canvas() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let start = egui::pos2(100., 100.);
        let outside = egui::pos2(700., 500.);
        for frame in 0..4 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640., 480.),
                    )),
                    time: Some(frame as f64 / 60.),
                    modifiers: egui::Modifiers::SHIFT,
                    events: match frame {
                        0 => vec![egui::Event::PointerMoved(start)],
                        1 | 3 => vec![egui::Event::PointerButton {
                            pos: if frame == 1 { start } else { outside },
                            button: egui::PointerButton::Primary,
                            pressed: frame == 1,
                            modifiers: egui::Modifiers::SHIFT,
                        }],
                        _ => vec![egui::Event::PointerMoved(outside)],
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let rect = ui.available_rect_before_wrap();
                        let response = ui.allocate_rect(rect, Sense::click_and_drag());
                        view.input(ctx, &response, rect);
                    });
                },
            );
        }
        let drag = view
            .pending
            .iter()
            .find(|(_, p)| p["type"] == "mouseMoved" && p["buttons"] == 1)
            .unwrap();
        assert_eq!(drag.1["button"], "left");
        assert_eq!(drag.1["modifiers"], 8);
        assert!(drag.1["x"].as_f64().unwrap() > 640.);
        assert_eq!(view.pending.back().unwrap().1["type"], "mouseReleased");
        assert_eq!(view.buttons, 0);
    }

    #[test]
    fn wheel_and_trackpad_input_use_points_and_the_current_page_zoom() {
        let point = egui::pos2(100., 100.);
        let line = wheel(
            egui::MouseWheelUnit::Line,
            egui::vec2(0., -1.),
            egui::Modifiers::NONE,
            1.,
            point,
        );
        assert!((total_wheel(&line).y - 40.).abs() < 0.01);
        assert!(
            line.pending
                .iter()
                .filter(|(_, p)| p["type"] == "mouseWheel")
                .count()
                > 1
        );
        let trackpad = wheel(
            egui::MouseWheelUnit::Point,
            egui::vec2(1.25, -2.5),
            egui::Modifiers::NONE,
            1.,
            point,
        );
        assert_eq!(total_wheel(&trackpad), egui::vec2(-1.25, 2.5));
        let zoomed = wheel(
            egui::MouseWheelUnit::Line,
            egui::vec2(0., -1.),
            egui::Modifiers::NONE,
            2.,
            point,
        );
        assert!((total_wheel(&zoomed).y - 20.).abs() < 0.01);
        let page = wheel(
            egui::MouseWheelUnit::Page,
            egui::vec2(0., -1.),
            egui::Modifiers::NONE,
            1.,
            point,
        );
        assert!((total_wheel(&page).y - 480.).abs() < 0.01);
    }

    #[test]
    fn shift_scroll_zoom_and_input_outside_the_canvas_keep_their_own_routes() {
        let point = egui::pos2(100., 100.);
        let sideways = wheel(
            egui::MouseWheelUnit::Line,
            egui::vec2(0., -1.),
            egui::Modifiers::SHIFT,
            1.,
            point,
        );
        assert!((total_wheel(&sideways).x - 40.).abs() < 0.01);
        assert_eq!(total_wheel(&sideways).y, 0.);
        let zoom = wheel(
            egui::MouseWheelUnit::Line,
            egui::vec2(0., 1.),
            egui::Modifiers::CTRL,
            1.,
            point,
        );
        assert!(zoom.zoom > 1.1);
        assert_eq!(total_wheel(&zoom), egui::Vec2::ZERO);
        let outside = wheel(
            egui::MouseWheelUnit::Line,
            egui::vec2(0., -1.),
            egui::Modifiers::NONE,
            1.,
            egui::pos2(2., 2.),
        );
        assert_eq!(total_wheel(&outside), egui::Vec2::ZERO);
        assert_eq!(outside.zoom, 1.);
    }

    #[test]
    fn losing_native_focus_releases_only_this_canvas_captured_buttons() {
        let mut view = View {
            buttons: 5,
            pointer: egui::pos2(12., 34.),
            ..Default::default()
        };
        view.release_pointer();
        assert_eq!(view.buttons, 0);
        assert_eq!(view.pending.len(), 2);
        let first = &view.pending[0].1;
        let last = &view.pending[1].1;
        assert_eq!(first["type"], "mouseReleased");
        assert_eq!(first["button"], "left");
        assert_eq!(first["buttons"], 4);
        assert_eq!(last["button"], "middle");
        assert_eq!(last["buttons"], 0);
        assert_eq!(last["x"], 12.);
        view.release_pointer();
        assert_eq!(view.pending.len(), 2);
    }
}
