//! Translate browser hit-testing into native cursor hints without exposing cursor assets.
use super::*;

pub(super) fn expression(point: egui::Pos2) -> String {
    format!(
        "({})(...{})",
        include_str!("cursor.js"),
        json!([point.x, point.y])
    )
}

pub(super) fn icon(keyword: &str) -> egui::CursorIcon {
    use egui::CursorIcon::*;
    // The browser resolves CSS image fallbacks; native cursor assets never
    // cross the boundary into the desktop.
    match keyword {
        "none" => None,
        "context-menu" => ContextMenu,
        "help" => Help,
        "pointer" => PointingHand,
        "progress" => Progress,
        "wait" => Wait,
        "cell" => Cell,
        "crosshair" => Crosshair,
        "text" => Text,
        "vertical-text" => VerticalText,
        "alias" => Alias,
        "copy" => Copy,
        "move" => Move,
        "no-drop" => NoDrop,
        "not-allowed" => NotAllowed,
        "grab" => Grab,
        "grabbing" => Grabbing,
        "all-scroll" => AllScroll,
        "ew-resize" => ResizeHorizontal,
        "ns-resize" => ResizeVertical,
        "nesw-resize" => ResizeNeSw,
        "nwse-resize" => ResizeNwSe,
        "e-resize" => ResizeEast,
        "se-resize" => ResizeSouthEast,
        "s-resize" => ResizeSouth,
        "sw-resize" => ResizeSouthWest,
        "w-resize" => ResizeWest,
        "nw-resize" => ResizeNorthWest,
        "n-resize" => ResizeNorth,
        "ne-resize" => ResizeNorthEast,
        "col-resize" => ResizeColumn,
        "row-resize" => ResizeRow,
        "zoom-in" => ZoomIn,
        "zoom-out" => ZoomOut,
        _ => Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_keywords_keep_selection_and_control_cursors_without_native_assets() {
        use egui::CursorIcon::*;
        for (css, expected) in [
            ("text", Text),
            ("vertical-text", VerticalText),
            ("pointer", PointingHand),
            ("ew-resize", ResizeHorizontal),
            ("ns-resize", ResizeVertical),
            ("grab", Grab),
            ("grabbing", Grabbing),
            ("none", None),
            ("url(cursor.png)", Default),
            ("auto", Default),
            ("unexpected", Default),
        ] {
            assert_eq!(icon(css), expected, "{css}");
        }
    }
}
