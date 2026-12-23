//! Colour theme, as in pnex-rust: `data-theme` on `<html>` switches the CSS
//! variables of `style/dark.css`. `Auto` follows the OS and keeps listening
//! to it. The choice is kept in localStorage, or in the settings of the desktop
//! application.

const KEY: &str = "pnex-flow.theme";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Theme {
    Auto,
    Light,
    Dark,
}

impl Theme {
    pub fn key(self) -> &'static str {
        match self {
            Theme::Auto => "auto",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    fn from_key(key: &str) -> Theme {
        match key {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::Auto,
        }
    }

    /// The next choice of the switch.
    pub fn next(self) -> Theme {
        match self {
            Theme::Auto => Theme::Light,
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Auto,
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The stored choice, `Auto` when there is none.
pub fn stored() -> Theme {
    #[cfg(target_arch = "wasm32")]
    let key = storage().and_then(|s| s.get_item(KEY).ok()?).unwrap_or_default();
    #[cfg(not(target_arch = "wasm32"))]
    let key = crate::native::get_item(KEY).unwrap_or_default();
    Theme::from_key(&key)
}

/// Applies a choice now and remembers it for the next visit.
pub fn apply(theme: Theme) {
    let pref = theme.key();
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = storage() {
        let _ = s.set_item(KEY, pref);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if stored() != theme {
        crate::native::set_item(KEY, Some(pref));
    }
    let _ = dioxus::document::eval(&format!(
        "(function(p){{var m=window.matchMedia('(prefers-color-scheme: dark)');\
         var f=function(){{document.documentElement.setAttribute('data-theme',\
         p==='dark'||(p==='auto'&&m.matches)?'dark':'light');}};\
         if(window.__pnexTheme){{m.removeEventListener('change',window.__pnexTheme);}}\
         window.__pnexTheme=p==='auto'?f:null;if(p==='auto'){{m.addEventListener('change',f);}}f();}})('{pref}')"
    ));
}

#[cfg(test)]
mod tests {
    use super::Theme;

    #[test]
    fn the_switch_visits_each_theme_and_keys_round_trip() {
        let mut theme = Theme::Auto;
        for expected in [Theme::Light, Theme::Dark, Theme::Auto] {
            theme = theme.next();
            assert_eq!(theme, expected);
            assert_eq!(Theme::from_key(theme.key()), theme);
        }
        assert_eq!(Theme::from_key("rainbow"), Theme::Auto);
    }
}
