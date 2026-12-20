//! Embedded Inter interface, Oxanium headings and JetBrains Mono code typography.
//! Install once per UI context, extending egui's Unicode/emoji fallbacks.
//! Theme changes never reload the face or invalidate an unchanged font atlas.
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

pub(super) fn install(ctx: &egui::Context) {
    let key = egui::Id::new("interface-fonts-installed");
    let first = ctx.data_mut(|data| {
        if data.get_temp::<bool>(key).unwrap_or(false) {
            false
        } else {
            data.insert_temp(key, true);
            true
        }
    });
    if !first {
        return;
    }
    let mut fonts = FontDefinitions::default();
    for (name, data, family) in [
        (
            "Inter",
            include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice(),
            FontFamily::Proportional,
        ),
        (
            "JetBrains Mono",
            include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
            FontFamily::Monospace,
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(data).into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
    for (name, data) in [
        (
            "DejaVu Sans",
            include_bytes!("../../assets/fonts/DejaVuSans.ttf").as_slice(),
        ),
        (
            "DejaVu Sans Mono",
            include_bytes!("../../assets/fonts/DejaVuSansMono.ttf").as_slice(),
        ),
        (
            "Noto Sans Math",
            include_bytes!("../../assets/fonts/NotoSansMath-Regular.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(data).into());
    }
    // Keep existing faces first. Prefer matching text fallbacks before the
    // specialist face for mathematical alphabets and extended operators.
    for (family, fallbacks) in [
        (
            FontFamily::Proportional,
            ["DejaVu Sans", "DejaVu Sans Mono", "Noto Sans Math"],
        ),
        (
            FontFamily::Monospace,
            ["DejaVu Sans Mono", "DejaVu Sans", "Noto Sans Math"],
        ),
    ] {
        fonts
            .families
            .entry(family)
            .or_default()
            .extend(fallbacks.map(str::to_owned));
    }
    fonts.font_data.insert(
        "Oxanium".into(),
        FontData::from_static(include_bytes!("../../assets/fonts/Oxanium-Medium.ttf")).into(),
    );
    let mut display = fonts.families[&FontFamily::Proportional].clone();
    display.insert(0, "Oxanium".into());
    fonts
        .families
        .insert(FontFamily::Name("Display".into()), display);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mathematical_characters() -> impl Iterator<Item = char> {
        [
            (0x2070, 0x2071), // Assigned superscript/subscript ranges.
            (0x2074, 0x208e),
            (0x2090, 0x209c),
            (0x2190, 0x21ff),   // Arrows.
            (0x2200, 0x22ff),   // Mathematical Operators.
            (0x27c0, 0x27ff),   // Miscellaneous Mathematical Symbols-A / Supplemental Arrows-A.
            (0x2900, 0x29ff),   // Supplemental Arrows-B / Miscellaneous Mathematical Symbols-B.
            (0x2a00, 0x2aff),   // Supplemental Mathematical Operators.
            (0x1d400, 0x1d7ff), // Mathematical Alphanumeric Symbols.
        ]
        .into_iter()
        .flat_map(|(start, end)| start..=end)
        // Exclude Unicode's reserved slots; several legacy math letters live
        // in Letterlike Symbols instead and are checked explicitly below.
        .filter(|code| {
            !matches!(code,
                0x1d455 | 0x1d49d | 0x1d4a0..=0x1d4a1 | 0x1d4a3..=0x1d4a4 |
                0x1d4a7..=0x1d4a8 | 0x1d4ad | 0x1d4ba | 0x1d4bc | 0x1d4c4 |
                0x1d506 | 0x1d50b..=0x1d50c | 0x1d515 | 0x1d51d | 0x1d53a |
                0x1d53f | 0x1d545 | 0x1d547..=0x1d549 | 0x1d551 |
                0x1d6a6..=0x1d6a7 | 0x1d7cc..=0x1d7cd
            )
        })
        .map(|code| char::from_u32(code).unwrap())
    }

    #[test]
    fn unicode_math_renders_in_text_code_and_display_families() {
        for scale in [1., 1.25, 2.] {
            let ctx = egui::Context::default();
            install(&ctx);
            ctx.set_pixels_per_point(scale);
            let _ = ctx.run(Default::default(), |ctx| {
                ctx.fonts_mut(|fonts| {
                    for family in [
                        FontFamily::Proportional,
                        FontFamily::Monospace,
                        FontFamily::Name("Display".into()),
                    ] {
                        let id = egui::FontId::new(16., family);
                        for c in
                            "JᵀQ Fᵢ xⁿ yₖ H₂O αᵦ βᵧ ∇·F ℂℌℍℎℐℑℒℓℕℙℚℛℜℝℤℨℬℰℱℳℴℊ⅊ℵℶℷℸ⅀ⅅⅆⅇⅈⅉ °µ℃℉±×÷√∛∜ “text” ‘text’ – — … • † ‡ ′ ″ ‴ ✓ ✗ ⌘ ⌥ ⏎ ↹ ⎋ ⌫ ⌦"
                                .chars()
                                .chain(mathematical_characters())
                        {
                            assert!(
                                fonts.has_glyph(&id, c),
                                "Missing {c} (U+{:04X}) in {} at {scale}x",
                                c as u32,
                                id.family,
                            );
                        }
                        let sample = "JᵀQ\nFᵢ\n𝑥 𝛼 𝓛 ℊ ⨄ ⦅ ⦆";
                        let galley = fonts.layout_no_wrap(sample.into(), id, egui::Color32::WHITE);
                        assert_eq!(galley.text(), sample);
                        assert_eq!(galley.rows.len(), 3);
                        assert!(galley.rows.iter().all(|row| !row.visuals.mesh.is_empty()));
                    }
                });
            });
        }
    }

    #[test]
    fn embedded_faces_are_pinned_and_keep_fallbacks_and_warm_layouts() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/fonts/manifest.json")).unwrap();
        let pinned: std::collections::BTreeMap<_, _> = manifest["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|font| font["files"].as_object().unwrap().iter())
            .map(|(name, digest)| (name.as_str(), digest.as_str().unwrap()))
            .collect();
        for (name, data) in [
            (
                "Inter-Regular.ttf",
                include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice(),
            ),
            (
                "Inter-LICENSE.txt",
                include_bytes!("../../assets/fonts/Inter-LICENSE.txt").as_slice(),
            ),
            (
                "JetBrainsMono-Regular.ttf",
                include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
            ),
            (
                "JetBrainsMono-OFL.txt",
                include_bytes!("../../assets/fonts/JetBrainsMono-OFL.txt").as_slice(),
            ),
            (
                "Oxanium-Medium.ttf",
                include_bytes!("../../assets/fonts/Oxanium-Medium.ttf").as_slice(),
            ),
            (
                "Oxanium-OFL.txt",
                include_bytes!("../../assets/fonts/Oxanium-OFL.txt").as_slice(),
            ),
            (
                "DejaVuSans.ttf",
                include_bytes!("../../assets/fonts/DejaVuSans.ttf").as_slice(),
            ),
            (
                "DejaVuSansMono.ttf",
                include_bytes!("../../assets/fonts/DejaVuSansMono.ttf").as_slice(),
            ),
            (
                "DejaVu-LICENSE.txt",
                include_bytes!("../../assets/fonts/DejaVu-LICENSE.txt").as_slice(),
            ),
            (
                "NotoSansMath-Regular.ttf",
                include_bytes!("../../assets/fonts/NotoSansMath-Regular.ttf").as_slice(),
            ),
            (
                "NotoSansMath-OFL.txt",
                include_bytes!("../../assets/fonts/NotoSansMath-OFL.txt").as_slice(),
            ),
        ] {
            assert_eq!(crate::files::digest(data), pinned[name]);
        }
        assert_eq!(pinned.len(), 11);
        let ctx = egui::Context::default();
        let mut previous = None;
        for _ in 0..2 {
            install(&ctx);
            let _ = ctx.run(Default::default(), |ctx| {
                ctx.fonts_mut(|fonts| {
                    let families = &fonts.definitions().families;
                    assert_eq!(families[&FontFamily::Proportional][0], "Inter");
                    assert_eq!(families[&FontFamily::Monospace][0], "JetBrains Mono");
                    for fallback in [
                        "Hack",
                        "Ubuntu-Light",
                        "NotoEmoji-Regular",
                        "emoji-icon-font",
                    ] {
                        assert!(
                            families[&FontFamily::Monospace]
                                .iter()
                                .any(|name| name == fallback)
                        );
                    }
                    let proportional = fonts.glyph_width(&egui::FontId::proportional(14.), 'i');
                    let monospace = fonts.glyph_width(&egui::FontId::monospace(14.), 'i');
                    assert!(proportional < monospace);
                    let galley = fonts.layout_no_wrap(
                        "Interface".into(),
                        egui::FontId::proportional(14.),
                        egui::Color32::WHITE,
                    );
                    if let Some(previous) = &previous {
                        assert!(std::sync::Arc::ptr_eq(previous, &galley));
                    }
                    previous = Some(galley);
                });
            });
        }
    }

    #[test]
    fn monospace_glyphs_keep_fixed_cells_and_antialiased_edges_at_display_scales() {
        for theme in ["atelier-dark", "atelier-light"] {
            let mut previous_height = 0;
            for scale in [1., 1.25, 1.5, 2.] {
                let ctx = egui::Context::default();
                crate::theme::install(&ctx, crate::theme::Theme::builtin(theme).unwrap().palette);
                ctx.set_pixels_per_point(scale);
                let output = ctx.run(Default::default(), |ctx| {
                    assert!(ctx.tessellation_options(|options| options.round_text_to_pixels));
                    ctx.fonts_mut(|fonts| {
                        let id = egui::FontId::monospace(15.);
                        let width = fonts.glyph_width(&id, 'M');
                        for c in "il10O@éλ─".chars() {
                            assert!(fonts.has_glyph(&id, c));
                            assert!(
                                (fonts.glyph_width(&id, c) - width).abs() < 0.001,
                                "Unequal cell width for {c}"
                            );
                        }
                        let galley = fonts.layout_no_wrap("S".into(), id, egui::Color32::WHITE);
                        assert_eq!(galley.pixels_per_point, scale);
                        let vertices = &galley.rows[0].visuals.mesh.vertices;
                        // Galley UVs are atlas pixels until tessellation. Inspect
                        // this glyph alone, excluding the atlas's antialiased discs.
                        let min = vertices
                            .iter()
                            .fold(egui::pos2(f32::INFINITY, f32::INFINITY), |p, v| p.min(v.uv));
                        let max = vertices.iter().fold(egui::Pos2::ZERO, |p, v| p.max(v.uv));
                        let image = fonts.image();
                        let mut levels = std::collections::BTreeSet::new();
                        for y in min.y as usize..max.y as usize {
                            for x in min.x as usize..max.x as usize {
                                let alpha = image[(x, y)].a();
                                if alpha > 0 && alpha < 255 {
                                    levels.insert(alpha);
                                }
                            }
                        }
                        assert!(
                            levels.len() > 4,
                            "Missing grayscale glyph edges at {scale}x in {theme}"
                        );
                        let height = (max.y - min.y) as usize;
                        assert!(
                            height > previous_height,
                            "Glyphs must rerasterize at increasing DPI"
                        );
                        previous_height = height;
                    });
                });
                assert!(
                    output
                        .textures_delta
                        .set
                        .iter()
                        .any(|(id, delta)| *id == egui::TextureId::Managed(0)
                            && delta.options == egui::TextureOptions::LINEAR)
                );
            }
        }
    }
}
