use super::*;

fn frame(
    view: &mut View,
    ctx: &egui::Context,
    images: &Arc<markdown::Images>,
    output: &Arc<Value>,
    jobs: &mut Vec<PictureJob>,
) -> (egui::FullOutput, f32) {
    let mut height = 0.;
    view.begin();
    let painted = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            height = ui
                .scope(|ui| {
                    view.show(
                        ui,
                        output,
                        output,
                        &Context {
                            path: "/project/notebook.ipynb",
                            images,
                            font_size: 16.,
                            palette: Default::default(),
                        },
                        jobs,
                    )
                })
                .response
                .rect
                .height();
        });
    });
    view.end();
    (painted, height)
}

#[test]
fn markdown_mime_is_rendered_instead_of_its_python_object_description() {
    let ctx = egui::Context::default();
    let images = Arc::new(markdown::Images::default());
    let mut view = View::default();
    let output = Arc::new(json!({"output_type":"display_data", "data":{
        "text/plain":"<IPython.core.display.Markdown object>",
        "text/markdown":["## A heading\n\n", "A **bold** note."]
    }}));
    let mut jobs = vec![];
    frame(&mut view, &ctx, &images, &output, &mut jobs);
    let (result, _) = frame(&mut view, &ctx, &images, &output, &mut jobs);
    let texts = result
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        texts.iter().any(|text| text.contains("A heading")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text.contains("bold")), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text.contains("IPython.core")
            || text.contains("**")
            || text.contains("##")),
        "{texts:?}"
    );
}

#[test]
fn changed_rich_outputs_cancel_assets_without_reloading_unchanged_sources() {
    let ctx = egui::Context::default();
    let images = Arc::new(markdown::Images::default());
    let mut view = View::default();
    let mut output = Arc::new(
        json!({"output_type":"display_data", "data":{"text/markdown":"![Plot](first.png)"}}),
    );
    let mut jobs = vec![];
    frame(&mut view, &ctx, &images, &output, &mut jobs);
    assert_eq!(jobs.len(), 1);
    let Target::RichText { token: first, .. } = jobs[0].target else {
        panic!()
    };
    Arc::make_mut(&mut output)["data"]["text/plain"] = json!("An unrelated trait changed");
    frame(&mut view, &ctx, &images, &output, &mut jobs);
    assert_eq!(jobs.len(), 1, "Unchanged Markdown must keep its assets");
    Arc::make_mut(&mut output)["data"]["text/markdown"] = json!("![Plot](second.png)");
    frame(&mut view, &ctx, &images, &output, &mut jobs);
    assert_eq!(jobs.len(), 2);
    assert!(jobs[0].cancel.load(Ordering::Acquire));
    assert!(
        view.preview(first).is_none(),
        "A stale image must not reach newer output"
    );
    view.begin();
    view.end();
    assert!(jobs[1].cancel.load(Ordering::Acquire));
    assert!(view.entries.values().all(|entry| entry.preview.is_none()));
    drop(output);
    view.begin();
    view.end();
    assert!(view.entries.is_empty());
}

#[test]
fn offscreen_markdown_images_keep_geometry_without_retaining_their_textures() {
    let ctx = egui::Context::default();
    let images = Arc::new(markdown::Images::default());
    ctx.add_texture_loader(images.clone());
    let budget = Arc::new(crate::images::Budget::default());
    let mut view = View::default();
    let output = Arc::new(
        json!({"output_type":"display_data", "data":{"text/markdown":"![Plot](plot.png)"}}),
    );
    let mut jobs = vec![];
    frame(&mut view, &ctx, &images, &output, &mut jobs);
    let Target::RichText { token, ref uri } = jobs[0].target else {
        panic!()
    };
    view.preview(token).unwrap().complete(
        uri.clone(),
        Ok(crate::images::Decoded {
            animation: None,
            pixels: Arc::new(egui::ColorImage::filled([200, 200], egui::Color32::WHITE)),
            original: [200, 200],
            format: "PNG".into(),
            encoded_bytes: 16,
            lease: Arc::new(budget.reserve(160_000).unwrap()),
        }),
        &ctx,
    );
    let (_, ready_height) = frame(&mut view, &ctx, &images, &output, &mut jobs);
    assert!(ready_height >= 200.);
    view.begin();
    view.end();
    assert!(view.preview(token).is_none());
    assert_eq!(
        budget.used(),
        0,
        "Offscreen output must release decoded pixels"
    );
    let (_, pending_height) = frame(&mut view, &ctx, &images, &output, &mut jobs);
    assert!(
        (ready_height - pending_height).abs() < 1.,
        "Reloading a Markdown image collapsed its layout: {ready_height} -> {pending_height}"
    );
}

#[test]
fn plain_streams_and_tracebacks_keep_their_text_and_escape_handling() {
    assert_eq!(
        text(&json!({"output_type":"stream", "text":["\u{1b}[31mred", "\u{1b}[0m\n"]})),
        "red\n"
    );
    assert_eq!(
        text(&json!({"output_type":"error", "traceback":["first", "last"]})),
        "first\nlast\n"
    );
    let stream = json!({"output_type":"stream", "text":"actual stdout", "data":{"text/markdown":"not a display"}});
    assert!(markdown_source(&stream).is_none());
}
