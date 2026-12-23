use std::{net::SocketAddr, path::Path, sync::Arc};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path as RoutePath, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Column, Connection, Either, Row, TypeInfo, postgres::PgConnection};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use uuid::Uuid;

use crate::AppState;

#[derive(Deserialize, Serialize)]
pub(crate) struct CompensationNoteEdit {
    pub id: Uuid,
    pub expected_reason: String,
    pub reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditNotesRequest {
    edits: Vec<CompensationNoteEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SqlRequest {
    sql: String,
}

pub async fn start(state: AppState, control_dir: Option<&Path>) -> Option<JoinHandle<()>> {
    let configured = std::env::var_os("REFRACT_MAINTENANCE_TOKEN_FILE");
    let path = configured
        .as_ref()
        .map(std::path::PathBuf::from)
        .or_else(|| control_dir.map(|dir| dir.join("maintenance.token")))?;
    let token = match std::fs::read_to_string(path) {
        Ok(token)
            if token.trim().len() == 64
                && token.trim().bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Arc::<str>::from(token.trim())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && configured.is_none() => {
            return None;
        }
        _ => {
            tracing::error!("Maintenance token file must contain a 64-character hex token");
            return None;
        }
    };
    let address = std::env::var("REFRACT_MAINTENANCE_LISTEN_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:5174".into());
    let address = match address.parse::<SocketAddr>() {
        Ok(address) if address.ip().is_loopback() => address,
        _ => {
            tracing::error!("Maintenance listener requires a loopback address");
            return None;
        }
    };
    let listener = match TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%error, "Failed to bind local maintenance listener");
            return None;
        }
    };
    tracing::info!(%address, "Local maintenance listener enabled");
    Some(tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router(state, token)).await {
            tracing::error!(%error, "Local maintenance listener stopped");
        }
    }))
}

fn router(state: AppState, token: Arc<str>) -> Router {
    Router::new()
        .route(
            "/v1/postgresql/sql",
            post(execute_sql).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/compensation/notes", post(edit_notes))
        .route("/v1/compensation/notes/{id}", get(read_note))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(token, authorize))
        .with_state(state)
}

async fn execute_sql(State(state): State<AppState>, Json(request): Json<SqlRequest>) -> Response {
    if request.sql.trim().is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "请输入 PostgreSQL SQL");
    }
    let Some(pg) = &state.pg else {
        return error_response(StatusCode::SERVICE_UNAVAILABLE, "未配置 PostgreSQL");
    };
    if !state.node_control.can_persist() || state.node_control.draining() {
        return error_response(StatusCode::SERVICE_UNAVAILABLE, "本站当前没有维护写入权限");
    }
    // Use a separate session so SQL session settings stay out of the gateway's pool.
    let mut conn = match PgConnection::connect_with(&pg.pool().connect_options()).await {
        Ok(conn) => conn,
        Err(_) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "无法连接 Refract PostgreSQL",
            );
        }
    };
    if !state.node_control.can_persist() || state.node_control.draining() {
        return error_response(StatusCode::SERVICE_UNAVAILABLE, "本站当前没有维护写入权限");
    }
    let id = Uuid::now_v7();
    tracing::info!(%id, "Starting local PostgreSQL maintenance request");
    let (sender, receiver) = mpsc::channel(16);
    tokio::spawn(async move {
        let mut results = sqlx::raw_sql(&request.sql).fetch_many(&mut conn);
        while let Some(result) = results.next().await {
            let frame = match result {
                Ok(Either::Left(result)) => Ok(json!({
                    "type": "statement",
                    "rows_affected": result.rows_affected(),
                })),
                Ok(Either::Right(row)) => row_frame(row),
                Err(error) => Err(error),
            };
            match frame {
                Ok(frame) => {
                    if sender.send(frame).await.is_err() {
                        tracing::info!(%id, "Local PostgreSQL maintenance client disconnected");
                        return;
                    }
                }
                Err(error) => {
                    let (code, message) = match error.as_database_error() {
                        Some(database) => (database.code(), database.message()),
                        None => (None, "PostgreSQL 连接或结果读取失败"),
                    };
                    let _ = sender
                        .send(json!({"type": "error", "code": code, "message": message}))
                        .await;
                    tracing::warn!(%id, code = ?code, "Local PostgreSQL maintenance request failed");
                    return;
                }
            }
        }
        let _ = sender.send(json!({"type": "done"})).await;
        tracing::info!(%id, "Local PostgreSQL maintenance request completed");
    });
    let output = stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|value| {
            let bytes = Bytes::from(format!("{value}\n"));
            (Ok::<_, std::convert::Infallible>(bytes), receiver)
        })
    });
    (
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(output),
    )
        .into_response()
}

fn row_frame(row: sqlx::postgres::PgRow) -> Result<serde_json::Value, sqlx::Error> {
    let columns: Vec<_> = row
        .columns()
        .iter()
        .map(|column| json!({"name": column.name(), "data_type": column.type_info().name()}))
        .collect();
    // PostgreSQL sends text-format cells for simple queries. Retain SQL NULL separately.
    let values = (0..columns.len())
        .map(|index| row.try_get_unchecked::<Option<&str>, _>(index))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"type": "row", "columns": columns, "values": values}))
}

async fn authorize(State(token): State<Arc<str>>, request: Request, next: Next) -> Response {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|header| header.strip_prefix("Bearer "))
        .is_some_and(|supplied| bool::from(token.as_bytes().ct_eq(supplied.as_bytes())));
    if authorized {
        next.run(request).await
    } else {
        error_response(StatusCode::UNAUTHORIZED, "需要本机维护密钥")
    }
}

async fn edit_notes(
    State(state): State<AppState>,
    Json(request): Json<EditNotesRequest>,
) -> Response {
    // Let persistence finish even if the SSH client disconnects while awaiting the result.
    match tokio::spawn(async move { state.edit_compensation_notes(&request.edits).await }).await {
        Ok(Ok(changed)) => Json(json!({"updated_ids": changed})).into_response(),
        Ok(Err((status, message))) => error_response(status, message),
        Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "账单说明更新中断"),
    }
}

async fn read_note(State(state): State<AppState>, RoutePath(id): RoutePath<Uuid>) -> Response {
    let records = state.records.read().await;
    match records
        .balance_ledger
        .iter()
        .find(|entry| entry.id == id && entry.display_kind() == "compensation")
    {
        Some(entry) => Json(json!({"id": id, "reason": entry.reason})).into_response(),
        None => error_response(StatusCode::NOT_FOUND, "未找到指定的补偿记录"),
    }
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error": message}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn sql_route_uses_its_own_secret_and_keeps_the_public_router_separate() {
        let state = AppState::new_local("test-admin");
        let token: Arc<str> = Arc::from("a".repeat(64));
        let request = |bearer: &str, sql: &str| {
            Request::post("/v1/postgresql/sql")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"sql": sql}).to_string()))
                .unwrap()
        };
        let maintenance = router(state.clone(), token.clone());
        let unauthorized = maintenance
            .clone()
            .oneshot(request("test-admin", "SELECT 1"))
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let sql = format!("SELECT 1; -- {}", "x".repeat(32 * 1024));
        let authenticated = maintenance.oneshot(request(&token, &sql)).await.unwrap();
        assert_eq!(authenticated.status(), StatusCode::SERVICE_UNAVAILABLE);
        let public = crate::build_app(state)
            .oneshot(request(&token, "SELECT 1"))
            .await
            .unwrap();
        assert_eq!(public.status(), StatusCode::NOT_FOUND);
    }
}
