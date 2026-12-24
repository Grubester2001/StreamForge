//! The colours of the app's own pages (the Settings window, the Jellyfin
//! pages): dark by default, or light, dark blue or gray, picked under
//! Settings… → Appearance.
//!
//! Every page carries all four themes as CSS variables ([`CSS`]) and picks
//! one with the `data-theme` attribute of its `<html>` element ([`fill`]).
//! A change reaches the pages already open by setting that attribute
//! ([`apply_js`]): reloading them could send a form again. The theme in use
//! is kept process-wide ([`set_current`]) because the page handlers have no
//! access to the app's config.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

/// A colour theme for the app's pages. Saved as `"dark"`, `"light"`,
/// `"dark-blue"` or `"gray"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageTheme {
    /// Near-black, like the sites' own dark themes.
    #[default]
    Dark,
    /// Dark text on white.
    Light,
    /// Dark, tinted blue.
    DarkBlue,
    /// Mid gray, softer than the dark theme.
    Gray,
}

impl PageTheme {
    /// Every theme, in menu order.
    pub const ALL: [PageTheme; 4] = [
        PageTheme::Dark,
        PageTheme::Light,
        PageTheme::DarkBlue,
        PageTheme::Gray,
    ];

    /// The menu entry's label.
    pub fn label(self) -> &'static str {
        match self {
            PageTheme::Dark => "Dark",
            PageTheme::Light => "Light",
            PageTheme::DarkBlue => "Dark blue",
            PageTheme::Gray => "Gray",
        }
    }

    /// The value of the pages' `data-theme` attribute, as [`CSS`] names it.
    pub fn attribute(self) -> &'static str {
        match self {
            PageTheme::Dark => "dark",
            PageTheme::Light => "light",
            PageTheme::DarkBlue => "dark-blue",
            PageTheme::Gray => "gray",
        }
    }
}

/// The four themes' colours as CSS variables, for the top of each page's
/// `<style>`. The pages use only these variables for colour.
pub const CSS: &str = "
  :root, :root[data-theme=dark] { color-scheme: dark;
    --bg: #0f0f0f; --fg: #e8e8e8; --muted: #b5b5b5; --faint: #9a9a9a;
    --card: #1c1c1c; --card-border: #2c2c2c; --input: #1c1c1c; --input-border: #3a3a3a;
    --accent: #00a4dc; --accent-hover: #0090c2; --on-accent: #fff;
    --secondary: #333; --secondary-hover: #444; --on-secondary: #fff;
    --error-bg: #3a1d1d; --error-fg: #ffb4b4; --notice-bg: #13303b; --notice-fg: #cdeaf5; }
  :root[data-theme=light] { color-scheme: light;
    --bg: #f5f5f5; --fg: #1a1a1a; --muted: #4a4a4a; --faint: #6b6b6b;
    --card: #fff; --card-border: #dcdcdc; --input: #fff; --input-border: #b8b8b8;
    --accent: #0074a6; --accent-hover: #00618b; --on-accent: #fff;
    --secondary: #e4e4e4; --secondary-hover: #d6d6d6; --on-secondary: #1a1a1a;
    --error-bg: #fde8e8; --error-fg: #9b1c1c; --notice-bg: #e0f1f9; --notice-fg: #0b4a63; }
  :root[data-theme=dark-blue] { color-scheme: dark;
    --bg: #0d1b2a; --fg: #e3ecf5; --muted: #a9bccf; --faint: #8299b0;
    --card: #15283c; --card-border: #22384f; --input: #102236; --input-border: #2f4a66;
    --accent: #3a9fe0; --accent-hover: #2b8ccc; --on-accent: #fff;
    --secondary: #22384f; --secondary-hover: #2c4763; --on-secondary: #fff;
    --error-bg: #3a1d26; --error-fg: #ffb4c0; --notice-bg: #12344d; --notice-fg: #cde6f7; }
  :root[data-theme=gray] { color-scheme: dark;
    --bg: #2b2b2b; --fg: #ececec; --muted: #c4c4c4; --faint: #a3a3a3;
    --card: #363636; --card-border: #454545; --input: #303030; --input-border: #585858;
    --accent: #00a4dc; --accent-hover: #0090c2; --on-accent: #fff;
    --secondary: #4a4a4a; --secondary-hover: #575757; --on-secondary: #fff;
    --error-bg: #4a2a2a; --error-fg: #ffb4b4; --notice-bg: #23404b; --notice-fg: #cdeaf5; }
";

/// The theme in use, as its index in [`PageTheme::ALL`]. An atomic needs
/// no lock: pages read it while the app may set it.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Make `theme` the one new pages get.
///
/// # Arguments
///
/// * `theme` - config.json's `options.pageTheme`.
pub fn set_current(theme: PageTheme) {
    let index = PageTheme::ALL
        .iter()
        .position(|&each| each == theme)
        .unwrap_or_default();
    // `as` cannot overflow: there are four themes.
    CURRENT.store(index as u8, Ordering::Relaxed);
}

/// The theme new pages get.
pub fn current() -> PageTheme {
    PageTheme::ALL
        .get(usize::from(CURRENT.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// `html` with its theme placeholders filled: `{{THEME_CSS}}` with [`CSS`]
/// and `{{THEME}}` with the current theme's attribute value. Call it
/// before any typed text goes in, so typed text cannot fill a placeholder.
///
/// # Arguments
///
/// * `html` - A page template.
///
/// # Examples
///
/// ```
/// use streamforge::page_theme::fill;
///
/// let html = fill("<html data-theme=\"{{THEME}}\"><style>{{THEME_CSS}}</style>");
/// assert!(html.starts_with("<html data-theme=\"dark\">"));
/// ```
pub fn fill(html: &str) -> String {
    html.replace("{{THEME_CSS}}", CSS)
        .replace("{{THEME}}", current().attribute())
}

/// JavaScript that switches an open app page to `theme`.
///
/// # Arguments
///
/// * `theme` - The theme to show.
pub fn apply_js(theme: PageTheme) -> String {
    format!(
        "document.documentElement.dataset.theme = '{}';",
        theme.attribute()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_its_css_and_round_trips_through_the_registry() {
        for theme in PageTheme::ALL {
            assert!(CSS.contains(&format!("data-theme={}]", theme.attribute())));
            set_current(theme);
            assert_eq!(current(), theme);
        }
        set_current(PageTheme::Dark);
    }

    #[test]
    fn every_theme_sets_the_same_variables() {
        let blocks: Vec<Vec<&str>> = CSS
            .split('}')
            .filter(|block| block.contains("--bg"))
            .map(|block| {
                let mut names: Vec<&str> = block
                    .split(';')
                    .filter_map(|decl| decl.trim().split_once(':').map(|(name, _)| name))
                    .filter(|name| name.starts_with("--"))
                    .collect();
                names.sort_unstable();
                names
            })
            .collect();

        assert_eq!(blocks.len(), PageTheme::ALL.len());
        assert!(blocks.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn saved_as_kebab_case() {
        assert_eq!(
            serde_json::to_string(&PageTheme::DarkBlue).expect("serialises"),
            "\"dark-blue\""
        );
    }
}
