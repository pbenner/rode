//! Palette/syntax parsing, cached layouts, independent preferences and concurrent theme edits.

use eframe::egui::{self, Color32};
use rode::theme::{Artwork, Chrome, IconStyle, Palette, Theme, Themes, parse_color};
use std::fs;

fn contrast(a: Color32, b: Color32) -> f64 {
    let luminance = |c: Color32| {
        let linear = |v: u8| {
            let s = f64::from(v) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn color_for(layout: &egui::text::LayoutJob, token: &str) -> Color32 {
    let index = layout.text.find(token).unwrap() + token.len() / 2;
    layout
        .sections
        .iter()
        .find(|section| section.byte_range.contains(&index))
        .unwrap()
        .format
        .color
}

#[test]
fn artwork_and_icons_inherit_independently_and_can_be_disabled() {
    for (base, artwork) in [
        ("sumie-light", Artwork::SumiE),
        ("sumie-dark", Artwork::SumiE),
        ("samurai", Artwork::Samurai),
    ] {
        let builtin = Theme::builtin(base).unwrap();
        assert_eq!(builtin.palette.artwork, artwork);
        assert_eq!(builtin.palette.icons, IconStyle::SumiE);
        assert_eq!(builtin.palette.chrome, Chrome::Plain);
        let inherited = Theme::from_json(
            "custom:ink",
            &format!(r#"{{"name":"Ink","base":"{base}"}}"#),
        )
        .unwrap();
        assert_eq!(inherited.palette, builtin.palette);
        let unillustrated = Theme::from_json(
            "custom:unillustrated",
            &format!(r#"{{"name":"Unillustrated","base":"{base}","artwork":"none"}}"#),
        )
        .unwrap();
        assert_eq!(
            unillustrated.palette,
            Palette {
                artwork: Artwork::None,
                ..builtin.palette
            }
        );
        let outline = Theme::from_json(
            "custom:outline",
            &format!(r#"{{"name":"Outline","base":"{base}","icons":"outline"}}"#),
        )
        .unwrap();
        assert_eq!(
            outline.palette,
            Palette {
                icons: IconStyle::Outline,
                ..builtin.palette
            }
        );
    }
    assert_eq!(Palette::default().artwork, Artwork::None);
    assert_eq!(Palette::default().icons, IconStyle::Outline);
    assert!(
        Theme::from_json(
            "custom:invalid",
            r#"{"name":"Invalid","artwork":"external.png"}"#
        )
        .is_err()
    );
    assert!(
        Theme::from_json(
            "custom:invalid",
            r#"{"name":"Invalid","icons":"external.svg"}"#
        )
        .is_err()
    );
}

#[test]
fn neon_heading_face_inherits_and_switching_restores_body_and_code_fonts() {
    use rode::theme::HeadingFont;
    let neon = Theme::builtin("synthwave84-neon").unwrap();
    let inherited = Theme::from_json(
        "custom:neon",
        r#"{"name":"Inherited","base":"synthwave84-neon"}"#,
    )
    .unwrap();
    assert_eq!(inherited.palette, neon.palette);
    let plain = Theme::from_json(
        "custom:plain",
        r#"{"name":"Plain face","base":"synthwave84-neon","ui":{"heading_font":"interface"}}"#,
    )
    .unwrap();
    assert_eq!(
        plain.palette.ui.unwrap().heading_font,
        HeadingFont::Interface
    );
    assert!(
        Theme::from_json(
            "custom:bad",
            r#"{"name":"Invalid","ui":{"heading_font":"external.ttf"}}"#
        )
        .is_err()
    );
    let ctx = egui::Context::default();
    let ordinary = Theme::builtin("synthwave84").unwrap();
    rode::theme::install(&ctx, ordinary.palette);
    let baseline = ctx.style().text_styles.clone();
    for scale in [1., 2.] {
        ctx.set_pixels_per_point(scale);
        rode::theme::install(&ctx, neon.palette);
        let style = ctx.style();
        assert_eq!(
            style.text_styles[&egui::TextStyle::Heading].family,
            HeadingFont::Display.family()
        );
        for role in [
            egui::TextStyle::Body,
            egui::TextStyle::Button,
            egui::TextStyle::Monospace,
        ] {
            assert_eq!(style.text_styles[&role], baseline[&role]);
        }
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts_mut(|fonts| {
                let id = style.text_styles[&egui::TextStyle::Heading].clone();
                for c in "Project settings · 日本語 →".chars() {
                    // Non-Latin text must keep the same fallback coverage as
                    // the standard interface, even when Oxanium lacks a glyph.
                    assert_eq!(
                        fonts.has_glyph(&id, c),
                        fonts.has_glyph(&egui::FontId::proportional(id.size), c)
                    );
                }
                let galley =
                    fonts.layout_no_wrap("Project settings".into(), id, neon.palette.heading);
                assert!(galley.size().x > 0. && galley.size().y > 0.);
            });
        });
        rode::theme::install(&ctx, ordinary.palette);
        assert_eq!(ctx.style().text_styles, baseline);
    }
}

#[test]
fn monospace_interface_fonts_inherit_and_reset_without_changing_code_fonts() {
    let blood = Theme::builtin("blood").unwrap();
    let derived = Theme::from_json(
        "custom:blood",
        r#"{"name":"Compact Blood","base":"blood","ui":{"control_radius":0}}"#,
    )
    .unwrap();
    let proportional = Theme::from_json(
        "custom:proportional",
        r#"{"name":"Proportional Blood","base":"blood","ui":{"body_font":"interface","heading_font":"interface"}}"#,
    )
    .unwrap();
    assert!(
        Theme::from_json(
            "custom:bad",
            r#"{"name":"Invalid","ui":{"body_font":"external.ttf"}}"#,
        )
        .is_err()
    );
    let ctx = egui::Context::default();
    let ordinary = Theme::phosphor();
    rode::theme::install(&ctx, ordinary.palette);
    let baseline = ctx.style().text_styles.clone();
    for theme in [&blood, &derived, &proportional, &blood] {
        rode::theme::install(&ctx, theme.palette);
        let style = ctx.style();
        for role in [
            egui::TextStyle::Body,
            egui::TextStyle::Button,
            egui::TextStyle::Small,
            egui::TextStyle::Heading,
        ] {
            assert_eq!(
                style.text_styles[&role].family,
                if theme.id == proportional.id {
                    egui::FontFamily::Proportional
                } else {
                    egui::FontFamily::Monospace
                }
            );
        }
        assert_eq!(
            style.text_styles[&egui::TextStyle::Monospace],
            baseline[&egui::TextStyle::Monospace],
            "Interface typography must not change source or terminal text settings"
        );
    }
    rode::theme::install(&ctx, ordinary.palette);
    assert_eq!(ctx.style().text_styles, baseline);
}

#[test]
fn switching_recolors_cached_source_and_restores_original() {
    let directory = tempfile::tempdir().unwrap();
    let (mut themes, warnings) = Themes::load(directory.path(), "phosphor");
    assert!(warnings.is_empty());
    let ctx = egui::Context::default();
    let style = egui::Style::default();
    let source = "// comment\npub fn run(value: String) { let total = 42; println!(\"hello\"); }";
    let original = themes.highlight_with_style(&ctx, &style, source, "rs", 14.0);
    themes.select("carbon", &ctx).unwrap();
    let carbon = themes.highlight_with_style(&ctx, &style, source, "rs", 14.0);
    assert_ne!(
        original, carbon,
        "Unchanged source must not retain cached colors from the previous theme"
    );
    assert_eq!(
        color_for(&carbon, "comment"),
        parse_color("#969696").unwrap()
    );
    assert_eq!(color_for(&carbon, "pub"), parse_color("#35AE8C").unwrap());
    assert_eq!(color_for(&carbon, "run"), parse_color("#E87870").unwrap());
    assert_eq!(
        color_for(&carbon, "String"),
        parse_color("#e6b93c").unwrap()
    );
    assert_eq!(color_for(&carbon, "42"), parse_color("#d59442").unwrap());
    assert_eq!(color_for(&carbon, "hello"), parse_color("#d4d4d4").unwrap());
    assert_eq!(
        ctx.style().visuals.panel_fill,
        themes.active().palette.background
    );
    assert_eq!(
        ctx.style().visuals.selection.bg_fill,
        themes.active().palette.selection
    );
    themes.select("phosphor", &ctx).unwrap();
    assert_eq!(
        themes.highlight_with_style(&ctx, &style, source, "rs", 14.0),
        original
    );
    assert_eq!(themes.active().palette, Palette::default());
}

#[test]
fn decorated_chrome_inherits_can_be_disabled_and_resets_when_switching() {
    for (base, chrome) in [
        ("afterglow", Chrome::Chamfered),
        ("hologram", Chrome::Holographic),
        ("telemetry", Chrome::Bracketed),
    ] {
        let definition = serde_json::json!({
            "name": "Trim",
            "base": base,
            "colors": {"frame_accent": "#e0aaee", "heading": "#ffddaa"}
        });
        let inherited = Theme::from_json("custom:trim", &definition.to_string()).unwrap();
        assert_eq!(inherited.palette.chrome, chrome);
        assert_eq!(
            inherited.palette.frame_accent,
            parse_color("#e0aaee").unwrap()
        );
        assert_eq!(
            inherited.palette.heading_color(),
            parse_color("#ffddaa").unwrap()
        );
        let plain = Theme::from_json(
            "custom:plain",
            &format!(r#"{{"name":"Plain","base":"{base}","chrome":"plain"}}"#),
        )
        .unwrap();
        assert_eq!(plain.palette.chrome, Chrome::Plain);
        assert_eq!(plain.palette.heading_color(), plain.palette.text);
        assert!(
            Theme::from_json(
                "custom:invalid",
                r#"{"name":"Invalid","chrome":"animated"}"#
            )
            .is_err()
        );

        let directory = tempfile::tempdir().unwrap();
        let (mut themes, _) = Themes::load(directory.path(), "phosphor");
        let ctx = egui::Context::default();
        themes.select("phosphor", &ctx).unwrap();
        let original = ctx.style().visuals.clone();
        themes.select_syntax("nord", &ctx).unwrap();
        themes.select(base, &ctx).unwrap();
        assert_eq!(themes.active_syntax().id, "nord");
        assert_ne!(ctx.style().visuals, original);
        assert_eq!(ctx.style().visuals.widgets.hovered.expansion, 0.);
        themes.select("phosphor", &ctx).unwrap();
        assert_eq!(
            ctx.style().visuals,
            original,
            "Decorative style leaked into a plain theme"
        );
        assert_eq!(themes.active_syntax().id, "nord");
    }
}

#[test]
fn studio_neutral_inherits_round_component_styling_without_lilac_accents() {
    let studio = Theme::builtin("studio").unwrap();
    let neutral = Theme::builtin("studio-neutral").unwrap();
    assert_eq!(neutral.palette.ui, studio.palette.ui);
    assert_eq!(neutral.palette.chrome, studio.palette.chrome);
    for color in [
        neutral.palette.background,
        neutral.palette.panel,
        neutral.palette.raised,
        neutral.palette.accent,
        neutral.palette.active,
        neutral.palette.selection,
    ] {
        let channels = [color.r(), color.g(), color.b()];
        assert!(
            channels.iter().max().unwrap() - channels.iter().min().unwrap() <= 22,
            "Neutral surfaces and accent should have low saturation"
        );
    }
    let inherited = Theme::from_json(
        "custom:neutral",
        r#"{"name":"Neutral copy","base":"studio-neutral"}"#,
    )
    .unwrap();
    assert_eq!(inherited.palette, neutral.palette);
}

#[test]
fn shared_component_defaults_work_with_different_colors_and_frame_treatments() {
    use rode::theme::{InterfaceStyle, card_frame, dialog_frame};

    let defaults = InterfaceStyle::default();
    for base in ["carbon", "amber", "hologram", "telemetry"] {
        let original = Theme::builtin(base).unwrap();
        let custom = Theme::from_json(
            "custom:rounded",
            &format!(r#"{{"name":"Rounded variant","base":"{base}","ui":{{}}}}"#,),
        )
        .unwrap();
        assert_eq!(custom.palette.ui, Some(defaults));
        let mut expected = original.palette;
        expected.ui = Some(defaults);
        assert_eq!(
            custom.palette, expected,
            "Component styling changed the base colors or decoration"
        );
        let ctx = egui::Context::default();
        rode::theme::install(&ctx, custom.palette);
        let card = card_frame(custom.palette);
        let dialog = dialog_frame(&ctx.style(), custom.palette);
        assert_eq!(card.fill, original.palette.raised);
        assert_eq!(
            card.corner_radius,
            egui::CornerRadius::same(defaults.surface_radius)
        );
        assert_eq!(dialog.fill, original.palette.panel);
        assert_eq!(
            dialog.corner_radius,
            egui::CornerRadius::same(defaults.popup_radius)
        );
        assert_eq!(
            dialog.inner_margin,
            egui::Margin::same(defaults.popup_padding as i8)
        );
        assert_eq!(
            ctx.style().visuals.widgets.inactive.corner_radius,
            egui::CornerRadius::same(defaults.control_radius)
        );
    }
}

#[test]
fn direct_theme_json_parsing_enforces_the_same_size_limit_as_file_loading() {
    let mut json = String::from(r#"{"name":"Bounded variant","base":"studio-neutral"}"#);
    json.extend(std::iter::repeat_n(' ', 64 * 1024 - json.len()));
    assert!(Theme::from_json("custom:bounded", &json).is_ok());
    json.push(' ');
    let error = Theme::from_json("custom:bounded", &json)
        .err()
        .expect("Oversized JSON must fail");
    assert!(error.to_string().contains("64 KiB"));
}

#[test]
fn component_overrides_inherit_and_restore_shared_layout_and_typography() {
    let studio = Theme::builtin("studio").unwrap();
    let original = studio.palette.ui.unwrap();
    let derived = Theme::from_json(
        "custom:studio",
        r#"{
        "name":"Studio Compact", "base":"studio",
        "ui":{"control_radius":4,"item_spacing":[6,5]}
    }"#,
    )
    .unwrap();
    let inherited = derived.palette.ui.unwrap();
    assert_eq!(inherited.control_radius, 4);
    assert_eq!(inherited.item_spacing, [6., 5.]);
    assert_eq!(inherited.popup_radius, original.popup_radius);
    assert_eq!(inherited.body_size, original.body_size);
    assert_eq!(inherited.control_height, original.control_height);
    assert_eq!(
        derived.palette.control_border,
        studio.palette.control_border
    );
    let directory = tempfile::tempdir().unwrap();
    let (mut themes, _) = Themes::load(directory.path(), "phosphor");
    themes.entries.push(derived);
    let ctx = egui::Context::default();
    themes.select("phosphor", &ctx).unwrap();
    let before = ctx.style();
    themes.select_syntax("nord", &ctx).unwrap();
    themes.select("custom:studio", &ctx).unwrap();
    let styled = ctx.style();
    assert_ne!(styled.spacing, before.spacing);
    assert_eq!(styled.text_styles, before.text_styles);
    assert!(
        !styled.spacing.scroll.floating,
        "Scrollbars must reserve their own gutter"
    );
    assert!(
        styled.visuals.widgets.active.bg_stroke.width
            > styled.visuals.widgets.hovered.bg_stroke.width
    );
    assert_ne!(
        styled.visuals.widgets.active.bg_fill,
        styled.visuals.widgets.hovered.bg_fill
    );
    assert!(styled.visuals.disabled_alpha < 1.);
    assert_eq!(themes.active_syntax().id, "nord");
    themes.select("phosphor", &ctx).unwrap();
    assert_eq!(
        *ctx.style(),
        *before,
        "Component overrides leaked into the shared baseline"
    );
}

#[test]
fn atelier_appearance_inherits_and_resets_native_light_and_dark_widget_defaults() {
    let dark = Theme::builtin("atelier-dark").unwrap();
    let light = Theme::builtin("atelier-light").unwrap();
    assert!(dark.palette.dark_mode);
    assert!(!light.palette.dark_mode);
    assert_eq!(dark.palette.ui, light.palette.ui);
    let derived = Theme::from_json(
        "custom:paper",
        r##"{"name":"Paper","base":"atelier-light","colors":{"accent":"#244fae"}}"##,
    )
    .unwrap();
    assert!(!derived.palette.dark_mode);
    assert!(Theme::from_json("custom:bad", r#"{"name":"Bad","appearance":"automatic"}"#).is_err());
    let ctx = egui::Context::default();
    rode::theme::install(&ctx, dark.palette);
    let before = ctx.style();
    rode::theme::install(&ctx, light.palette);
    assert!(!ctx.style().visuals.dark_mode);
    assert_eq!(ctx.theme(), egui::Theme::Light);
    let _ = ctx.run(
        egui::RawInput {
            system_theme: Some(egui::Theme::Dark),
            ..Default::default()
        },
        |_| {},
    );
    assert_eq!(
        ctx.theme(),
        egui::Theme::Light,
        "System appearance replaced an explicit palette"
    );
    assert_eq!(ctx.style().visuals.window_fill, light.palette.panel);
    assert!(ctx.style().visuals.window_shadow.color.a() < before.visuals.window_shadow.color.a());
    rode::theme::install(&ctx, dark.palette);
    assert_eq!(
        *ctx.style(),
        *before,
        "Light widget defaults leaked into dark mode"
    );
    rode::theme::install(&ctx, Palette::default());
    assert!(ctx.style().visuals.dark_mode);
}

#[test]
fn coordinated_syntax_and_terminal_text_remain_readable_after_live_appearance_switches() {
    let directory = tempfile::tempdir().unwrap();
    let (mut themes, warnings) = Themes::load(directory.path(), "atelier-dark");
    assert!(warnings.is_empty());
    let ctx = egui::Context::default();
    let source = "// Notes\n#[derive(Debug)]\nstruct Packet { name: String }\npub fn dispatch() { let count = 42; println!(\"Ready\"); }\n";
    let mut previous = None;
    for id in [
        "atelier-dark",
        "atelier-light",
        "atelier-dark",
        "sumie-light",
        "sumie-dark",
        "sumie-light",
    ] {
        themes.select(id, &ctx).unwrap();
        let palette = themes.active().palette;
        assert_eq!(ctx.style().visuals.dark_mode, palette.dark_mode);
        let layout = themes.highlight_with_style(&ctx, &ctx.style(), source, "rs", 14.);
        for section in &layout.sections {
            assert!(
                contrast(section.format.color, palette.background) >= 4.5,
                "{id} code text"
            );
            assert!(
                contrast(section.format.color, palette.selection) >= 4.5,
                "{id} selected code text"
            );
        }
        if let Some(previous) = previous {
            assert_ne!(layout, previous);
        }
        previous = Some(layout);
        assert_eq!(palette.terminal_minimum_contrast, 4.5);
        assert!(contrast(palette.gutter, palette.background) >= 4.5);
        for color in [palette.accent, palette.success, palette.error] {
            assert!(contrast(color, palette.background) >= 4.5);
        }
    }
}

#[test]
fn component_controls_have_consistent_height_at_multiple_scales() {
    let studio = Theme::builtin("studio").unwrap();
    let ctx = egui::Context::default();
    rode::theme::install(&ctx, studio.palette);
    for scale in [0.75, 1., 1.25, 1.5] {
        ctx.set_zoom_factor(scale);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let normal = ui.button("Run");
                let primary = studio.palette.primary(ui, "Commit staged");
                let disabled = ui.add_enabled(false, egui::Button::new("Unavailable"));
                assert!(!disabled.enabled());
                assert!((normal.rect.height() - primary.rect.height()).abs() < 0.1);
                assert!((normal.rect.height() - disabled.rect.height()).abs() < 0.1);
                assert!(normal.rect.height() >= studio.palette.ui.unwrap().control_height);
            });
        });
    }
}

#[test]
fn dropdown_frames_keep_visible_edges_across_themes_and_opacity_settings() {
    let ctx = egui::Context::default();
    for theme in Theme::builtins() {
        for opacity in [1., 0.85, 0.] {
            let mut palette = theme.palette;
            palette.popup_opacity = opacity;
            rode::theme::install(&ctx, palette);
            let mut style = (*ctx.style()).clone();
            // Top-level menus and nested menus apply this modifier. It may
            // remove row outlines, but must preserve the enclosing boundary.
            egui::containers::menu::menu_style(&mut style);
            for frame in [egui::Frame::menu(&style), egui::Frame::popup(&style)] {
                assert!(frame.stroke.width >= 1., "{}: menu width", theme.id);
                assert_eq!(frame.stroke.color.a(), 255, "{}: menu edge", theme.id);
                assert_eq!(frame.fill, palette.popup_fill(palette.panel));
                for backdrop in [palette.panel, palette.background, palette.raised] {
                    assert!(
                        contrast(frame.stroke.color, backdrop) >= 3.,
                        "{}: dropdown boundary against {backdrop:?}",
                        theme.id
                    );
                }
            }
            assert_eq!(
                style.visuals.widgets.noninteractive.bg_stroke.color, palette.border,
                "Menu clarity must not brighten decorative separators"
            );
        }
    }
    for (width, expected) in [(0.5, 1.), (2., 2.)] {
        let theme = Theme::from_json(
            "custom:menu",
            &format!(
                r##"{{"name":"Menu outline","base":"carbon","colors":{{"control_border":"#91A2B3"}},"ui":{{"border_width":{width}}}}}"##
            ),
        )
        .unwrap();
        rode::theme::install(&ctx, theme.palette);
        let frame = egui::Frame::menu(&ctx.style());
        assert_eq!(frame.stroke.width, expected);
        assert_eq!(
            frame.stroke.color,
            theme.palette.control_border.unwrap().to_opaque()
        );
        assert_eq!(
            ctx.style().visuals.widgets.inactive.bg_stroke.width,
            width,
            "The minimum menu width must not alter ordinary control metrics"
        );
    }
}

#[test]
fn component_themes_keep_controls_and_secondary_labels_readable_in_every_state() {
    for theme in Theme::builtins() {
        let palette = theme.palette;
        let id = &theme.id;
        let ctx = egui::Context::default();
        rode::theme::install(&ctx, palette);
        let style = ctx.style();
        assert_eq!(
            style.visuals.widgets.noninteractive.bg_stroke.color, palette.border,
            "Decorative separators must keep their quiet surface border"
        );
        for (name, widget) in [
            ("normal", style.visuals.widgets.inactive),
            ("hovered", style.visuals.widgets.hovered),
            ("focused/pressed", style.visuals.widgets.active),
            ("open", style.visuals.widgets.open),
        ] {
            assert!(
                contrast(palette.text, widget.bg_fill) >= 7.,
                "{id}: {name} text"
            );
            assert!(
                contrast(palette.muted, widget.bg_fill) >= 4.5,
                "{id}: {name} secondary text"
            );
            for background in [widget.bg_fill, palette.panel, palette.raised] {
                assert!(
                    contrast(widget.bg_stroke.color, background) >= 3.,
                    "{id}: {name} control boundary"
                );
            }
        }
        // Preserve the original SynthWave accent. Every other primary action
        // meets the stronger 7:1 target; SynthWave still exceeds normal-text 4.5:1.
        let primary_minimum = if id.starts_with("synthwave84") {
            4.5
        } else {
            7.
        };
        assert!(
            contrast(palette.background, palette.accent) >= primary_minimum,
            "{id}: primary action text"
        );
        for fill in [
            palette.background,
            palette.panel,
            palette.raised,
            palette.hover,
            palette.active,
        ] {
            for (name, color) in [
                ("accent", palette.accent),
                ("success", palette.success),
                ("error", palette.error),
            ] {
                assert!(
                    contrast(color, fill) >= 4.5,
                    "{id}: {name} on enabled surfaces"
                );
            }
        }
        assert!(
            contrast(palette.gutter, palette.background) >= 4.5,
            "{id}: line numbers"
        );
    }
}

#[test]
fn component_themes_draw_visible_keyboard_focus_on_inputs_and_primary_actions() {
    for theme in Theme::builtins() {
        let palette = theme.palette;
        let ctx = egui::Context::default();
        rode::theme::install(&ctx, palette);
        let mut text = String::from("Editable value");
        let primary_bounds = std::cell::Cell::new(egui::Rect::NOTHING);
        let field_bounds = std::cell::Cell::new(egui::Rect::NOTHING);
        let mut frame = |target: usize| {
            ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let primary = palette.primary(ui, "Run");
                    let field = ui.text_edit_singleline(&mut text);
                    primary_bounds.set(primary.rect);
                    field_bounds.set(field.rect);
                    if target == 0 {
                        primary.request_focus();
                    } else {
                        field.request_focus();
                    }
                });
            })
        };
        for (target, bounds, color) in [
            (0, &primary_bounds, palette.background),
            (1, &field_bounds, palette.accent),
        ] {
            frame(target);
            let output = frame(target);
            assert!(
                output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Rect(rect) if rect.rect == bounds.get()
                        && rect.stroke.color == color
                        && rect.stroke.width >= palette.ui.unwrap_or_default().focus_width
                )),
                "Missing visible keyboard focus for control {target}"
            );
        }
    }
}

