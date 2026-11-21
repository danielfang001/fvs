//! HTTP API serving one engine run's graph in the Spec Graph Explorer's format,
//! under `/api`. With a UI folder (the explorer's `dist/`), everything else
//! serves the explorer itself, which reads `api/graph`.
//!
//! - `GET /graph?upTo=<pr>`: the whole `GraphFile`, up to a PR
//! - `GET /nodes/{id}`: one node, its proof records, and the nodes it depends on and that depend on it
//! - `GET /prs`, `GET /prs/{number}`
//! - `POST /reviews/{id}` with `{decision: "approve" | "reject", reviewer, minutes?, note?}`
//! - `GET /events?after=<id>&limit=<n>`, `GET /status`: the live view (DESIGN.md, Graph API and live view)
//!
//! Errors come back as `{error: "..."}` with status 404 (unknown node or PR)
//! or 409 (a review the graph's rules don't allow).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;
use fvs_store::export::{self, GraphFile};
use fvs_store::graph::{self, ReviewIn};
use fvs_store::Pool;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

pub use axum::Router;

pub async fn serve(listener: tokio::net::TcpListener, app: Router) -> anyhow::Result<()> {
    axum::serve(listener, app).await?;
    Ok(())
}

#[derive(Clone)]
pub struct AppState {
    pub pool: Pool,
    pub run_id: Arc<String>,
    /// Examples of PRs whose pipeline didn't keep them in the database, read
    /// once at startup (`fvs_pipeline::examples::dump_copy`).
    pub examples: Arc<Vec<fvs_store::results::ExampleDump>>,
}

