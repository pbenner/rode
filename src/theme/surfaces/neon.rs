//! Static neon instrument frames. Geometry is bounded and stays inside existing
//! margins; text, widget hit regions and background-image preferences are untouched.
use super::*;

fn wash(rect: Rect, start: Color32, end: Color32) -> Shape {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), start);
    mesh.colored_vertex(rect.right_top(), start);
    mesh.colored_vertex(rect.right_bottom(), end);
    mesh.colored_vertex(rect.left_bottom(), end);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    Shape::mesh(mesh)
}

/// The two shallow steps break up long borders without adding layout padding.
fn perimeter(rect: Rect) -> Vec<egui::Pos2> {
    let cut = 12_f32.min(rect.width() / 8.).min(rect.height() / 5.);
    let step = cut * 0.3;
    let x = |fraction| rect.left() + rect.width() * fraction;
    vec![
        pos2(rect.left(), rect.top() + cut),
        pos2(rect.left() + cut, rect.top()),
        pos2(x(0.18), rect.top()),
        pos2(x(0.18) + step, rect.top() + step),
        pos2(x(0.68), rect.top() + step),
        pos2(x(0.68) + step, rect.top()),
        pos2(rect.right() - cut, rect.top()),
        pos2(rect.right(), rect.top() + cut),
        pos2(rect.right(), rect.bottom() - cut),
        pos2(rect.right() - cut, rect.bottom()),
        pos2(x(0.72), rect.bottom()),
        pos2(x(0.72) - step, rect.bottom() - step),
        pos2(x(0.28), rect.bottom() - step),
        pos2(x(0.28) - step, rect.bottom()),
        pos2(rect.left() + cut, rect.bottom()),
        pos2(rect.left(), rect.bottom() - cut),
    ]
}

pub(super) fn surface(palette: Palette, rect: Rect, fill: Option<Color32>) -> Vec<Shape> {
    let points = perimeter(rect);
    let mut shapes = Vec::with_capacity(16);
    if let Some(fill) = fill {
        let cut = 10_f32.min(rect.width() / 6.).min(rect.height() / 4.);
        shapes.push(Shape::convex_polygon(
            super::outline(rect, cut),
            fill,
            Stroke::NONE,
        ));
    }
    // Restrained light spilling inside the frame. Transparent endpoints blend
    // with an existing wallpaper, and no texture is needed at any display scale.
    let inset = rect.shrink(4.);
    let band = (rect.height() * 0.16).min(60.);
    shapes.push(wash(
        Rect::from_min_max(inset.min, pos2(inset.right(), inset.top() + band)),
        palette.frame_accent.gamma_multiply(0.075),
        Color32::TRANSPARENT,
    ));
    shapes.push(wash(
        Rect::from_min_max(pos2(inset.left(), inset.bottom() - band), inset.max),
        Color32::TRANSPARENT,
        palette.frame_accent.gamma_multiply(0.045),
    ));
    for (width, opacity) in [(6_f32, 0.06), (3., 0.18), (1., 0.8)] {
        shapes.push(Shape::closed_line(
            points.clone(),
            Stroke::new(width, palette.frame_accent.gamma_multiply(opacity)),
        ));
    }
    if rect.width() >= 120. && rect.height() >= 40. {
        let left = rect.left() + 18.;
        let right = left + (rect.width() * 0.15).min(90.);
        shapes.push(Shape::line(
            vec![
                pos2(left, rect.bottom() - 3.),
                pos2(right, rect.bottom() - 3.),
                pos2(right + 4., rect.bottom() - 6.),
            ],
            Stroke::new(2_f32, palette.frame_accent),
        ));
        // Small technical marks stay in the top margin, outside content rows.
        for (index, width) in [1_f32, 2., 1., 3., 1.].into_iter().enumerate() {
            let x = rect.right() - 24. - index as f32 * 4.;
            shapes.push(Shape::line_segment(
                [pos2(x, rect.top() + 3.), pos2(x, rect.top() + 6.)],
                Stroke::new(width, palette.frame_accent.gamma_multiply(0.65)),
            ));
        }
    }
    shapes
}

pub(super) fn tab(
    palette: Palette,
    painter: &egui::Painter,
    rect: Rect,
    fill: Color32,
    active: bool,
) {
    if !rect.is_finite() || rect.width() < 8. || rect.height() < 8. {
        return;
    }
    painter.rect_filled(rect, 0, palette.surface_fill(palette.panel));
    let frame = rect.shrink2(egui::vec2(2., 3.));
    let cut = 7_f32.min(frame.width() / 5.).min(frame.height() / 3.);
    if active || fill == palette.hover {
        painter.add(Shape::convex_polygon(
            vec![
                frame.left_top(),
                frame.right_top(),
                pos2(frame.right(), frame.bottom() - cut),
                pos2(frame.right() - cut, frame.bottom()),
                frame.left_bottom(),
            ],
            if active { palette.active } else { fill },
            Stroke::NONE,
        ));
    }
    let color = if active {
        palette.accent
    } else {
        palette.frame_accent
    };
    let points = vec![
        pos2(frame.left(), frame.top() + cut),
        frame.left_bottom(),
        pos2(frame.left() + frame.width() * 0.26, frame.bottom()),
        pos2(
            frame.left() + frame.width() * 0.26 + 3.,
            frame.bottom() - 2.,
        ),
        pos2(frame.right() - cut, frame.bottom() - 2.),
    ];
    for (width, opacity) in if active {
        [(5_f32, 0.08), (3., 0.2), (1.5, 1.)]
    } else {
        [(5_f32, 0.), (3., 0.), (1., 0.55)]
    } {
        if opacity > 0. {
            painter.add(Shape::line(
                points.clone(),
                Stroke::new(width, color.gamma_multiply(opacity)),
            ));
        }
    }
}

pub(super) fn editor(palette: Palette, ui: &egui::Ui) {
    let rect = ui.max_rect().intersect(ui.clip_rect());
    if !rect.is_finite() || rect.height() < 80. || rect.width() < 16. {
        return;
    }
    // Preserve artwork in headers/margins while giving source and previews an
    // extra dark backing. Foregrounds and selections retain their own opacity.
    let canvas = Rect::from_min_max(
        pos2(rect.left() + 3., rect.top() + 44.),
        rect.right_bottom(),
    );
    ui.painter()
        .rect_filled(canvas, 0, palette.inset_fill(palette.background));
    let bottom = Rect::from_min_max(
        pos2(canvas.left(), canvas.top() + canvas.height() * 0.75),
        canvas.right_bottom(),
    );
    ui.painter().add(wash(
        bottom,
        Color32::TRANSPARENT,
        palette.surface_fill(palette.editor_gradient.unwrap_or(palette.background)),
    ));
}

pub(super) fn activity(palette: Palette, painter: &egui::Painter, rect: Rect) {
    if rect.is_finite() && rect.is_positive() {
        painter.add(wash(
            rect,
            palette.accent,
            palette.accent.gamma_multiply(0.5),
        ));
    }
}
