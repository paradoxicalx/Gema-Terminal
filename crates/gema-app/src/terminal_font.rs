//! The font that draws the terminal, chosen from the list in Settings.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use iced::advanced::graphics::text::{cosmic_text, font_system, to_attributes};
use iced::font::{Style, Weight};
use iced::Font;

/// Families that Settings offers when they are installed. The first one ships with the app.
pub const PRESET_FAMILIES: [&str; 10] = [
    BUNDLED_FAMILY,
    "Menlo",
    "Consolas",
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Fira Code",
    "Source Code Pro",
    "Ubuntu Mono",
    "DejaVu Sans Mono",
];

const BUNDLED_FAMILY: &str = "Noto Sans Mono";
/// Cell width of the bundled font. A constant, because the app starts before Iced loads that font.
const BUNDLED_ADVANCE: f32 = 0.6;
const BUNDLED_STYLES: [Font; 4] = {
    let regular = Font::MONOSPACE;
    let bold = Font {
        weight: Weight::Bold,
        ..regular
    };
    let italic = Font {
        style: Style::Italic,
        ..regular
    };
    let bold_italic = Font {
        style: Style::Italic,
        ..bold
    };
    [regular, bold, italic, bold_italic]
};

/// A fixed-width font and the width of its cells.
#[derive(Clone)]
pub struct TerminalFont {
    name: &'static str,
    /// Cell width relative to the font size.
    advance: f32,
    /// Regular, bold, italic, bold italic.
    styles: [Font; 4],
    /// Tells which characters the font has. `None` for the bundled font.
    face: Option<Arc<cosmic_text::Font>>,
}

impl TerminalFont {
    pub fn bundled() -> Self {
        Self {
            name: BUNDLED_FAMILY,
            advance: BUNDLED_ADVANCE,
            styles: BUNDLED_STYLES,
            face: None,
        }
    }

    /// The first usable family of a CSS-like list, or else the bundled font.
    pub fn from_setting(list: &str) -> Self {
        for family in parse_families(list) {
            if ["monospace", BUNDLED_FAMILY]
                .iter()
                .any(|bundled| bundled.eq_ignore_ascii_case(&family))
            {
                break;
            }
            if let Some(font) = Self::installed(&family) {
                return font;
            }
        }
        Self::bundled()
    }

    /// `None` when the family is not installed, has no file for normal text or is not fixed-width.
    fn installed(family: &str) -> Option<Self> {
        let mut system = font_system().write().ok()?;
        let system = system.raw();
        // cosmic-text compares names exactly, so take the spelling of the font itself.
        let name = system
            .db()
            .faces()
            .flat_map(|face| &face.families)
            .find(|(name, _)| name.eq_ignore_ascii_case(family))
            .map(|(name, _)| intern(name))?;
        let styled = |weight, style| Font {
            weight,
            style,
            ..Font::with_name(name)
        };

        // Some families have no Regular file, such as Inconsolata in Debian and Ubuntu.
        let (weight, (advance, face)) = [Weight::Normal, Weight::Medium, Weight::Light]
            .into_iter()
            .find_map(|weight| {
                let measured = measure(system, styled(weight, Style::Normal), name)?;
                Some((weight, measured))
            })?;
        let regular = styled(weight, Style::Normal);
        // Without a file of exactly this weight, cosmic-text would take any other family.
        // Letters of another width would leave the grid.
        let mut or = |font: Font, instead: Font| match measure(system, font, name) {
            Some((width, _)) if same_width(width, advance) => font,
            _ => instead,
        };
        let bold = or(styled(Weight::Bold, Style::Normal), regular);
        let italic = or(styled(weight, Style::Italic), regular);
        let bold_italic = or(styled(Weight::Bold, Style::Italic), bold);
        Some(Self {
            name,
            advance,
            styles: [regular, bold, italic, bold_italic],
            face: Some(face),
        })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn regular(&self) -> Font {
        self.styles[0]
    }

    /// The font for a character. The bundled font steps in for characters that the chosen
    /// one lacks, because cosmic-text could pick any symbol font for them.
    pub fn font_for(&self, ch: char, bold: bool, italic: bool) -> Font {
        let lacks = |face: &Arc<cosmic_text::Font>| face.as_swash().charmap().map(ch) == 0;
        let styles = if !ch.is_ascii() && self.face.as_ref().is_some_and(lacks) {
            &BUNDLED_STYLES
        } else {
            &self.styles
        };
        styles[usize::from(bold) + 2 * usize::from(italic)]
    }

    pub fn cell_width(&self, font_size: f32) -> f32 {
        font_size * self.advance
    }
}

/// Cell width of `font` relative to its size, and the file that draws it. `None` when
/// another family would draw it or when its letters differ in width.
fn measure(
    system: &mut cosmic_text::FontSystem,
    font: Font,
    family: &str,
) -> Option<(f32, Arc<cosmic_text::Font>)> {
    const SIZE: f32 = 100.0;
    let attributes = to_attributes(font);
    let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(SIZE, SIZE));
    let shaping = cosmic_text::Shaping::Advanced;
    buffer.set_text(system, "iM0.", &attributes, shaping, None);
    buffer.shape_until_scroll(system, false);

