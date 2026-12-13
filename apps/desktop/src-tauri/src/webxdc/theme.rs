//! "Use the Yappers theme" for Yapps (owner idea, 2026-11-30).
//!
//! Every Yapp gets the app's current look by default (owner decision, 2026-12-06): the look as
//! `--yp-*` custom properties and the colour scheme on its root, set by `webxdc.js` from the
//! prelude and again on every look change (`webxdc.yappers.onThemeChange`), and the base layer
//! `yappers-base.css`, linked before the page's own styles. The base layer sits in the lowest
//! cascade layer (`@layer yappers-base`) under `:where()`, so any rule the Yapp writes wins and a
//! Yapp with its own design keeps it. `[yappers] theme = "app"` adds the full kit
//! (`yappers-theme.css`, the `yp-*` classes) in place of the base layer; `theme = "none"` turns
//! the whole thing off. Nothing is fetched: the values come from the main window, which reads its
//! own resolved tokens.
//!
//! Privacy: a Yapp can read which look and colour scheme the person uses, and the values are
//! the chosen look only: no device, system, account or locale data (see ADR 0069, theme
//! amendment).

use std::collections::BTreeMap;

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::command_error::CommandError;

/// The kit, compiled into the binary and served at `yappers-theme.css`.
pub(crate) const YAPPERS_THEME_CSS: &str = include_str!("yappers-theme.css");

/// The base layer every Yapp gets unless it opts out, served at `yappers-base.css`: the lowest
/// cascade layer, so a Yapp's own rules always win.
pub(crate) const YAPPERS_BASE_CSS: &str = include_str!("yappers-base.css");

/// The `@font-face` rules of the app's bundled fonts, served at `yappers-fonts.css`.
pub(crate) const YAPPERS_FONTS_CSS: &str = include_str!("yappers-fonts.css");

/// Where the bundled font files are served from, under the Yapp's own origin.
pub(crate) const FONTS_DIRECTORY: &str = "yappers-fonts/";

/// The app's bundled fonts (`apps/desktop/src/shared/fonts`): file, the family the app's stacks
/// name, and the bytes, compiled in so nothing is fetched.
const FONTS: &[(&str, &str, &[u8])] = &[
    (
        "inter-latin.woff2",
        "Inter",
        include_bytes!("../../../src/shared/fonts/inter-latin.woff2"),
    ),
    (
        "inter-latin-ext.woff2",
        "Inter",
        include_bytes!("../../../src/shared/fonts/inter-latin-ext.woff2"),
    ),
    (
        "monda-latin.woff2",
        "Monda",
        include_bytes!("../../../src/shared/fonts/monda-latin.woff2"),
    ),
    (
        "monda-latin-ext.woff2",
        "Monda",
        include_bytes!("../../../src/shared/fonts/monda-latin-ext.woff2"),
    ),
    (
        "saira-latin.woff2",
        "Hub Bahnschrift",
        include_bytes!("../../../src/shared/fonts/saira-latin.woff2"),
    ),
    (
        "saira-latin-ext.woff2",
        "Hub Bahnschrift",
        include_bytes!("../../../src/shared/fonts/saira-latin-ext.woff2"),
    ),
    (
        "fira-code-latin.woff2",
        "Fira Code",
        include_bytes!("../../../src/shared/fonts/fira-code-latin.woff2"),
    ),
    (
        "fira-code-latin-ext.woff2",
        "Fira Code",
        include_bytes!("../../../src/shared/fonts/fira-code-latin-ext.woff2"),
    ),
];

/// The bytes of bundled font `file` when the look `theme` names its family in a font stack;
/// `None` for any other file or family, so a themed Yapp gets only the faces its look uses.
pub(crate) fn font_file(theme: Option<&YappTheme>, file: &str) -> Option<&'static [u8]> {
    let theme = theme?;
    let (_, family, bytes) = FONTS.iter().find(|(name, _, _)| *name == file)?;
    let quoted = format!("\"{family}\"");
    ["font-body", "font-heading"]
        .iter()
        .filter_map(|name| theme.vars.get(*name))
        .any(|stack| stack.contains(&quoted))
        .then_some(*bytes)
}

/// The one property set the main window may hand over; anything else is refused.
pub(crate) const THEME_VARS: &[&str] = &[
    "bg",
    "surface",
    "surface-muted",
    "field",
    "interactive",
    "interactive-hover",
    "text",
    "text-secondary",
    "text-muted",
    "accent",
    "accent-hover",
    "accent-soft",
    "on-accent",
    "accent-text",
    "border",
    "border-strong",
    "focus",
    "danger",
    "danger-soft",
    "success",
    "warning",
    "radius-control",
    "radius-panel",
    "radius-pill",
    "font-body",
    "font-heading",
    "control-height",
    "text-size",
    "space-1",
    "space-2",
    "space-3",
    "space-4",
    "space-6",
    "shadow",
];

/// The longest property value kept.
///
/// bound: object -- the shape of one theme value.
const MAX_VALUE_CHARS: usize = 400;

/// The app's look as a themed Yapp sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct YappTheme {
    /// The look's id (`horizon`, `lens`, ...).
    pub(crate) look: String,
    /// `light` or `dark`.
    pub(crate) scheme: String,
    /// `--yp-<name>` values, by `<name>`.
    pub(crate) vars: BTreeMap<String, String>,
}

/// A value is text CSS can only read as a value: no block, rule or escape characters, and no
/// `url(` that could name anything to load.
fn safe_value(value: &str) -> bool {
    value.chars().count() <= MAX_VALUE_CHARS
        && !value.to_ascii_lowercase().contains("url(")
        && !value.chars().any(|character| {
            character.is_control() || matches!(character, '{' | '}' | ';' | '<' | '>' | '\\' | '@')
        })
}

