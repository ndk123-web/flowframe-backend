use bson::DateTime;
use bson::oid::ObjectId;
use serde::{Deserialize, Serialize};

pub const PLAN_FREE: &str = "free";
pub const PLAN_PRO: &str = "pro";

pub const ORDER_STATUS_PENDING: &str = "pending";
pub const ORDER_STATUS_COMPLETED: &str = "completed";
pub const ORDER_STATUS_ABANDONED: &str = "abandoned";
pub const ORDER_STATUS_REFUNDED: &str = "refunded";

pub const SUBSCRIPTION_STATUS_ACTIVE: &str = "active";
pub const SUBSCRIPTION_STATUS_PAST_DUE: &str = "past_due";
pub const SUBSCRIPTION_STATUS_ON_HOLD: &str = "on_hold";
pub const SUBSCRIPTION_STATUS_PAUSED: &str = "paused";
pub const SUBSCRIPTION_STATUS_CANCELLED: &str = "cancelled";
pub const SUBSCRIPTION_STATUS_EXPIRED: &str = "expired";
pub const SUBSCRIPTION_STATUS_FAILED: &str = "failed";

pub const PAYMENT_STATUS_SUCCEEDED: &str = "succeeded";
pub const PAYMENT_STATUS_FAILED: &str = "failed";
pub const PAYMENT_STATUS_CANCELLED: &str = "cancelled";
pub const PAYMENT_STATUS_PROCESSING: &str = "processing";
pub const PAYMENT_STATUS_REFUNDED: &str = "refunded";

pub const WEBHOOK_STATUS_PROCESSING: &str = "processing";
pub const WEBHOOK_STATUS_PROCESSED: &str = "processed";
pub const WEBHOOK_STATUS_FAILED: &str = "failed";

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Order {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<ObjectId>,
    pub user_id: ObjectId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_checkout_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkout_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_customer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_subscription_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_payment_id: Option<String>,
    pub product_id: String,
    pub plan: String,
    pub billing_cycle: String,
    pub amount: i64,
    pub currency: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default)]
    pub metadata: bson::Document,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Subscription {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<ObjectId>,
    pub user_id: ObjectId,
    pub dodo_subscription_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_customer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_product_id: Option<String>,
    pub status: String,
    pub plan: String,
    pub currency: String,
    pub amount: i64,
    pub billing_interval: String,
    #[serde(default = "default_interval_count")]
    pub billing_interval_count: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_period_start: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_period_end: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_period_ends_at: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_billing_date: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_at: Option<DateTime>,
    #[serde(default)]
    pub cancel_at_period_end: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled_at: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_payment_id: Option<String>,
    #[serde(default)]
    pub metadata: bson::Document,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event_at: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_provider_event_at: Option<DateTime>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Payment {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<ObjectId>,
    pub user_id: ObjectId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<ObjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<ObjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_payment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_subscription_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_customer_id: Option<String>,
    pub amount: i64,
    pub currency: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invoice_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refunded_at: Option<DateTime>,
    #[serde(default)]
    pub metadata: bson::Document,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct WebhookEvent {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<ObjectId>,
    pub webhook_id: String,
    pub event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_timestamp: Option<DateTime>,
    pub status: String,
    pub received_at: DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processed_at: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<bson::Document>,
}

fn default_interval_count() -> i32 {
    1
}