    let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs).collect();
    let first = glyphs.first()?;
    let advance = first.w / SIZE;
    let fits = glyphs.iter().all(|glyph| {
        let face = system.db().face(glyph.font_id);
        face.is_some_and(|face| face.families.iter().any(|(name, _)| name == family))
            && same_width(glyph.w / SIZE, advance)
    });
    let id = first.font_id;
    if !fits || !is_plausible(advance) {
        return None;
    }
    Some((advance, system.get_font(id, attributes.weight)?))
}

/// A broken font could otherwise ask for a terminal with endless columns.
fn is_plausible(advance: f32) -> bool {
    (0.2..=2.0).contains(&advance)
}

fn same_width(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}

/// Iced wants names that live forever. Each one is kept only once.
fn intern(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = names.get(name) {
        return known;
    }
    let name: &'static str = Box::leak(name.into());
    names.insert(name);
    name
}

/// Splits a CSS `font-family` list. Commas inside quotes belong to the name.
fn parse_families(list: &str) -> Vec<String> {
    let mut families = vec![String::new()];
    let mut quote = None;
    for ch in list.chars() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (None, '"' | '\'') => quote = Some(ch),
            (None, ',') => families.push(String::new()),
            _ => families.last_mut().expect("never empty").push(ch),
        }
    }
    families
        .iter()
        .map(|family| family.trim().to_string())
        .filter(|family| !family.is_empty())
        .collect()
}

