use crate::handlers::billing_handlers::{
    checkout_handler, order_status_handler, status_handler, webhook_handler,
};
use crate::middleware::jwt_auth::jwt_auth_middleware;
use crate::state::app_state::AppState;
use axum::{
    middleware::from_fn_with_state,
    routing::{get, post},
    Router,
};
use std::sync::Arc;

pub fn billing_router(app_state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/checkout", post(checkout_handler))
        .route("/status", get(status_handler))
        .route("/orders/{order_id}/status", get(order_status_handler))
        .route_layer(from_fn_with_state(app_state, jwt_auth_middleware))
}

pub fn billing_webhook_router() -> Router<Arc<AppState>> {
    Router::new().route("/webhook", post(webhook_handler))
}
