//! Unicode selection units and document-local repeated clicks.
use super::*;
use unicode_segmentation::UnicodeSegmentation as _;

pub(super) struct Click {
    page: usize,
    point: egui::Pos2,
    time: f64,
    count: u8,
}
impl Click {
    pub fn count(
        previous: &mut Option<Self>,
        page: usize,
        point: egui::Pos2,
        time: f64,
        options: egui::InputOptions,
    ) -> u8 {
        let count = previous
            .as_ref()
            .filter(|click| {
                click.page == page
                    && point.distance(click.point) <= options.max_click_dist
                    && time - click.time <= options.max_double_click_delay
            })
            .map_or(1, |click| (click.count + 1).min(3));
        *previous = Some(Self {
            page,
            point,
            time,
            count,
        });
        count
    }
}

pub(super) fn word(text: &str, byte: usize) -> [usize; 2] {
    text.split_word_bound_indices()
        .find(|(start, word)| (*start..*start + word.len()).contains(&byte))
        .map_or([byte, byte], |(start, word)| [start, start + word.len()])
}

pub(super) fn line(text: &str, byte: usize) -> [usize; 2] {
    [
        text[..byte].rfind('\n').map_or(0, |i| i + 1),
        text[byte..].find('\n').map_or(text.len(), |i| byte + i + 1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_and_line_ranges_preserve_unicode_and_separate_punctuation() {
        let text = "cafe\u{301}, Ελληνικά!\nsecond line";
        for (byte, expected) in [
            (0, "cafe\u{301}"),
            (3, "cafe\u{301}"),
            (6, ","),
            (8, "Ελληνικά"),
        ] {
            let [start, end] = word(text, byte);
            assert_eq!(&text[start..end], expected);
        }
        let [start, end] = line(text, 8);
        assert_eq!(&text[start..end], "cafe\u{301}, Ελληνικά!\n");
        let [start, end] = line(text, text.find("second").unwrap());
        assert_eq!(&text[start..end], "second line");
    }

    #[test]
    fn repeated_clicks_belong_to_one_page_and_position() {
        let mut previous = None;
        let options = egui::InputOptions::default();
        let point = egui::pos2(10., 10.);
        for (page, point, time, expected) in [
            (1, point, 0., 1),
            (1, point, 0.1, 2),
            (1, point, 0.2, 3),
            (2, point, 0.3, 1),
            (2, point + egui::vec2(20., 0.), 0.4, 1),
            (2, point + egui::vec2(20., 0.), 1., 1),
        ] {
            assert_eq!(
                Click::count(&mut previous, page, point, time, options),
                expected
            );
        }
    }
}