/// The preset families that can really be used on this computer.
pub fn available_presets() -> &'static [&'static str] {
    static AVAILABLE: OnceLock<Vec<&str>> = OnceLock::new();
    AVAILABLE.get_or_init(|| {
        PRESET_FAMILIES
            .into_iter()
            .filter(|family| TerminalFont::from_setting(family).name() == *family)
            .collect()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use iced::font::Family;

    /// A font with cells of 0.5 em and only a Regular file, whatever the computer has.
    pub fn narrow_font() -> TerminalFont {
        load_test_fonts();
        TerminalFont::from_setting("Gema Test Mono")
    }

    fn load_test_fonts() {
        let mut system = font_system().write().unwrap();
        for bytes in crate::fonts::bundled() {
            system.load_font(bytes);
        }
        for bytes in [
            include_bytes!("../test-fonts/GemaTestMono-Regular.ttf").as_slice(),
            include_bytes!("../test-fonts/GemaTestMedium-Medium.ttf"),
        ] {
            system.load_font(bytes.into());
        }
    }

    #[test]
    fn reads_a_css_font_list() {
        assert_eq!(
            parse_families(r#" Menlo, "DejaVu Sans Mono" ,'Fira, Code',, monospace"#),
            ["Menlo", "DejaVu Sans Mono", "Fira, Code", "monospace"]
        );
        assert!(parse_families(" , \"\" ").is_empty());
        assert_eq!(parse_families("\"Never closed"), ["Never closed"]);
    }

    #[test]
    fn uses_the_first_installed_family() {
        load_test_fonts();
        for list in [
            "Gema Test Mono",
            "No Such Font, gema test mono, monospace",
            // Letters of different widths cannot fill a grid.
            "Open Sans, Gema Test Mono",
        ] {
            let font = TerminalFont::from_setting(list);
            assert_eq!(font.name(), "Gema Test Mono", "{list}");
            assert_eq!(font.regular().family, Family::Name("Gema Test Mono"));
        }
    }

    #[test]
    fn falls_back_to_the_bundled_font() {
        load_test_fonts();
        for list in ["", "No Such Font", "monospace, Gema Test Mono", "Open Sans"] {
            let font = TerminalFont::from_setting(list);
            assert_eq!(font.name(), "Noto Sans Mono", "{list}");
            assert_eq!(font.regular(), Font::MONOSPACE, "{list}");
        }
    }

    #[test]
    fn the_cell_is_as_wide_as_the_letters() {
        let narrow = narrow_font();
        assert!((narrow.cell_width(14.0) - 7.0).abs() < 0.001);
        // No lower limit: letters shrink with the font size and the grid must follow.
        assert!((narrow.cell_width(10.0) - 5.0).abs() < 0.001);
    }

    #[test]
    fn the_constant_width_is_that_of_the_bundled_font() {
        load_test_fonts();
        let measured = TerminalFont::installed(BUNDLED_FAMILY).unwrap();
        assert!((measured.advance - BUNDLED_ADVANCE).abs() < 0.0001);
    }

    #[test]
    fn a_broken_letter_width_is_refused() {
        for advance in [0.0, -0.6, 0.001, 50.0, f32::NAN, f32::INFINITY] {
            assert!(!is_plausible(advance), "{advance}");
        }
        for advance in [0.4, BUNDLED_ADVANCE, 1.0] {
            assert!(is_plausible(advance), "{advance}");
        }
    }

    #[test]
    fn a_missing_bold_file_keeps_the_family() {
        let narrow = narrow_font();
        for (bold, italic) in [(true, false), (false, true), (true, true)] {
            let font = narrow.font_for('M', bold, italic);
            assert_eq!(font.family, Family::Name("Gema Test Mono"));
            assert_eq!(font.weight, Weight::Normal);
        }
    }

    #[test]
    fn a_family_without_a_regular_file_uses_the_nearest_weight() {
        load_test_fonts();
        let font = TerminalFont::from_setting("Gema Test Medium");
        assert_eq!(font.name(), "Gema Test Medium");
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(font.font_for('M', bold, italic).weight, Weight::Medium);
        }
    }

    #[test]
    fn a_bold_file_is_used() {
        load_test_fonts();
        for font in [
            TerminalFont::installed(BUNDLED_FAMILY).unwrap(),
            TerminalFont::bundled(),
        ] {
            assert_eq!(font.font_for('M', false, false).weight, Weight::Normal);
            assert_eq!(font.font_for('M', true, false).weight, Weight::Bold);
            assert_eq!(font.font_for('M', true, true).weight, Weight::Bold);
        }
        assert_eq!(
            TerminalFont::bundled().font_for('M', false, true).style,
            Style::Italic
        );
    }

    #[test]
    fn the_bundled_font_draws_characters_that_the_chosen_font_lacks() {
        let narrow = narrow_font();
        assert_eq!(narrow.font_for('┌', false, false), Font::MONOSPACE);
        assert_eq!(narrow.font_for('┌', true, false).weight, Weight::Bold);
        assert_eq!(narrow.font_for('M', false, false), narrow.regular());
    }

    #[test]
    fn presets_are_only_fonts_that_work_here() {
        load_test_fonts();
        let presets = available_presets();
        assert_eq!(presets.first(), Some(&"Noto Sans Mono"));
        for family in presets {
            assert_eq!(TerminalFont::from_setting(family).name(), *family);
        }
        for family in PRESET_FAMILIES {
            let works = TerminalFont::from_setting(family).name() == family;
            assert_eq!(presets.contains(&family), works, "{family}");
        }
    }
}