/// The API under `/api`, and the explorer's built files at `/` when `ui` is given.
pub fn app(state: AppState, ui: Option<&std::path::Path>) -> Router {
    let app = Router::new().nest("/api", router(state));
    match ui {
        Some(dir) => app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html")))),
        None => app,
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/graph", get(get_graph))
        .route("/nodes/{id}", get(get_node))
        .route("/prs", get(get_prs))
        .route("/prs/{number}", get(get_pr))
        .route("/reviews/{id}", post(post_review))
        .route("/events", get(get_events))
        .route("/status", get(get_status))
        // Without this, a mistyped API path would get the explorer's index.html.
        .fallback(|| async { ApiError(StatusCode::NOT_FOUND, "no such API route".into()) })
        // The frontend dev server runs on another port.
        .layer(CorsLayer::permissive())
        .with_state(state)
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

fn internal(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

#[derive(Deserialize)]
struct GraphQuery {
    #[serde(rename = "upTo")]
    up_to: Option<u32>,
}

async fn full(s: &AppState, up_to: Option<u32>) -> Result<GraphFile, ApiError> {
    let mut g = export::graph(&s.pool, &s.run_id, up_to).await.map_err(internal)?;
    export::add_examples(&mut g.graph.nodes, &s.examples);
    Ok(g)
}

async fn get_graph(State(s): State<AppState>, Query(q): Query<GraphQuery>) -> Result<Json<GraphFile>, ApiError> {
    Ok(Json(full(&s, q.up_to).await?))
}

async fn get_node(State(s): State<AppState>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let g = full(&s, None).await?.graph;
    let node = g.nodes.iter().find(|n| n.id == id).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no node '{id}'")))?;
    let depends_on: Vec<_> = g.edges.iter().filter(|e| e.to == id).collect();
    let used_by: Vec<_> = g.edges.iter().filter(|e| e.from == id).collect();
    let proofs: Vec<_> = g.proof_history.iter().filter(|p| p.spec_id == id || p.model_id == id).collect();
    Ok(Json(json!({ "node": node, "dependsOn": depends_on, "usedBy": used_by, "proofHistory": proofs })))
}

async fn get_prs(State(s): State<AppState>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(json!(full(&s, None).await?.graph.prs)))
}

async fn get_pr(State(s): State<AppState>, Path(number): Path<u32>) -> Result<Json<serde_json::Value>, ApiError> {
    let g = full(&s, None).await?.graph;
    let pr = g.prs.into_iter().find(|p| p.number == number).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no PR #{number}")))?;
    Ok(Json(json!(pr)))
}

#[derive(Deserialize)]
struct EventsQuery {
    after: Option<i64>,
    limit: Option<u32>,
}

async fn get_events(State(s): State<AppState>, Query(q): Query<EventsQuery>) -> Result<Json<serde_json::Value>, ApiError> {
    let events = fvs_store::events::after(&s.pool, &s.run_id, q.after.unwrap_or(0), q.limit.unwrap_or(500)).await.map_err(internal)?;
    // The newest id the engine has, so a client knows to ask again when `limit` cut the batch short.
    let last_id = fvs_store::events::last_id(&s.pool, &s.run_id).await.map_err(internal)?;
    Ok(Json(json!({ "run": s.run_id.as_str(), "events": events, "lastId": last_id })))
}

async fn get_status(State(s): State<AppState>) -> Result<Json<fvs_store::events::Status>, ApiError> {
    Ok(Json(fvs_store::events::status(&s.pool, &s.run_id).await.map_err(internal)?))
}

async fn post_review(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<ReviewIn>) -> Result<Json<serde_json::Value>, ApiError> {
    graph::review_node(&s.pool, &s.run_id, &id, &r).await.map_err(|e| {
        let msg = e.to_string();
        let code = if msg.starts_with("unknown node") { StatusCode::NOT_FOUND } else { StatusCode::CONFLICT };
        ApiError(code, msg)
    })?;
    let pr = full(&s, None).await?.graph.nodes.iter().find(|n| n.id == id).and_then(|n| n.added_in_pr);
    let _ = fvs_store::events::add(&s.pool, &s.run_id, pr, "graph_changed", json!({ "reason": "reviewed" })).await;
    get_node(State(s), Path(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// The served app, with a stand-in UI folder.
    async fn test_app() -> (tempfile::TempDir, Router) {
        let d = tempfile::tempdir().unwrap();
        let pool = fvs_store::open(&d.path().join("fvs.db")).await.unwrap();
        let yaml = include_str!("../../../../toolq-bench/interface/assumptions.yaml");
        let list: Vec<graph::Assumption> = serde_yaml::from_str(yaml).unwrap();
        fvs_store::example::build(&pool, &list).await.unwrap();
        std::fs::create_dir(d.path().join("ui")).unwrap();
        std::fs::write(d.path().join("ui/index.html"), "<p>explorer</p>").unwrap();
        let state = AppState { pool, run_id: Arc::new(fvs_store::example::RUN.into()), examples: Default::default() };
        let ui = d.path().join("ui");
        (d, app(state, Some(&ui)))
    }

    async fn raw(app: &Router, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(b) => {
                req = req.header("content-type", "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        (status, axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let (status, bytes) = raw(app, method, uri, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn serves_the_explorer_beside_the_api() {
        let (_d, app) = test_app().await;
        let (st, body) = raw(&app, "GET", "/", None).await;
        assert_eq!((st, body.as_slice()), (StatusCode::OK, b"<p>explorer</p>".as_slice()));
        // Unknown API paths are a JSON 404, not the explorer's page.
        let (st, e) = call(&app, "GET", "/api/grpah", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(e["error"], "no such API route");
    }

    #[tokio::test]
    async fn serves_the_graph() {
        let (_d, app) = test_app().await;
        let (st, g) = call(&app, "GET", "/api/graph", None).await;
        assert_eq!(st, StatusCode::OK);
        let nodes = g["graph"]["nodes"].as_array().unwrap();
        // 10 assumptions available at PR 1 (Future.callbacks and Heapq.order come later), model, observation, 3 specs
        assert_eq!(nodes.len(), 10 + 2 + 3, "{nodes:#?}");
        assert!(nodes.iter().all(|n| n["id"] != "Heapq.order"));
        let (st, g0) = call(&app, "GET", "/api/graph?upTo=0", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(g0["graph"]["prs"].as_array().unwrap().len(), 0);
        // Assumptions were seeded at PR 1, so a view before PR 1 shows nothing.
        assert!(g0["graph"]["nodes"].as_array().unwrap().is_empty());
        let (st, pr) = call(&app, "GET", "/api/prs/1", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(pr["type"], "initial");
        assert_eq!(pr["added"].as_array().unwrap().len(), 5);
        assert_eq!(pr["timing"], json!({"wallSeconds": 930.0, "agentSeconds": 792.0, "checkSeconds": 95.5}));
        let (st, _) = call(&app, "GET", "/api/prs/9", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, n) = call(&app, "GET", "/api/nodes/Example.V1.model", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(n["node"]["codeRef"]["paths"][0], "toolq/queue.py");
        assert_eq!(n["dependsOn"].as_array().unwrap().len(), 7);
    }

    #[tokio::test]
    async fn serves_events_and_status() {
        let (_d, app) = test_app().await;
        let (st, e) = call(&app, "GET", "/api/events", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(e, json!({"run": fvs_store::example::RUN, "events": [], "lastId": 0}));
        let (_, s) = call(&app, "GET", "/api/status", None).await;
        assert_eq!(s["active"], serde_json::Value::Null);
        assert_eq!(s["prs"][0]["status"], "admitted");
        // A review tells the live view the graph changed.
        call(&app, "POST", "/api/reviews/Example.V1.startsInOrder", Some(json!({"decision": "approve", "reviewer": "test"}))).await;
        let (_, e) = call(&app, "GET", "/api/events?after=0", None).await;
        assert_eq!(e["events"][0]["kind"], "graph_changed");
        assert_eq!(e["events"][0]["data"]["reason"], "reviewed");
        assert_eq!(e["events"][0]["pr"], 1);
        // lastId is the engine's newest id, also when the batch was cut short.
        let (_, cut) = call(&app, "GET", "/api/events?after=0&limit=1", None).await;
        assert_eq!(cut["lastId"], e["lastId"]);
        let (_, e2) = call(&app, "GET", &format!("/api/events?after={}", e["lastId"]), None).await;
        assert_eq!(e2["events"], json!([]));
        assert_eq!(e2["lastId"], e["lastId"]);
    }

    #[tokio::test]
    async fn reviews_change_status() {
        let (_d, app) = test_app().await;
        let (_, n) = call(&app, "GET", "/api/nodes/Example.V1.startsInOrder", None).await;
        assert_eq!(n["node"]["status"], "pending_audit");
        let (st, n) = call(&app, "POST", "/api/reviews/Example.V1.startsInOrder", Some(json!({"decision": "approve", "reviewer": "test", "minutes": 1.5}))).await;
        assert_eq!(st, StatusCode::OK, "{n}");
        assert_eq!(n["node"]["status"], "audited");
        // Already locked: no second review.
        let (st, _) = call(&app, "POST", "/api/reviews/Example.V1.startsInOrder", Some(json!({"decision": "reject", "reviewer": "test"}))).await;
        assert_eq!(st, StatusCode::CONFLICT);
        // The observation function has dependents, so rejecting it is refused.
        let (st, e) = call(&app, "POST", "/api/reviews/Example.V1.obs", Some(json!({"decision": "reject", "reviewer": "test"}))).await;
        assert_eq!(st, StatusCode::CONFLICT, "{e}");
        // Rejecting a spec with no dependents blocks it, with the note as the reason.
        let (st, n) = call(&app, "POST", "/api/reviews/Example.V1.allResolved", Some(json!({"decision": "reject", "reviewer": "test", "note": "too weak"}))).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(n["node"]["status"], "blocked");
        assert_eq!(n["node"]["blockedReason"], "too weak");
        let (st, _) = call(&app, "POST", "/api/reviews/nope", Some(json!({"decision": "approve", "reviewer": "test"}))).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
}
