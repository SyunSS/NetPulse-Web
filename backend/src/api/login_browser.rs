use std::sync::Arc;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;

use crate::login_browser::{
    ClientControl, LoginBrowserError, LoginBrowserManager, LoginSession, SessionEvent,
};
use crate::services::auth_service::{AuthService, Claims};
use crate::utils::response::AppState;
use crate::v2::error::ApiError;

#[derive(Serialize)]
struct Success<T: Serialize> {
    request_id: String,
    data: T,
}

fn success<T: Serialize>(status: StatusCode, data: T) -> Response {
    (
        status,
        Json(Success {
            request_id: crate::v2::error::request_id(),
            data,
        }),
    )
        .into_response()
}

fn map_error(error: LoginBrowserError) -> ApiError {
    match error {
        LoginBrowserError::InvalidRequest(message) => ApiError::invalid_request(message),
        LoginBrowserError::NotFound => ApiError::not_found("browser session not found"),
        LoginBrowserError::Conflict(message) => ApiError::conflict(message),
        LoginBrowserError::Unavailable(message) => ApiError::unavailable(message),
        LoginBrowserError::Internal(message) => ApiError::internal(message),
    }
}

#[derive(Debug, Deserialize)]
struct CreateSessionRequest {
    target_url: String,
    #[serde(default)]
    platform: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamQuery {
    token: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerMessage<'a> {
    Frame {
        image: &'a str,
        width: u32,
        height: u32,
        sequence: u64,
    },
    State {
        url: &'a str,
        title: &'a str,
    },
    Error {
        message: &'a str,
    },
}

pub fn session_routes(manager: Arc<LoginBrowserManager>) -> Router<AppState> {
    Router::new()
        .route(
            "/api/v2/browser-sessions",
            post(create_session).get(list_sessions),
        )
        .route(
            "/api/v2/browser-sessions/:session_id",
            get(get_session).delete(delete_session),
        )
        .layer(Extension(manager))
}

pub fn stream_routes(manager: Arc<LoginBrowserManager>) -> Router<AppState> {
    Router::new()
        .route(
            "/api/v2/browser-sessions/:session_id/stream",
            get(stream_session),
        )
        .layer(Extension(manager))
}

async fn create_session(
    Extension(claims): Extension<Claims>,
    Extension(manager): Extension<Arc<LoginBrowserManager>>,
    payload: Result<Json<CreateSessionRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) =
        payload.map_err(|rejection| ApiError::invalid_request(rejection.body_text()))?;
    let snapshot = manager
        .create_session(
            &claims.sub,
            &request.target_url,
            request.platform.as_deref(),
        )
        .await
        .map_err(map_error)?;
    Ok(success(StatusCode::CREATED, snapshot))
}

async fn list_sessions(
    Extension(claims): Extension<Claims>,
    Extension(manager): Extension<Arc<LoginBrowserManager>>,
) -> Result<Response, ApiError> {
    Ok(success(StatusCode::OK, manager.list_sessions(&claims.sub)))
}

async fn get_session(
    Extension(claims): Extension<Claims>,
    Extension(manager): Extension<Arc<LoginBrowserManager>>,
    Path(session_id): Path<String>,
) -> Result<Response, ApiError> {
    let snapshot = manager
        .get_session(&claims.sub, &session_id)
        .await
        .map_err(map_error)?;
    Ok(success(StatusCode::OK, snapshot))
}

async fn delete_session(
    Extension(claims): Extension<Claims>,
    Extension(manager): Extension<Arc<LoginBrowserManager>>,
    Path(session_id): Path<String>,
) -> Result<Response, ApiError> {
    manager
        .close_session(&claims.sub, &session_id)
        .await
        .map_err(map_error)?;
    Ok(success(StatusCode::OK, json!({ "closed": true })))
}

async fn stream_session(
    State(state): State<AppState>,
    Extension(manager): Extension<Arc<LoginBrowserManager>>,
    Path(session_id): Path<String>,
    query: Result<Query<StreamQuery>, QueryRejection>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let Query(query) =
        query.map_err(|rejection| ApiError::invalid_request(rejection.body_text()))?;
    let Some(token) = query.token.as_deref() else {
        return Err(ApiError::unauthorized("missing token"));
    };
    let claims = AuthService::verify_current_user(&state.db, &state.config, token)
        .await
        .map_err(|_| ApiError::unauthorized("token is invalid or expired"))?;
    let session = manager
        .session_for_user(&claims.sub, &session_id)
        .await
        .map_err(map_error)?;
    let user_id = claims.sub;
    Ok(ws.on_upgrade(move |socket| handle_stream(socket, manager, user_id, session)))
}

async fn handle_stream(
    mut socket: WebSocket,
    manager: Arc<LoginBrowserManager>,
    user_id: String,
    session: Arc<LoginSession>,
) {
    let session_id = session.id().to_string();
    let mut events = session.subscribe_events();
    let (url, title) = session.state_pair();
    if send_message(
        &mut socket,
        &ServerMessage::State {
            url: &url,
            title: &title,
        },
    )
    .await
    .is_err()
    {
        return;
    }
    let initial_frame = match session.latest_frame() {
        Some(frame) => Some(frame),
        None => session.capture_frame_snapshot().await.ok(),
    };
    if let Some(frame) = initial_frame {
        let message = ServerMessage::Frame {
            image: &frame.image,
            width: frame.width,
            height: frame.height,
            sequence: frame.sequence,
        };
        if send_message(&mut socket, &message).await.is_err() {
            return;
        }
    }
    let cancel = session.cancel_token();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                if let Some(message) = session.close_reason() {
                    let _ = send_message(&mut socket, &ServerMessage::Error { message: &message }).await;
                }
                let _ = close_socket(&mut socket).await;
                break;
            }
            event = events.recv() => {
                match event {
                    Ok(SessionEvent::Frame { image, width, height, sequence }) => {
                        let message = ServerMessage::Frame {
                            image: &image,
                            width,
                            height,
                            sequence,
                        };
                        if send_message(&mut socket, &message).await.is_err() {
                            break;
                        }
                    }
                    Ok(SessionEvent::State { url, title }) => {
                        let message = ServerMessage::State { url: &url, title: &title };
                        if send_message(&mut socket, &message).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        let _ = close_socket(&mut socket).await;
                        break;
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        session.touch();
                        match session.handle_client_message(text.as_str()).await {
                            Ok(ClientControl::Continue) => {}
                            Ok(ClientControl::Close) => {
                                let _ = manager.close_session(&user_id, &session_id).await;
                                let _ = close_socket(&mut socket).await;
                                break;
                            }
                            Err(message) => {
                                let _ = send_message(&mut socket, &ServerMessage::Error { message: &message }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

async fn send_message<T: Serialize>(socket: &mut WebSocket, message: &T) -> Result<(), ()> {
    let text = serde_json::to_string(message).map_err(|_| ())?;
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| ())
}

async fn close_socket(socket: &mut WebSocket) -> Result<(), ()> {
    socket
        .send(Message::Close(Some(CloseFrame {
            code: 1000,
            reason: "session_closed".into(),
        })))
        .await
        .map_err(|_| ())
}
