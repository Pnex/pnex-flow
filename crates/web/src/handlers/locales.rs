//! `GET /locales/*namespace` (upstream `editor-api/lib/editor/locales.js`): the message catalog of
//! a namespace in the `lng` language, or in its primary tag. An unknown catalog is `{}`.

use std::collections::HashMap;
use std::path::Path as StdPath;
use std::sync::Arc;

use axum::{
    Extension,
    extract::{Path, Query},
    response::Json,
};
use pnex_flow_core::web::StaticNodeLocale;
use serde_json::{Value, json};

use crate::handlers::WebState;

/// Upstream: a BCP 47 tag, `language[-Script][-REGION]` (`en`, `en-US`, `zh-Hant-TW`, `es-419`).
fn is_language_tag(lang: &str) -> bool {
    let alpha = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let mut parts = lang.split('-').peekable();
    let language = parts.next().unwrap_or_default();
    parts.next_if(|s| s.len() == 4 && alpha(s));
    parts.next_if(|r| r.len() == 2 && alpha(r) || r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit()));
    matches!(language.len(), 2 | 3) && alpha(language) && parts.next().is_none()
}

async fn read_json(path: &StdPath) -> Option<Value> {
    serde_json::from_str(&tokio::fs::read_to_string(path).await.ok()?).ok()
}

/// The catalog of `namespace` in exactly `lang`, if the language has it.
async fn catalog(static_dir: &StdPath, namespace: &str, lang: &str) -> Option<Value> {
    let dir = static_dir.join("locales").join(lang);
    match namespace {
        // The core nodes, with the namespaces the node plug-ins add to it.
        "node-red" => {
            let mut messages = read_json(&dir.join("messages.json")).await?;
            for provider in inventory::iter::<StaticNodeLocale> {
                for fallback in [lang, "en-US"] {
                    let path = static_dir.join("locales").join(fallback).join(provider.relative_path);
                    if let Some(locale) = read_json(&path).await
                        && let Some(ns) = locale.get(provider.namespace)
                    {
                        messages[provider.namespace] = ns.clone();
                        break;
                    }
                }
            }
            Some(messages)
        }
        "editor" | "jsonata" | "infotips" => read_json(&dir.join(format!("{namespace}.json"))).await,
        // The catalog of a node module.
        module => {
            for provider in inventory::iter::<StaticNodeLocale> {
                if provider.relative_path.starts_with(&format!("{module}/"))
                    && let Some(locale) = read_json(&dir.join(provider.relative_path)).await
                {
                    return Some(locale);
                }
            }
            None
        }
    }
}

/// `GET /locales/*namespace`
pub async fn get_locale(
    Extension(state): Extension<Arc<WebState>>,
    Path(namespace): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let namespace = namespace.trim_end_matches('/');
    let namespace = namespace.strip_suffix(".json").unwrap_or(namespace);
    let lang = params.get("lng").map_or("en-US", String::as_str);
    if !is_language_tag(lang) {
        return Json(json!({}));
    }
    if let Some(found) = catalog(&state.static_dir, namespace, lang).await {
        return Json(found);
    }
    if let Some((primary, _)) = lang.split_once('-')
        && let Some(found) = catalog(&state.static_dir, namespace, primary).await
    {
        return Json(found);
    }
    Json(json!({}))
}

#[cfg(test)]
mod tests {
    use super::is_language_tag;

    #[test]
    fn language_tags_as_upstream() {
        for lang in ["en", "en-US", "zh-Hant-TW", "zh-Hant", "es-419", "EN-us", "fil"] {
            assert!(is_language_tag(lang), "{lang}");
        }
        for lang in
            ["", "e", "en-", "-US", "en-US-x", "engl", "en=US", "*", "..", "en/../x", "constructor", "__proto__"]
        {
            assert!(!is_language_tag(lang), "{lang}");
        }
    }
}
