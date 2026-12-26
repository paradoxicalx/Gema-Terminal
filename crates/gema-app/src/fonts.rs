//! Fonts that ship with the app.
//!
//! Iced asks for "Open Sans" and "Noto Sans Mono", which Windows, macOS and many
//! Linux systems do not have. The replacement then has to match the weight exactly
//! and can be any font: Windows drew Medium text with the symbols of Marlett. So
//! every weight in use needs a file of its own; a variable font counts as Regular.

use std::borrow::Cow;

pub fn bundled() -> Vec<Cow<'static, [u8]>> {
    [
        include_bytes!("../assets/fonts/OpenSans-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/OpenSans-Medium.ttf"),
        include_bytes!("../assets/fonts/OpenSans-SemiBold.ttf"),
        include_bytes!("../assets/fonts/OpenSans-Bold.ttf"),
        include_bytes!("../assets/fonts/NotoSansMono-Regular.ttf"),
        include_bytes!("../assets/fonts/NotoSansMono-Bold.ttf"),
    ]
    .map(Cow::Borrowed)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD};
    use iced::advanced::graphics::text::{cosmic_text, font_system, to_attributes};
    use iced::{font, Font};
    use std::collections::BTreeSet;

    /// The family and weight of every font that draws `text`, on this computer.
    fn faces_for(font: Font, text: &str) -> BTreeSet<(String, u16)> {
        let mut system = font_system().write().unwrap();
        for bytes in bundled() {
            system.load_font(bytes);
        }
        let system = system.raw();
        let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(14.0, 18.0));
        buffer.set_text(
            system,
            text,
            &to_attributes(font),
            cosmic_text::Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(system, false);
        buffer
            .layout_runs()
            .flat_map(|run| run.glyphs)
            .map(|glyph| {
                let face = system.db().face(glyph.font_id).unwrap();
                (face.families[0].0.clone(), face.weight.0)
            })
            .collect()
    }

    #[test]
    fn every_weight_in_use_has_its_own_font() {
        let mono_bold = Font {
            weight: font::Weight::Bold,
            ..Font::MONOSPACE
        };
        for (font, family, weight) in [
            (Font::DEFAULT, "Open Sans", 400),
            (FONT_MEDIUM, "Open Sans", 500),
            (FONT_SEMIBOLD, "Open Sans", 600),
            (FONT_BOLD, "Open Sans", 700),
            (Font::MONOSPACE, "Noto Sans Mono", 400),
            (mono_bold, "Noto Sans Mono", 700),
        ] {
            assert_eq!(
                faces_for(font, "Hosts, Terminal 123"),
                BTreeSet::from([(family.to_string(), weight)]),
                "{font:?}"
            );
        }
    }
}
