//! The session of `adminAuth`. The token is where the Editor keeps it, so one login is for both.

use crate::components::ui;
use crate::pages::EditorLink;
use crate::{api, components::icons};
use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

/// Set when the runtime refused a request: `Login` is on the page.
pub static ASKED: GlobalSignal<bool> = Signal::global(|| false);
/// Changes at each login. A page that failed to load reads it, to load again.
pub static SESSION: GlobalSignal<u32> = Signal::global(|| 0);
/// The desktop application draws all its pages again when it changes: it cannot load its page again.
pub static PAGE: GlobalSignal<u32> = Signal::global(|| 0);

/// The key of the Editor in localStorage: it has the path of the Editor.
pub fn key() -> String {
    format!("auth-tokens{}", api::root().replace('/', "-"))
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

pub fn token() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        access_token(&storage()?.get_item(&key()).ok()??)
    }
    #[cfg(not(target_arch = "wasm32"))]
    access_token(&crate::native::get_item(&key())?)
}

/// The token in the answer of `POST /auth/token`.
fn access_token(answer: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    answer["access_token"].as_str().map(str::to_owned)
}

/// Keeps the answer of `POST /auth/token`. `None` removes it.
fn store(answer: Option<&Value>) {
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = storage() {
        let _ = match answer {
            Some(answer) => s.set_item(&key(), &answer.to_string()),
            None => s.remove_item(&key()),
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::native::set_item(&key(), answer.map(Value::to_string).as_deref());
}

/// Ends the session, then loads the page again so that no data stays on it.
pub async fn logout() -> Result<(), String> {
    let redirect = match token() {
        Some(token) => api::revoke(&token).await?,
        None => None,
    };
    store(None);
    #[cfg(target_arch = "wasm32")]
    if let Some(window) = web_sys::window() {
        let _ = match redirect {
            Some(url) => window.location().set_href(&url),
            None => window.location().reload(),
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::pages::editor::discard();
        *PAGE.write() += 1;
        if let Some(url) = redirect {
            crate::native::open_url(&url)?;
        }
    }
    Ok(())
}

/// The login form, over the page: an edit that is not deployed stays under it.
#[component]
pub fn Login() -> Element {
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut sending = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    // Another kind of login is not in the App.
    let kind = use_resource(api::login_kind);
    let known = !matches!(&*kind.read(), Some(Ok(kind)) if kind != "credentials");
    let submit = move |e: FormEvent| async move {
        e.prevent_default();
        if sending() {
            return;
        }
        sending.set(true);
        error.set(None);
        let answer = api::login(&username.peek(), &password.peek()).await;
        sending.set(false);
        match answer {
            Ok(answer) => {
                store(Some(&answer));
                *ASKED.write() = false;
                *SESSION.write() += 1;
            }
            Err(api::LoginError::Refused) => error.set(Some(t!("login-refused"))),
            Err(api::LoginError::TooMany) => error.set(Some(t!("login-too-many"))),
            Err(api::LoginError::Other(detail)) => error.set(Some(t!("state-error", detail : detail))),
        }
    };
    rsx! {
        div { class: "fixed inset-0 z-50 flex items-center justify-center bg-ground/80 p-4 font-sans text-ink",
            form {
                class: "{ui::PANEL} flex w-full max-w-sm flex-col gap-4 p-6 shadow-xl",
                role: "dialog",
                aria_modal: "true",
                aria_labelledby: "login-title",
                onsubmit: submit,
                onkeydown: move |e| {
                    if e.key() == Key::Named(NamedKey::Escape) {
                        *ASKED.write() = false;
                    }
                },
                div { class: "flex items-center justify-between",
                    h2 { id: "login-title", class: "text-lg font-semibold", {t!("login-title")} }
                    button {
                        class: "rounded-md p-1.5 text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                        r#type: "button",
                        title: t!("editor-close"),
                        aria_label: t!("editor-close"),
                        onclick: move |_| *ASKED.write() = false,
                        icons::X { class: "h-4 w-4" }
                    }
                }
                if known {
                    div {
                        label { class: ui::FIELD_LABEL, r#for: "login-username", {t!("login-username")} }
                        input {
                            id: "login-username",
                            class: ui::INPUT,
                            autocomplete: "username",
                            // `autofocus` works one time for each page only.
                            onmounted: move |e| async move {
                                let _ = e.set_focus(true).await;
                            },
                            required: true,
                            value: "{username}",
                            oninput: move |e| username.set(e.value()),
                        }
                    }
                    div {
                        label { class: ui::FIELD_LABEL, r#for: "login-password", {t!("login-password")} }
                        input {
                            id: "login-password",
                            class: ui::INPUT,
                            r#type: "password",
                            autocomplete: "current-password",
                            required: true,
                            value: "{password}",
                            oninput: move |e| password.set(e.value()),
                        }
                    }
                    if let Some(error) = error() {
                        p { class: ui::FIELD_ERROR, role: "alert", "{error}" }
                    }
                    button { class: ui::BTN_PRIMARY, r#type: "submit", disabled: sending(), {t!("login-submit")} }
                } else {
                    p { class: "text-sm text-slate", {t!("login-editor")} }
                    EditorLink { class: ui::BTN_PRIMARY, {t!("nav-editor")} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::access_token;

    #[test]
    fn reads_the_token_of_the_editor() {
        let answer = r#"{"access_token": "t", "expires_in": 604800, "token_type": "Bearer"}"#;
        assert_eq!(access_token(answer).as_deref(), Some("t"));
        assert_eq!(access_token("null"), None);
        assert_eq!(access_token("{"), None);
    }
}
