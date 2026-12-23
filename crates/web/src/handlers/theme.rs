//! The editor theme (upstream `editor-api/lib/editor/theme.js`): the `GET /theme` context, the
//! theme part of `GET /settings`, the editor page and the theme files under `/theme/`.
//!
//! Theme plugins (`editorTheme.theme`) are Node.js modules that register with
//! `RED.plugins.registerPlugin`: PNeX Flow has no theme plugin, so the theme list is empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{OriginalUri, Path as UrlPath};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::{Value, json};

use crate::handlers::WebState;
use crate::red_settings::RedSettings;

/// The resolved theme: what `theme.app()` and `theme.context()` give upstream.
#[derive(Debug, Clone, Default)]
pub struct Theme {
    pub context: Value,
    pub settings: Value,
    /// The theme files: their URL under `/theme` and their path.
    pub files: HashMap<String, PathBuf>,
}

impl Theme {
    pub fn new(settings: &RedSettings) -> Self {
        // D3: the product name is PNeX Flow, never Node-RED.
        let mut context = json!({
            "page": {
                "title": "PNeX Flow",
                "favicon": "favicon.ico",
                "tabicon": {"icon": "red/images/node-red-icon-black.svg", "colour": "#8f0000"}
            },
            "header": {"title": "PNeX Flow", "image": "red/images/node-red.svg"},
            "asset": {"red": "red/red.min.js", "main": "red/main.min.js", "vendorMonaco": "", "vendorAce": ""}
        });
        if std::env::var("NODE_ENV").as_deref() == Ok("development") {
            context["asset"]["red"] = "red/red.js".into();
            context["asset"]["main"] = "red/main.js".into();
        }
        match settings.code_editor_lib() {
            "monaco" => context["asset"]["vendorMonaco"] = "vendor/monaco/monaco-bootstrap.js".into(),
            "ace" => context["asset"]["vendorAce"] = "vendor/ace/ace-bootstrap.js".into(),
            _ => {}
        }

        let theme = settings.editor_theme();
        let mut files = HashMap::new();
        let mut serve = |dir: &str, file: &Value| -> Option<String> {
            let path = PathBuf::from(file.as_str()?);
            // Upstream `serveFile`: a file that does not exist is not served.
            std::fs::metadata(&path).ok()?;
            let url = format!("{dir}{}", path.file_name()?.to_string_lossy());
            files.insert(url.clone(), path);
            Some(format!("theme{url}"))
        };
        let mut serve_all = |dir: &str, value: Option<&Value>| -> Vec<Value> {
            let list = match value {
                Some(Value::Array(list)) => list.clone(),
                Some(Value::Null) | None => vec![],
                Some(one) => vec![one.clone()],
            };
            list.iter().filter_map(|f| serve(dir, f)).map(Value::String).collect()
        };

        let mut theme_settings = json!({});
        if let Some(page) = theme.get("page").filter(|p| p.is_object()) {
            context["page"]["css"] = Value::Array(serve_all("/css/", page.get("css")));
            context["page"]["scripts"] = Value::Array(serve_all("/scripts/", page.get("scripts")));
            if let Some(url) = page.get("favicon").and_then(|f| serve_all("/favicon/", Some(f)).pop()) {
                context["page"]["favicon"] = url;
            }
            if let Some(tabicon) = page.get("tabicon") {
                let icon = tabicon.get("icon").unwrap_or(tabicon);
                if let Some(url) = serve_all("/tabicon/", Some(icon)).pop() {
                    context["page"]["tabicon"]["icon"] = url;
                }
                if let Some(colour) = tabicon.get("colour") {
                    context["page"]["tabicon"]["colour"] = colour.clone();
                }
            }
            if let Some(title) = page.get("title").filter(|t| truthy(t)) {
                context["page"]["title"] = title.clone();
            }
        }
        if let Some(header) = theme.get("header").filter(|h| h.is_object()) {
            if let Some(title) = header.get("title").filter(|t| truthy(t)) {
                context["header"]["title"] = title.clone();
            }
            if let Some(url) = header.get("url") {
                context["header"]["url"] = url.clone();
            }
            if let Some(image) = header.get("image") {
                if truthy(image) {
                    if let Some(url) = serve_all("/header/", Some(image)).pop() {
                        context["header"]["image"] = url;
                    }
                } else {
                    context["header"]["image"] = Value::Null;
                }
            }
        }
        if let Some(deploy) = theme.get("deployButton").filter(|d| d.is_object()) {
            let mut button = json!({});
            if let Some(label) = deploy.get("label").filter(|l| truthy(l)) {
                button["label"] = label.clone();
            }
            if deploy.get("type").and_then(Value::as_str) == Some("simple") {
                button["type"] = "simple".into();
                if let Some(url) =
                    deploy.get("icon").filter(|i| truthy(i)).and_then(|i| serve_all("/deploy/", Some(i)).pop())
                {
                    button["icon"] = url;
                }
            }
            theme_settings["deployButton"] = button;
        }
        if let Some(user_menu) = theme.get("userMenu") {
            theme_settings["userMenu"] = user_menu.clone();
        }
        if let Some(login) = theme.get("login").filter(|l| l.is_object()) {
            let mut login_context = json!({});
            if let Some(url) =
                login.get("image").filter(|i| truthy(i)).and_then(|i| serve_all("/login/", Some(i)).pop())
            {
                login_context["image"] = url;
            }
            for key in ["message", "button"] {
                if let Some(value) = login.get(key).filter(|v| truthy(v)) {
                    login_context[key] = value.clone();
                }
            }
            if login_context.as_object().is_some_and(|o| !o.is_empty()) {
                context["login"] = login_context;
            }
        }
        for key in ["menu", "palette", "projects", "multiplayer", "keymap", "tours"] {
            if let Some(value) = theme.get(key) {
                theme_settings[key] = value.clone();
            }
        }
        if let Some(categories) = theme_settings.pointer("/palette/categories").filter(|c| c.is_array()).cloned() {
            theme_settings["palette"]["categories"] = json!({ "order": categories });
        }
        if let Some(name) = theme.get("theme").filter(|t| truthy(t)) {
            theme_settings["theme"] = name.clone();
        }
        if let Some(help) = theme.get("help") {
            // Upstream copies `help` into `tours` too.
            theme_settings["tours"] = help.clone();
        }
        // The built-in theme of the PNeX Flow editor has a light and a dark scheme.
        theme_settings["schemes"] = theme.get("schemes").cloned().unwrap_or_else(|| json!(["light", "dark"]));

        Self { context, settings: theme_settings, files }
    }
}