#[test]
fn native_syntax_keeps_comments_and_tokens_readable_when_selected() {
    let directory = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sources = [
        (
            "rs",
            "// Notes\n#[derive(Debug)]\nstruct Packet { label: String }\npub fn dispatch(packet: Packet) -> Option<String> { let count = 42; println!(\"Ready\"); Some(packet.label) }\n",
        ),
        (
            "py",
            "# Notes\nfrom pathlib import Path\nclass Garden:\n    def describe(self, count: int = 3) -> str:\n        return f\"Garden {count}: ready\"\nprint(Garden().describe())\n",
        ),
        (
            "js",
            "// Notes\nimport { readFile } from 'node:fs';\nexport class Session extends Parent { async open(path) { const retries = 3; return await readFile(path); } }\n",
        ),
        (
            "md",
            "# Heading\n\nA **strong** and *quiet* note with [a link](https://example.org).\n\n- One\n- Two\n\n> Quote\n\n`inline code`\n",
        ),
        (
            "c",
            "/* Notes */\n#include <stdio.h>\n#define LIMIT 10\nint main(void) { const char *name = \"ready\"; printf(\"%s\\n\", name); return LIMIT; }\n",
        ),
        (
            "html",
            "<!doctype html>\n<!-- Notes -->\n<div class=\"card\" data-count=\"3\"><a href=\"#target\">Ready &amp; waiting</a></div>\n",
        ),
        (
            "css",
            "/* Notes */\n#target.card:hover { color: #ff8000; margin: 2rem; background: url(\"image.png\"); }\n",
        ),
        (
            "json",
            "{\"enabled\": true, \"count\": 42, \"items\": [null, \"ready\"]}\n",
        ),
        (
            "yaml",
            "# Notes\nname: ready\ncount: 42\nenabled: true\nitems:\n  - value\n",
        ),
        (
            "toml",
            "# Notes\n[package]\nname = \"ready\"\ncount = 42\nenabled = true\n",
        ),
        (
            "sh",
            "#!/bin/sh\n# Notes\nname=ready\nif [ -n \"$name\" ]; then printf '%s\\n' \"${name}\"; fi\n",
        ),
        (
            "sql",
            "-- Notes\nSELECT name, COUNT(*) FROM users WHERE active = TRUE AND age > 21;\n",
        ),
        (
            "diff",
            "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-removed\n+added\n",
        ),
    ];
    let (mut themes, warnings) = Themes::load(directory.path(), "phosphor");
    assert!(warnings.is_empty());
    let mut failures = std::collections::BTreeSet::new();
    for theme in Theme::builtins() {
        themes.select(&theme.id, &ctx).unwrap();
        for (language, source) in sources {
            let layout = themes.highlight_with_style(&ctx, &ctx.style(), source, language, 14.);
            for section in &layout.sections {
                if source[section.byte_range.clone()].trim().is_empty() {
                    continue;
                }
                for background in [
                    Some(theme.palette.background),
                    Some(theme.palette.selection),
                    theme.palette.editor_gradient,
                ]
                .into_iter()
                .flatten()
                {
                    let ratio = contrast(section.format.color, background);
                    if ratio < 4.5 {
                        failures.insert(format!(
                            "{} {language}: {:?} on {:?}: {ratio:.2}:1",
                            theme.id, section.format.color, background
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "Unreadable code colours:\n{}",
        failures.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn malformed_component_settings_are_rejected() {
    for ui in [
        serde_json::json!({"control_height": 0}),
        serde_json::json!({"control_radius": 255}),
        serde_json::json!({"button_padding": [5]}),
        serde_json::json!({"item_spacing": [-1, 8]}),
        serde_json::json!({"body_size": 80}),
        serde_json::json!({"disabled_alpha": 0}),
        serde_json::json!({"border_width": 2, "focus_width": 1}),
        serde_json::json!({"unknown_property": true}),
    ] {
        let definition = serde_json::json!({"name":"Invalid", "base":"studio", "ui":ui});
        assert!(Theme::from_json("custom:invalid", &definition.to_string()).is_err());
    }
}

#[test]
fn custom_theme_inherits_carbon_and_loads_by_stable_filename() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("violet.json"),
        r##"{
        "name":"Violet", "base":"carbon",
        "colors":{"accent":"#bbaaff", "terminal_background":"#15121a"},
        "syntax":{"comment":"#a08bb4"}
    }"##,
    )
    .unwrap();
    let (themes, warnings) = Themes::load(directory.path(), "custom:violet");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(themes.active().name, "Violet");
    let palette = themes.active().palette;
    assert_eq!(palette.background, Theme::carbon().palette.background);
    assert_eq!(palette.accent, parse_color("#bbaaff").unwrap());
    assert_eq!(palette.terminal_background, parse_color("#15121a").unwrap());
    let layout = themes.highlight_with_style(
        &egui::Context::default(),
        &Default::default(),
        "// comment\npub fn run() {}",
        "rs",
        14.0,
    );
    assert_eq!(
        color_for(&layout, "comment"),
        parse_color("#a08bb4").unwrap()
    );
    assert_eq!(color_for(&layout, "pub"), parse_color("#35AE8C").unwrap());
}

#[test]
fn invalid_or_missing_theme_falls_back_without_losing_valid_themes() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("broken.json"),
        r##"{"name":"Broken","colors":{"accent":"#nope"}}"##,
    )
    .unwrap();
    fs::write(
        directory.path().join("good.json"),
        r##"{"name":"Good","base":"carbon"}"##,
    )
    .unwrap();
    let (themes, warnings) = Themes::load(directory.path(), "custom:missing");
    assert_eq!(themes.active().id, rode::theme::DEFAULT_THEME_ID);
    assert_eq!(themes.entries.len(), Theme::builtins().len() + 1);
    assert!(warnings.iter().any(|w| w.contains("broken.json")));
    assert!(warnings.iter().any(|w| w.contains("unavailable")));
    for json in [
        r##"{"name":"X","base":"missing"}"##,
        r##"{"name":"X","colors":{"typo":"#ffffff"}}"##,
        r##"{"name":"X","syntax":{"typo":"#ffffff"}}"##,
        r##"{"name":"X","ansi":["#ffffff"]}"##,
        r##"{"name":"","base":"carbon"}"##,
        r##"{"name":"X","unexpected":true}"##,
    ] {
        assert!(Theme::from_json("custom:x", json).is_err(), "{json}");
    }
}

#[test]
fn custom_theme_file_and_count_limits_are_enforced() {
    let directory = tempfile::tempdir().unwrap();
    fs::File::create(directory.path().join("000-huge.json"))
        .unwrap()
        .set_len(64 * 1024 + 1)
        .unwrap();
    for index in 0..35 {
        fs::write(
            directory.path().join(format!("theme-{index:02}.json")),
            format!(r##"{{"name":"Theme {index}"}}"##),
        )
        .unwrap();
    }
    let (themes, warnings) = Themes::load(directory.path(), "phosphor");
    assert!(themes.entries.len() <= Theme::builtins().len() + 32);
    assert!(warnings.iter().any(|w| w.contains("64 KiB")));
    assert!(warnings.iter().any(|w| w.contains("first 32")));
}

#[test]
fn terminal_uses_theme_ansi_but_preserves_truecolor_and_extended_colors() {
    use rode::terminal::ansi_color;
    let original = Theme::phosphor().palette;
    let carbon = Theme::carbon().palette;
    assert_ne!(
        ansi_color(vt100::Color::Idx(3), original.text, &original.ansi),
        ansi_color(vt100::Color::Idx(3), carbon.text, &carbon.ansi)
    );
    assert_eq!(
        ansi_color(
            vt100::Color::Default,
            carbon.terminal_background,
            &carbon.ansi
        ),
        carbon.terminal_background
    );
    assert_eq!(
        ansi_color(vt100::Color::Rgb(1, 2, 3), carbon.text, &carbon.ansi),
        Color32::from_rgb(1, 2, 3)
    );
    assert_eq!(
        ansi_color(vt100::Color::Idx(196), carbon.text, &carbon.ansi),
        Color32::RED
    );
}

#[test]
fn themes_can_set_terminal_contrast_without_changing_ansi_or_syntax() {
    let base = Theme::carbon();
    assert_eq!(base.palette.terminal_minimum_contrast, 4.5);
    for minimum in [1., 3., 7., 21.] {
        let file = format!(
            r#"{{"name":"Readable","base":"carbon","terminal":{{"minimum_contrast":{minimum}}}}}"#
        );
        let theme = Theme::from_json("custom:readable", &file).unwrap();
        assert_eq!(theme.palette.terminal_minimum_contrast, minimum);
        assert_eq!(theme.palette.ansi, base.palette.ansi);
        assert_eq!(
            theme.palette.terminal_background,
            base.palette.terminal_background
        );
    }
    for value in ["0.9", "21.1", "null", "\"4.5\"", "1e999"] {
        let file = format!(r#"{{"name":"Invalid","terminal":{{"minimum_contrast":{value}}}}}"#);
        assert!(Theme::from_json("custom:invalid", &file).is_err());
    }
    assert!(
        Theme::from_json(
            "custom:invalid",
            r#"{"name":"Invalid","terminal":{"minimum_contrast":4.5,"unknown":1}}"#
        )
        .is_err()
    );
}

#[test]
fn unknown_extensions_use_custom_default_text_color() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("plain.json"),
        r##"{"name":"Plain","colors":{"text":"#abbaee"}}"##,
    )
    .unwrap();
    let (themes, warnings) = Themes::load(directory.path(), "custom:plain");
    assert!(warnings.is_empty());
    let layout = themes.highlight_with_style(
        &egui::Context::default(),
        &Default::default(),
        "plain file",
        "unknown-extension",
        14.0,
    );
    assert_eq!(color_for(&layout, "plain"), parse_color("#abbaee").unwrap());
}

#[test]
fn builtin_palettes_are_readable_and_custom_bases_preserve_their_syntax() {
    let directory = tempfile::tempdir().unwrap();
    let source = "// comment\npub fn run(value: String) { let n = 42; println!(\"hello\"); }";
    let mut identities = std::collections::HashSet::new();
    let mut signatures = std::collections::HashSet::new();
    for builtin in Theme::builtins() {
        let ctx = egui::Context::default();
        assert!(identities.insert(builtin.id.clone()), "Duplicate theme ID");
        let p = builtin.palette;
        assert!(
            signatures.insert((p.background, p.accent, std::mem::discriminant(&p.chrome))),
            "Duplicate palette and frame style"
        );
        assert!(contrast(p.text, p.background) >= 7., "{} text", builtin.id);
        assert!(
            contrast(p.muted, p.panel) >= 4.5,
            "{} muted labels",
            builtin.id
        );
        assert!(
            contrast(p.text, p.selection) >= 4.5,
            "{} selection",
            builtin.id
        );
        assert!(
            contrast(p.terminal_foreground, p.terminal_background) >= 7.,
            "{} terminal",
            builtin.id
        );
        assert_eq!(
            p.terminal_foreground, p.text,
            "{} default terminal text",
            builtin.id
        );
        assert_eq!(p.ansi[7], p.text, "{} ANSI white", builtin.id);
        for index in 8..16 {
            assert!(
                contrast(p.ansi[index], p.terminal_background) >= 4.5,
                "{} bright ANSI {index} must remain readable in PS1",
                builtin.id
            );
        }
        assert!(
            p.ansi[9].r() > p.ansi[9].g(),
            "{} error stays red",
            builtin.id
        );
        assert!(
            p.ansi[10].g() > p.ansi[10].r(),
            "{} success stays green",
            builtin.id
        );
        let path = p.ansi[12];
        match builtin.id.as_str() {
            "monokai-pro" | "carbon" | "carbon-edge" | "amber" => assert!(
                path.r() > path.g() && path.g() > path.b(),
                "{} warm path",
                builtin.id
            ),
            "phosphor" | "matrix" | "studio-hacker" | "atelier-dark" => assert!(
                path.g() > path.r() && path.g() > path.b(),
                "{} green path",
                builtin.id
            ),
            "synthwave84" | "synthwave84-neon" | "ice" | "code-dark" | "afterglow"
            | "knight-rider" | "hologram" | "studio" | "studio-neutral" | "atelier-light"
            | "sumie-light" | "sumie-dark" | "samurai" | "one-monokai" | "monokai-vibrant"
            | "monokai-dimmed" | "monokai-classic" | "blood" => {
                assert!(path.b() > path.r(), "{} cool path", builtin.id)
            }
            "neon" => assert!(path.r() > path.g() && path.b() > path.g(), "violet path"),
            "telemetry" => assert!(path.g() > path.r() && path.b() > path.r(), "turquoise path"),
            _ => unreachable!(),
        }
        let file = format!(r#"{{"name":"Derived","base":"{}"}}"#, builtin.id);
        fs::write(directory.path().join("derived.json"), &file).unwrap();
        assert_eq!(
            Theme::from_json("custom:derived", &file).unwrap().palette,
            p
        );
        let (mut themes, warnings) = Themes::load(directory.path(), &builtin.id);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(themes.active().id, builtin.id);
        let original = themes.highlight_with_style(&ctx, &Default::default(), source, "rs", 14.);
        assert!(
            contrast(color_for(&original, "comment"), p.background) >= 4.5,
            "{} comments",
            builtin.id
        );
        themes.select("custom:derived", &ctx).unwrap();
        assert_eq!(
            themes.highlight_with_style(&ctx, &Default::default(), source, "rs", 14.),
            original
        );
    }
    assert!(
        identities.is_superset(
            &[
                "carbon-edge",
                "code-dark",
                "blood",
                "matrix",
                "amber",
                "ice",
                "neon",
                "afterglow",
                "knight-rider",
                "hologram",
                "telemetry",
                "studio",
                "studio-neutral",
                "studio-hacker"
            ]
            .map(str::to_owned)
            .into()
        )
    );
}

#[test]
fn syntax_palettes_are_independent_and_follow_ui_remains_available() {
    let directory = tempfile::tempdir().unwrap();
    let (mut themes, warnings) = Themes::load(directory.path(), "carbon");
    assert!(warnings.is_empty());
    let ctx = egui::Context::default();
    let style = egui::Style::default();
    themes.select("carbon", &ctx).unwrap();
    let source =
        "// comment\npub fn greet(value: String) { let answer = 42; println!(\"hello\"); }\n";
    let linked = themes.highlight_with_style(&ctx, &style, source, "rs", 17.);
    let palette = themes.active().palette;
    let visuals = ctx.style().visuals.clone();
    themes.select_syntax("dracula", &ctx).unwrap();
    let dracula = themes.highlight_with_style(&ctx, &style, source, "rs", 17.);
    assert_ne!(dracula, linked);
    assert_eq!(themes.active().palette, palette);
    assert_eq!(ctx.style().visuals, visuals);
    for ui in [
        "monokai-classic",
        "monokai-pro",
        "one-monokai",
        "monokai-vibrant",
        "monokai-dimmed",
        "phosphor",
        "carbon-edge",
        "code-dark",
        "matrix",
        "amber",
        "ice",
        "neon",
        "knight-rider",
        "hologram",
        "telemetry",
        "studio",
        "studio-neutral",
        "studio-hacker",
    ] {
        themes.select(ui, &ctx).unwrap();
        assert_eq!(themes.active_syntax().id, "dracula");
        assert_eq!(
            themes.highlight_with_style(&ctx, &style, source, "rs", 17.),
            dracula
        );
    }
    themes.select("carbon", &ctx).unwrap();
    themes.select_syntax("ui", &ctx).unwrap();
    assert_eq!(
        themes.highlight_with_style(&ctx, &style, source, "rs", 17.),
        linked
    );
    for syntax in [
        "monokai-classic",
        "monokai-pro",
        "one-monokai",
        "monokai-vibrant",
        "monokai-dimmed",
        "dracula",
        "catppuccin-mocha",
        "nord",
        "monokai",
        "one-half-dark",
    ] {
        themes.select_syntax(syntax, &ctx).unwrap();
        let layout = themes.highlight_with_style(&ctx, &style, source, "rs", 17.);
        assert_eq!(layout.text, source);
        assert!(
            layout
                .sections
                .iter()
                .all(|section| section.format.font_id.size == 17.)
        );
        let colors: std::collections::HashSet<_> = layout
            .sections
            .iter()
            .map(|section| section.format.color)
            .collect();
        assert!(
            colors.len() >= 5,
            "{syntax} should retain its detailed palette, got {colors:?}"
        );
    }
    assert!(themes.select_syntax("missing", &ctx).is_err());
    assert_eq!(themes.active_syntax().id, "one-half-dark");
}

#[test]
fn custom_syntax_scopes_preserve_italics_and_underlines_separately() {
    let directory = tempfile::tempdir().unwrap();
    let ui_directory = directory.path().join("themes");
    let syntax_directory = directory.path().join("syntax-themes");
    fs::create_dir_all(&ui_directory).unwrap();
    fs::create_dir_all(&syntax_directory).unwrap();
    fs::write(syntax_directory.join("detailed.json"),r##"{
        "name":"Detailed", "base":"dracula", "foreground":"#e0e0e0", "rules":[
            {"scope":"source.rust comment.line.double-slash.rust","foreground":"#9988aa","font_style":"italic"},
            {"scope":"source.rust entity.name.function","foreground":"#88ffcc","font_style":"underline"},
            {"scope":"source.python entity.name.function","foreground":"#ff88cc","font_style":"normal"}
        ]
    }"##).unwrap();
    let (mut themes, warnings) = Themes::load(&ui_directory, "carbon");
    assert!(warnings.is_empty(), "{warnings:?}");
    let ctx = egui::Context::default();
    themes.select_syntax("custom:detailed", &ctx).unwrap();
    let source = "// comment 🦀\nfn greet() { let s = \"hello\"; }\n";
    let layout = themes.highlight_with_style(&ctx, &Default::default(), source, "rs", 14.);
    assert_eq!(layout.text, source);
    for section in &layout.sections {
        assert!(source.is_char_boundary(section.byte_range.start));
        assert!(source.is_char_boundary(section.byte_range.end));
    }
    let comment = layout
        .sections
        .iter()
        .find(|s| s.byte_range.contains(&source.find("comment").unwrap()))
        .unwrap();
    assert_eq!(comment.format.color, parse_color("#9988aa").unwrap());
    assert!(comment.format.italics);
    assert_eq!(
        comment.format.underline,
        egui::Stroke::NONE,
        "italics must not acquire underlines"
    );
    let function = layout
        .sections
        .iter()
        .find(|s| s.byte_range.contains(&source.find("greet").unwrap()))
        .unwrap();
    assert_eq!(function.format.color, parse_color("#88ffcc").unwrap());
    assert!(!function.format.italics);
    assert!(function.format.underline.width > 0.);
    let python = themes.highlight_with_style(
        &ctx,
        &Default::default(),
        "def greet():\n    pass\n",
        "py",
        14.,
    );
    assert_eq!(color_for(&python, "greet"), parse_color("#ff88cc").unwrap());
    let plain =
        themes.highlight_with_style(&ctx, &Default::default(), "plain text", "unknown", 14.);
    assert_eq!(color_for(&plain, "plain"), parse_color("#e0e0e0").unwrap());
}

#[test]
fn malformed_or_excessive_syntax_themes_leave_presets_usable() {
    use rode::theme::syntax::SyntaxPalette;
    for json in [
        r##"{"name":"Bad","base":"absent"}"##,
        r##"{"name":"Bad","foreground":"blue"}"##,
        r##"{"name":"Bad","rules":[{"scope":"","foreground":"#123456"}]}"##,
        r##"{"name":"Bad","rules":[{"scope":"comment","font_style":"bold"}]}"##,
        r##"{"name":"Bad","rules":[{"scope":"comment"}]}"##,
        r##"{"name":"Bad","unexpected":1}"##,
    ] {
        assert!(
            SyntaxPalette::from_json("custom:bad", json).is_err(),
            "{json}"
        );
    }
    let rules = vec![serde_json::json!({"scope":"comment","foreground":"#abcdef"}); 257];
    assert!(
        SyntaxPalette::from_json(
            "custom:large",
            &serde_json::json!({"name":"Large","rules":rules}).to_string()
        )
        .is_err()
    );
    assert!(SyntaxPalette::from_json("custom:large", &" ".repeat(128 * 1024 + 1)).is_err());
    let root = tempfile::tempdir().unwrap();
    let (builtins, warnings) = Themes::load(&root.path().join("themes"), "carbon");
    assert!(warnings.is_empty());
    let builtin_ids: Vec<_> = builtins
        .syntax_entries
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    let syntax = root.path().join("syntax-themes");
    fs::create_dir(&syntax).unwrap();
    for i in 0..36 {
        fs::write(syntax.join(format!("{i:02}.json")), r#"{"name":"Custom"}"#).unwrap();
    }
    fs::write(syntax.join("00.json"), "invalid JSON").unwrap();
    let (mut themes, warnings) = Themes::load(&root.path().join("themes"), "carbon");
    assert!(!warnings.is_empty());
    assert!(
        themes
            .syntax_entries
            .iter()
            .filter(|t| t.id.starts_with("custom:"))
            .count()
            <= 32
    );
    assert_eq!(
        themes
            .syntax_entries
            .iter()
            .filter(|t| !t.id.starts_with("custom:"))
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        builtin_ids,
        "Malformed or excess custom themes must not displace built-ins"
    );
    themes.select_syntax("nord", &Default::default()).unwrap();
    assert_eq!(themes.active_syntax().id, "nord");
}