impl YappTheme {
    /// Checks every field against its closed set and shape.
    pub(crate) fn checked(self) -> Result<Self, &'static str> {
        let look_ok = (1..=32).contains(&self.look.len())
            && self
                .look
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !look_ok || !matches!(self.scheme.as_str(), "light" | "dark") {
            return Err("invalid look");
        }
        if self.vars.len() > THEME_VARS.len()
            || !self
                .vars
                .iter()
                .all(|(name, value)| THEME_VARS.contains(&name.as_str()) && safe_value(value))
        {
            return Err("invalid value");
        }
        Ok(self)
    }
}

static THEME: std::sync::Mutex<Option<YappTheme>> = std::sync::Mutex::new(None);

/// The look the main window last handed over, for a themed Yapp that opens now.
pub(crate) fn current() -> Option<YappTheme> {
    THEME.lock_unpoisoned().clone()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SetThemeRequest {
    theme: YappTheme,
}

/// The main window's look changed (or the window started): kept for the next themed Yapp, and
/// handed to the open one at once. A Yapp that did not ask for the theme has no hook to receive it.
#[tauri::command]
pub(crate) async fn webxdc_set_theme(
    app: AppHandle,
    request: SetThemeRequest,
) -> Result<(), CommandError> {
    let theme = request
        .theme
        .checked()
        .map_err(|_| CommandError::from_code("webxdc_invalid_request"))?;
    if THEME.lock_unpoisoned().as_ref() == Some(&theme) {
        return Ok(());
    }
    *THEME.lock_unpoisoned() = Some(theme.clone());
    let sessions = super::slots().clone();
    for (instance, _) in sessions {
        let script = format!(
            "window.__webxdcTheme && window.__webxdcTheme({});",
            super::js::json_for_script(&theme)
        );
        let _ = super::runner::evaluate_in_view(&app, instance, script).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(vars: &[(&str, &str)]) -> YappTheme {
        YappTheme {
            look: "horizon".to_owned(),
            scheme: "dark".to_owned(),
            vars: vars
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn a_theme_carries_only_known_properties_with_plain_values() {
        assert!(
            theme(&[
                ("accent", "rgb(143 209 255)"),
                ("font-body", "\"Segoe UI Variable\", system-ui, sans-serif"),
                ("shadow", "0 8px 18px -10px rgba(0, 0, 0, 0.55)"),
            ])
            .checked()
            .is_ok()
        );
        assert!(theme(&[("evil", "red")]).checked().is_err());
        assert!(
            theme(&[("accent", "red; } body { display: none")])
                .checked()
                .is_err()
        );
        assert!(theme(&[("accent", "</style><script>")]).checked().is_err());
        assert!(theme(&[("accent", "url(\\61 )")]).checked().is_err());
        assert!(theme(&[("bg", "URL(x.png) center")]).checked().is_err());
        assert!(
            theme(&[("bg", "url(yappers-fonts/inter-latin.woff2)")])
                .checked()
                .is_err()
        );
        assert!(
            theme(&[("accent", &"x".repeat(MAX_VALUE_CHARS + 1))])
                .checked()
                .is_err()
        );
        let mut bad_look = theme(&[]);
        bad_look.look = "Horizon!".to_owned();
        assert!(bad_look.checked().is_err());
        let mut bad_scheme = theme(&[]);
        bad_scheme.scheme = "sepia".to_owned();
        assert!(bad_scheme.checked().is_err());
    }

    #[test]
    fn a_themed_yapp_gets_only_the_bundled_faces_its_look_names() {
        let pixel = theme(&[
            (
                "font-body",
                "\"Segoe UI Variable Text\", \"Inter\", system-ui",
            ),
            ("font-heading", "\"Monda\", \"Segoe UI\", sans-serif"),
        ]);
        assert!(
            font_file(Some(&pixel), "monda-latin.woff2")
                .is_some_and(|bytes| bytes.starts_with(b"wOF2"))
        );
        assert!(font_file(Some(&pixel), "inter-latin-ext.woff2").is_some());
        assert!(font_file(Some(&pixel), "saira-latin.woff2").is_none());
        assert!(font_file(Some(&pixel), "fira-code-latin.woff2").is_none());
        assert!(font_file(Some(&pixel), "../fonts.css").is_none());
        assert!(font_file(None, "monda-latin.woff2").is_none());
        // Every face the stylesheet declares is one the host serves, and the other way round.
        for (file, _, _) in FONTS {
            assert!(
                YAPPERS_FONTS_CSS.contains(&format!("url(\"{FONTS_DIRECTORY}{file}\")")),
                "{file}"
            );
        }
        assert_eq!(YAPPERS_FONTS_CSS.matches("url(").count(), FONTS.len());
    }

    #[test]
    fn themed_controls_leave_content_colors_to_the_yapp() {
        let kit = YAPPERS_THEME_CSS
            .split_once("@layer yappers-kit {")
            .unwrap()
            .1;
        assert!(kit.contains(".yp-button[aria-pressed="));
        assert!(!kit.contains("!important"));
        assert!(!kit.contains("filter:"));
    }

    #[test]
    fn the_kit_reads_every_property_it_promises() {
        for name in THEME_VARS {
            assert!(
                YAPPERS_THEME_CSS.contains(&format!("--yp-{name}")),
                "yappers-theme.css never uses --yp-{name}"
            );
        }
        // Nothing in the kit reaches out of the sandbox.
        assert!(!YAPPERS_THEME_CSS.contains("url("));
        assert!(!YAPPERS_THEME_CSS.contains("@import"));
    }
}
