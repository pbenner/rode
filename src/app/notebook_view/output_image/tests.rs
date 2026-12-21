//! Check actual layout/paint geometry with reduced textures and native input.
use super::*;

#[test]
fn zoom_uses_original_dimensions_and_keeps_controls_inside_narrow_cells() {
    for theme in ["atelier-dark", "atelier-light"] {
        for width in [320., 960.] {
            for scale in [1., 2.] {
                let ctx = egui::Context::default();
                ctx.set_pixels_per_point(scale);
                let palette = theme::Theme::builtins()
                    .into_iter()
                    .find(|t| t.id == theme)
                    .unwrap()
                    .palette;
                theme::install(&ctx, palette);
                // Simulate a high-resolution portrait reduced by the GPU limit.
                let mut image = Image {
                    animation: None,
                    texture: ctx.load_texture(
                        "plot",
                        egui::ColorImage::filled([2, 4], egui::Color32::WHITE),
                        egui::TextureOptions::LINEAR,
                    ),
                    original: egui::vec2(1200., 2400.),
                    _lease: Arc::new(
                        Arc::new(crate::images::Budget::default())
                            .reserve(32)
                            .unwrap(),
                    ),
                };
                let output = Arc::new(json!({"data":{"image/png":"original pixels"}}));
                let mut presentation = Presentation::new(Identity::new(&output, 0));
                let texture_id = image.texture.id();
                let original = image.original;
                let mut frame = |presentation: &mut Presentation, events| {
                    let mut bounds = egui::Rect::NOTHING;
                    let mut next = egui::Rect::NOTHING;
                    let painted = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 700.),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                bounds = ui.available_rect_before_wrap();
                                egui::ScrollArea::vertical().show(ui, |ui| {
                                    presentation.show(
                                        ui,
                                        Content::Ready(&mut image),
                                        1,
                                        1,
                                        0,
                                        false,
                                    );
                                    next = ui.label("Next cell").rect;
                                });
                            });
                        },
                    );
                    (painted, bounds, next)
                };
                frame(&mut presentation, vec![]);
                let (painted, _, _) = frame(&mut presentation, vec![]);
                let point = painted
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "100%" => {
                            Some(text.pos + text.galley.size() / 2.)
                        }
                        _ => None,
                    })
                    .unwrap();
                for pressed in [true, false] {
                    frame(
                        &mut presentation,
                        vec![
                            egui::Event::PointerMoved(point),
                            egui::Event::PointerButton {
                                pos: point,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    );
                }
                assert!(presentation.scale == Scale::Zoom(1.));
                let (actual, bounds, next) = frame(&mut presentation, vec![]);
                let (rect, clip) = actual
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect
                                .brush
                                .as_ref()
                                .is_some_and(|brush| brush.fill_texture_id == texture_id) =>
                        {
                            Some((rect.rect, shape.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(
                    rect.size(),
                    original,
                    "Actual size used reduced texture dimensions"
                );
                assert!(
                    next.top() >= rect.bottom(),
                    "The image overlapped the next cell"
                );
                assert!(
                    clip.right() <= bounds.right() + 1.,
                    "Image escaped the notebook width"
                );
                for (control, _) in layout::tests::button_frames(&actual, "100%") {
                    assert!(
                        rect.top() - control.bottom() >= 8.,
                        "Image crowds the zoom controls at {theme}/{width}/{scale}: {control:?}, image {rect:?}"
                    );
                }
                for shape in actual.shapes {
                    if let egui::Shape::Text(text) = shape.shape
                        && ["Fit", "Fit width", "100%", "Save image as…", "−", "+"]
                            .contains(&text.galley.text())
                    {
                        let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                        assert!(
                            bounds.contains_rect(rect),
                            "Clipped control at {theme}/{width}/{scale}: {rect:?}"
                        );
                    }
                }
                // Typing must not shrink the plot and move its own input before
                // all digits arrive. Dragging remains an immediate resize.
                let (editing, _, _) = frame(&mut presentation, vec![]);
                let percent = editing
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "100%" => {
                            Some(text.pos + text.galley.size() / 2.)
                        }
                        _ => None,
                    })
                    .next_back()
                    .unwrap();
                for pressed in [true, false] {
                    frame(
                        &mut presentation,
                        vec![
                            egui::Event::PointerMoved(percent),
                            egui::Event::PointerButton {
                                pos: percent,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    );
                }
                frame(
                    &mut presentation,
                    vec![
                        egui::Event::Key {
                            key: Key::A,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
                        },
                        egui::Event::Text("150".into()),
                    ],
                );
                assert!(
                    presentation.scale == Scale::Zoom(1.),
                    "Typing changed layout before confirmation"
                );
                frame(
                    &mut presentation,
                    vec![egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                assert!(presentation.scale == Scale::Zoom(1.5));
                // Width mode follows the column and is not capped at 600 points high.
                presentation.scale = Scale::Width;
                frame(&mut presentation, vec![]);
                let (fitted, _, _) = frame(&mut presentation, vec![]);
                let size = fitted
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect
                                .brush
                                .as_ref()
                                .is_some_and(|brush| brush.fill_texture_id == texture_id) =>
                        {
                            Some(rect.rect.size())
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!((size.y / size.x - 2.).abs() < 0.001);
                if width > 600. {
                    assert!(size.y > 600.);
                }
            }
        }
    }
}

#[test]
fn presentations_follow_output_identity_without_retaining_mime_payloads() {
    let output = Arc::new(json!({"data":{"image/png":"plot"}}));
    let mut first = Presentation::new(Identity::new(&output, 0));
    first.zoom(2.);
    let second = Presentation::new(Identity::new(&output, 0));
    assert_eq!(
        Arc::strong_count(&output),
        1,
        "Presentation must not retain MIME payloads"
    );
    assert!(first.matches(&output.clone()));
    assert!(first.scale == Scale::Zoom(2.));
    assert!(
        second.scale == Scale::Fit,
        "Each output has independent sizing"
    );
    let replacement = Arc::new((*output).clone());
    assert!(
        !first.matches(&replacement),
        "A new output at the same index must reset presentation"
    );
    drop(output);
    assert!(first.identity.output.upgrade().is_none());
}
