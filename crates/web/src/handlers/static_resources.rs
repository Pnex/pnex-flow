use crate::handlers::WebState;
use axum::Extension;
use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use std::sync::Arc;

/// Handle static core library resources
/// Maps URLs like /core/common/lib/debug/debug-utils.js to static/core/common/lib/debug/debug-utils.js
pub async fn serve_core_lib_resource(
    Extension(state): Extension<Arc<WebState>>,
    Path(resource_path): Path<String>,
) -> impl IntoResponse {
    let static_dir = &state.static_dir;

    let Some(file_path) = super::safe_join(&static_dir.join("core"), &resource_path) else {
        return (StatusCode::FORBIDDEN, "Access denied").into_response();
    };

    serve_static_file(&file_path, &resource_path).await.into_response()
}

/// Handle debug view resources
/// Maps URLs like /debug/view/debug-utils.js to static/core/common/lib/debug/debug-utils.js
pub async fn serve_debug_view_resource(
    Extension(state): Extension<Arc<WebState>>,
    Path(resource_path): Path<String>,
) -> impl IntoResponse {
    let static_dir = &state.static_dir;

    // Map debug/view/* to core/common/lib/debug/*
    let Some(file_path) = super::safe_join(&static_dir.join("core/common/lib/debug"), &resource_path) else {
        return (StatusCode::FORBIDDEN, "Access denied").into_response();
    };

    serve_static_file(&file_path, &resource_path).await.into_response()
}

/// Handle special debug view.html with theme CSS injection
pub async fn serve_debug_view_html(Extension(state): Extension<Arc<WebState>>) -> impl IntoResponse {
    let static_dir = &state.static_dir;

    let file_path = static_dir.join("core/common/lib/debug/view.html");

    match tokio::fs::read_to_string(&file_path).await {
        Ok(content) => {
            let css = state.theme.context["page"]["css"].as_array().cloned().unwrap_or_default();
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, "text/html".parse().unwrap());
            (headers, insert_theme_css(&content, &css)).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "File not found").into_response(),
    }
}

/// Upstream `21-debug.js`: the CSS files of `editorTheme.page.css` in the pop-out debug window.
fn insert_theme_css(content: &str, css: &[serde_json::Value]) -> String {
    let links: String = css
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(|style| format!("<link rel=\"stylesheet\" href=\"../../{style}\">\n"))
        .collect();
    content.replace("<!-- INSERT-THEME-CSS -->", &links)
}

/// Handle debug.js at root path (for main editor)
pub async fn serve_debug_js(Extension(state): Extension<Arc<WebState>>) -> impl IntoResponse {
    let static_dir = &state.static_dir;

    let file_path = static_dir.join("core/common/lib/debug/debug.js");

    match tokio::fs::read(&file_path).await {
        Ok(content) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, "application/javascript".parse().unwrap());
            (headers, content).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "File not found").into_response(),
    }
}

/// Handle debug-utils.js at root path (for main editor)
pub async fn serve_debug_utils_js(Extension(state): Extension<Arc<WebState>>) -> impl IntoResponse {
    let static_dir = &state.static_dir;

    let file_path = static_dir.join("core/common/lib/debug/debug-utils.js");

    match tokio::fs::read(&file_path).await {
        Ok(content) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, "application/javascript".parse().unwrap());
            (headers, content).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "File not found").into_response(),
    }
}

/// Serve a static file with appropriate content type
async fn serve_static_file(file_path: &std::path::Path, resource_path: &str) -> axum::response::Response {
    match tokio::fs::read(file_path).await {
        Ok(content) => {
            let mut headers = HeaderMap::new();

            // Set content type based on file extension
            if resource_path.ends_with(".js") {
                headers.insert(header::CONTENT_TYPE, "application/javascript".parse().unwrap());
            } else if resource_path.ends_with(".html") {
                headers.insert(header::CONTENT_TYPE, "text/html".parse().unwrap());
            } else if resource_path.ends_with(".css") {
                headers.insert(header::CONTENT_TYPE, "text/css".parse().unwrap());
            } else if resource_path.ends_with(".svg") {
                headers.insert(header::CONTENT_TYPE, "image/svg+xml".parse().unwrap());
            } else if resource_path.ends_with(".png") {
                headers.insert(header::CONTENT_TYPE, "image/png".parse().unwrap());
            } else if resource_path.ends_with(".jpg") || resource_path.ends_with(".jpeg") {
                headers.insert(header::CONTENT_TYPE, "image/jpeg".parse().unwrap());
            }

            (headers, content).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "File not found").into_response(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_view_links_the_theme_css() {
        let page = "<head><!-- INSERT-THEME-CSS --></head>";
        let html = super::insert_theme_css(page, &[serde_json::json!("theme/css/a.css")]);
        assert_eq!(html, "<head><link rel=\"stylesheet\" href=\"../../theme/css/a.css\">\n</head>");
    }
}
