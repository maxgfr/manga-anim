//! Local reader: pages with overlaid panels and bubbles, correction of text,
//! speakers and order, voice playback. Listens on 127.0.0.1 only.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use sha2::{Digest, Sha256};

use crate::analysis::PageAnalysis;
use crate::project::Project;

const INDEX: &str = include_str!("index.html");

struct App {
    project: Project,
    /// Held to compare the version of a page and replace it in one go.
    writing: Mutex<()>,
}

type Shared = Arc<App>;

fn err(code: StatusCode, msg: impl ToString) -> Response {
    (code, msg.to_string()).into_response()
}

/// A plain file name, with no path: nothing escapes the project directory.
fn safe_name(name: &str) -> Option<&str> {
    (!name.is_empty() && !name.contains(['/', '\\']) && !name.starts_with('.')).then_some(name)
}

async fn project_info(State(app): State<Shared>) -> Response {
    Json(&app.project.cfg).into_response()
}

/// What an analysis file holds, as an HTTP `ETag`. `None` if there is no file.
fn version(path: &std::path::Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| format!("\"{}\"", &hex::encode(Sha256::digest(bytes))[..16]))
}

async fn get_analysis(State(app): State<Shared>, Path(i): Path<usize>) -> Response {
    let Some(page) = app.project.cfg.pages.get(i) else { return err(StatusCode::NOT_FOUND, "unknown page") };
    let path = app.project.analysis_path(page);
    let Some(version) = version(&path) else { return err(StatusCode::NOT_FOUND, "not analyzed yet") };
    match PageAnalysis::load(&path) {
        Ok(a) => ([(header::ETAG, version)], Json(a)).into_response(),
        // Not a 404: analyzing again would replace corrections that a small fix brings back.
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn put_analysis(State(app): State<Shared>, Path(i): Path<usize>, headers: HeaderMap, Json(body): Json<PageAnalysis>) -> Response {
    let Some(page) = app.project.cfg.pages.get(i) else { return err(StatusCode::NOT_FOUND, "unknown page") };
    let path = app.project.analysis_path(page);
    let _turn = app.writing.lock().unwrap_or_else(|e| e.into_inner());
    let seen = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok());
    let current = version(&path);
    if seen.is_some() && seen != current.as_deref() {
        let mut refused = err(StatusCode::PRECONDITION_FAILED, "this page was changed in another tab or by a command since you opened it");
        // Which version is in the way, so that only that one can be replaced on purpose.
        if let Some(etag) = current.and_then(|v| v.parse().ok()) {
            refused.headers_mut().insert(header::ETAG, etag);
        }
        return refused;
    }
    match body.save(&path) {
        Ok(()) => (StatusCode::NO_CONTENT, [(header::ETAG, version(&path).unwrap_or_default())]).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn file(app: &App, dir: &str, name: &str) -> Response {
    let Some(name) = safe_name(name) else { return err(StatusCode::BAD_REQUEST, "invalid name") };
    let path: PathBuf = app.project.path(dir).join(name);
    let mime = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], bytes).into_response(),
        Err(_) => err(StatusCode::NOT_FOUND, "file not found"),
    }
}

async fn page_file(State(app): State<Shared>, Path(name): Path<String>) -> Response {
    file(&app, "pages", &name).await
}

async fn audio_file(State(app): State<Shared>, Path(name): Path<String>) -> Response {
    file(&app, "audio", &name).await
}

pub fn router(project: Project) -> Router {
    Router::new()
        .route("/", get(|| async { Html(INDEX) }))
        .route("/api/project", get(project_info))
        .route("/api/analysis/{i}", get(get_analysis).put(put_analysis))
        .route("/pages/{name}", get(page_file))
        .route("/audio/{name}", get(audio_file))
        .with_state(Arc::new(App { project, writing: Mutex::new(()) }))
}

pub fn serve(project: Project, port: u16, open: bool) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("cannot listen on port {port}: another reader may be open there, stop it or pass --port 0 for any free port"))?;
        let url = format!("http://{}", listener.local_addr()?);
        println!("reader: {url}  (Ctrl+C to stop)");
        if open {
            std::process::Command::new("open").arg(&url).spawn().ok();
        }
        axum::serve(listener, router(project)).await?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn rejects_paths() {
        assert_eq!(safe_name("0001.png"), Some("0001.png"));
        assert_eq!(safe_name("../project.toml"), None);
        assert_eq!(safe_name(".."), None);
        assert_eq!(safe_name("a/b.png"), None);
    }
}
