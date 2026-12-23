//! The routes of the history. Node-RED does not have them. When the history is off, they answer
//! HTTP 404, as a runtime without them: the App then shows how to turn it on.

use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;

use super::{Recorder, RerunError, Status};
use crate::runtime::engine::Engine;
use crate::runtime::model::ElementId;
use crate::web::StaticWebHandler;
use crate::web::web_state_trait::WebStateCore;

type State = Extension<Arc<dyn WebStateCore + Send + Sync>>;

/// The executions of one answer.
const MAX_LIST: usize = 1000;

fn error(status: StatusCode, code: &str, message: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "code": code, "message": message.to_string() }))).into_response()
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "not_found", RerunError::NotFound)
}

async fn recorder(state: &State) -> Option<(Arc<Engine>, Arc<Recorder>)> {
    let engine = state.engine().read().await.clone()?;
    let recorder = engine.executions()?.clone();
    Some((engine, recorder))
}

/// Read the files outside of the threads of the flows.
async fn read<T: Send + 'static>(work: impl FnOnce() -> crate::Result<T> + Send + 'static) -> crate::Result<T> {
    tokio::task::spawn_blocking(work).await?
}

fn unexpected(e: anyhow::Error) -> Response {
    error(StatusCode::INTERNAL_SERVER_ERROR, "unexpected_error", format!("{e:#}"))
}

#[derive(Deserialize)]
struct Filter {
    flow: Option<ElementId>,
    status: Option<Status>,
    limit: Option<usize>,
}

async fn list(state: State, Query(filter): Query<Filter>) -> Response {
    let Some((_, recorder)) = recorder(&state).await else { return not_found() };
    let dropped = recorder.dropped();
    let limit = filter.limit.unwrap_or(100).min(MAX_LIST);
    match read(move || recorder.list(filter.flow, filter.status, limit)).await {
        Ok(executions) => Json(json!({ "executions": executions, "dropped": dropped })).into_response(),
        Err(e) => unexpected(e),
    }
}

async fn get(state: State, Path(id): Path<String>) -> Response {
    let (Some((_, recorder)), Ok(id)) = (recorder(&state).await, id.parse()) else { return not_found() };
    match read(move || recorder.get(id)).await {
        Ok(Some(execution)) => Json(execution).into_response(),
        Ok(None) => not_found(),
        Err(e) => unexpected(e),
    }
}

async fn run(state: State, Path(id): Path<String>) -> Response {
    let (Some((engine, _)), Ok(id)) = (recorder(&state).await, id.parse()) else { return not_found() };
    match engine.rerun_execution(id).await {
        Ok(id) => Json(json!({ "id": id })).into_response(),
        Err(RerunError::NotFound) => not_found(),
        Err(e) => {
            let (status, code) = match &e {
                RerunError::Running => (StatusCode::CONFLICT, "running"),
                RerunError::Blocked(_) => (StatusCode::CONFLICT, "blocked"),
                RerunError::NoNode => (StatusCode::CONFLICT, "no_node"),
                RerunError::Stopped => (StatusCode::CONFLICT, "stopped"),
                RerunError::NotRecorded => (StatusCode::CONFLICT, "not_recorded"),
                RerunError::NotFound | RerunError::Read(_) => (StatusCode::INTERNAL_SERVER_ERROR, "unexpected_error"),
            };
            error(status, code, e)
        }
    }
}

inventory::submit! {
    StaticWebHandler { type_: "/executions", router: || axum::routing::get(list), permission: "executions.read" }
}
inventory::submit! {
    StaticWebHandler { type_: "/executions/{id}", router: || axum::routing::get(get), permission: "executions.read" }
}
inventory::submit! {
    StaticWebHandler { type_: "/executions/{id}/run", router: || axum::routing::post(run), permission: "executions.write" }
}
