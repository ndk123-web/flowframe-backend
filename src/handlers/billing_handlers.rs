use crate::middleware::jwt_auth::AuthUserExtension;
use crate::services::billing_services::WebhookResult;
use crate::state::app_state::AppState;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct CheckoutRequest {
    #[serde(default)]
    pub currency: Option<String>,
}

/// POST /api/billing/checkout
pub async fn checkout_handler(
    State(state): State<Arc<AppState>>,
    Extension(auth_user): Extension<AuthUserExtension>,
    Json(payload): Json<CheckoutRequest>,
) -> impl IntoResponse {
    match state
        .billing_service
        .create_checkout(&auth_user.user_id, payload.currency.as_deref())
        .await
    {
        Ok(response) => (StatusCode::OK, Json(json!(response))).into_response(),
        Err(err) => {
            let message = err.to_string();
            let status = if message.contains("not configured")
                || message.contains("Unsupported")
                || message.contains("already has")
                || message.contains("User not found")
            {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, Json(json!({ "error": message }))).into_response()
        }
    }
}

/// GET /api/billing/status
pub async fn status_handler(
    State(state): State<Arc<AppState>>,
    Extension(auth_user): Extension<AuthUserExtension>,
) -> impl IntoResponse {
    match state
        .billing_service
        .get_status(&auth_user.user_id)
        .await
    {
        Ok(response) => (StatusCode::OK, Json(json!(response))).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

/// GET /api/billing/orders/{order_id}/status
pub async fn order_status_handler(
    State(state): State<Arc<AppState>>,
    Extension(auth_user): Extension<AuthUserExtension>,
    Path(order_id): Path<String>,
) -> impl IntoResponse {
    match state
        .billing_service
        .get_order_status(&auth_user.user_id, &order_id)
        .await
    {
        Ok(response) => (StatusCode::OK, Json(json!(response))).into_response(),
        Err(err) => {
            let message = err.to_string();
            let status = if message == "Invalid order id" || message == "Invalid user id" {
                StatusCode::BAD_REQUEST
            } else if message.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, Json(json!({ "error": message }))).into_response()
        }
    }
}

/// POST /api/billing/webhook
pub async fn webhook_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    match state
        .billing_service
        .handle_webhook(&headers, &body)
        .await
    {
        Ok(WebhookResult::Processed) => (
            StatusCode::OK,
            Json(json!({ "status": "processed" })),
        )
            .into_response(),
        Ok(WebhookResult::Duplicate) => (
            StatusCode::OK,
            Json(json!({ "status": "duplicate" })),
        )
            .into_response(),
        Err(err) => {
            let message = err.to_string();
            let status = if message.to_lowercase().contains("signature")
                || message.contains("webhook")
                || message.contains("Webhook")
            {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, Json(json!({ "error": message }))).into_response()
        }
    }
}