/// JavaScript truthiness of a settings value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

/// `GET /theme`: the theme context, with the theme plugins (none in PNeX Flow).
pub async fn get_theme(Extension(state): Extension<Arc<WebState>>) -> Json<Value> {
    let mut context = state.theme.context.clone();
    context["themes"] = json!([]);
    Json(context)
}

/// `GET /theme/*`: a file that `editorTheme` names.
pub async fn get_theme_file(Extension(state): Extension<Arc<WebState>>, UrlPath(path): UrlPath<String>) -> Response {
    match state.theme.files.get(&format!("/{path}")) {
        Some(file) => match tokio::fs::read(file).await {
            Ok(content) => ([(header::CONTENT_TYPE, mime_of(file))], content).into_response(),
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        },
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The MIME type of a file, from its extension.
pub fn mime_of(path: &Path) -> String {
    mime_guess::from_path(path).first_or_octet_stream().essence_str().to_owned()
}

pub(crate) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// `GET /` (upstream `ui.ensureSlash` and `ui.editor`): redirect to the root with a slash, then
/// render the editor page (upstream `index.mst`) with the theme context.
/// The App is the default editor (D35): `/` opens it when the build has it. A query, such as
/// `/?editor` or the `access_token` of a login, opens the Node-RED editor. Its client needs the path `/`.
pub async fn get_editor_index(Extension(state): Extension<Arc<WebState>>, OriginalUri(uri): OriginalUri) -> Response {
    // Upstream `ensureRuntimeStarted`.
    if state.engine.read().await.is_none() {
        pnex_flow_core::runtime::red_log::error("PNeX Flow runtime not started");
        return (StatusCode::SERVICE_UNAVAILABLE, "Not started").into_response();
    }
    if !uri.path().ends_with('/') && !uri.path().ends_with("/index.html") {
        let location = match uri.query() {
            Some(query) => format!("{}/?{query}", uri.path()),
            None => format!("{}/", uri.path()),
        };
        // Upstream `res.redirect(301, ...)`.
        return (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, location)]).into_response();
    }
    if uri.path().ends_with('/')
        && uri.query().is_none()
        && tokio::fs::try_exists(state.static_dir.join("app/index.html")).await.unwrap_or(false)
    {
        return (StatusCode::FOUND, [(header::LOCATION, "app/")]).into_response();
    }
    let page = match tokio::fs::read_to_string(state.static_dir.join("index.html")).await {
        Ok(page) => page,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    Html(render_editor(&page, &state.theme.context)).into_response()
}

/// Render `index.mst`: the head of `index.html` (its comment) is kept, the rest comes from the theme.
fn render_editor(page: &str, ctx: &Value) -> String {
    let text = |p: &str| ctx.pointer(p).and_then(Value::as_str).unwrap_or_default().to_owned();
    let list = |p: &str| -> Vec<String> {
        ctx.pointer(p)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .map(str::to_owned)
            .collect()
    };
    let head = page.split("<title>").next().unwrap_or_default();
    let mut html = String::from(head);
    html += &format!("<title>{}</title>\n", escape_html(&text("/page/title")));
    html += &format!("<link rel=\"icon\" type=\"image/png\" href=\"{}\">\n", text("/page/favicon"));
    html += &format!(
        "<link rel=\"mask-icon\" href=\"{}\" color=\"{}\">\n",
        text("/page/tabicon/icon"),
        escape_html(&text("/page/tabicon/colour"))
    );
    for css in [
        "vendor/jquery/css/base/jquery-ui.min.css",
        "vendor/font-awesome/css/font-awesome.min.css",
        "red/style.min.css",
    ] {
        html += &format!("<link rel=\"stylesheet\" href=\"{css}\">\n");
    }
    for css in list("/page/css") {
        html += &format!("<link rel=\"stylesheet\" href=\"{css}\">\n");
    }
    let monaco = text("/asset/vendorMonaco");
    let ace = text("/asset/vendorAce");
    if !monaco.is_empty() {
        html += "<link rel=\"stylesheet\" href=\"vendor/monaco/style.css\">\n";
    }
    html += "</head>\n<body spellcheck=\"false\">\n<div id=\"red-ui-editor\"></div>\n";
    html += "<script src=\"vendor/vendor.js\"></script>\n";
    if !monaco.is_empty() {
        html += &format!("<script id=\"monaco-bootstrap\" src=\"{monaco}\"></script>\n");
    }
    if !ace.is_empty() {
        html += &format!("<script id=\"ace-bootstrap\" src=\"{ace}\"></script>\n");
    }
    html += &format!("<script src=\"{}\"></script>\n", text("/asset/red"));
    html += &format!("<script src=\"{}\"></script>\n", text("/asset/main"));
    for script in list("/page/scripts") {
        html += &format!("<script src=\"{script}\"></script>\n");
    }
    html += "</body>\n</html>\n";
    html
}
