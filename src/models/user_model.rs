use bson::oid::ObjectId;
use bson::DateTime;
use serde::{Deserialize, Serialize};

fn default_free_plan() -> String {
    "free".to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct User {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<ObjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub firebase_uid: Option<String>,
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_hash: Option<String>,
    pub type_of_signin: String,
    #[serde(default = "default_free_plan")]
    pub plan: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dodo_customer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_subscription_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_updated_at: Option<DateTime>,
    #[serde(default = "DateTime::now")]
    pub created_at: DateTime,
    #[serde(default = "DateTime::now")]
    pub updated_at: DateTime,
}
