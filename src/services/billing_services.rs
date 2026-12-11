use crate::config::configs::Config;
use crate::models::billing_model::*;
use crate::repositories::auth_repositories::AuthRepository;
use crate::repositories::billing_repository::{BillingRepository, WebhookClaim};
use anyhow::{Result, anyhow};
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bson::{DateTime, Document, doc, oid::ObjectId};
use chrono::{DateTime as ChronoDateTime, Utc};
use dodopayments::models::{
    AttachExistingCustomer, CheckoutSessionsCreateParams, Currency, CustomerRequest, Metadata,
    NewCustomer, ProductItemReq,
};
use dodopayments::{Client as DodoClient, ClientConfig as DodoClientConfig};
use hmac::{Hmac, Mac};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::Duration;
use subtle::ConstantTimeEq;

const INR_AMOUNT_PAISE: i64 = 19900;
const USD_AMOUNT_CENTS: i64 = 499;
const GRACE_PERIOD_MS: i64 = 3 * 24 * 60 * 60 * 1000;
const DEFAULT_PERIOD_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Clone)]
pub struct BillingService {
    repo: BillingRepository,
    auth_repo: AuthRepository,
    api_base: String,
    api_key: String,
    webhook_secret: String,
    product_id_inr: String,
    product_id_usd: String,
    frontend_url: String,
}

#[derive(Debug, Serialize)]
pub struct CheckoutResponse {
    pub checkout_url: String,
    pub session_id: String,
    pub order_id: String,
}

#[derive(Debug, Serialize)]
pub struct BillingStatusResponse {
    pub plan: String,
    pub subscription_status: Option<String>,
    pub active_subscription_id: Option<String>,
    pub current_period_end: Option<i64>,
    pub cancel_at_period_end: bool,
}

#[derive(Debug, Serialize)]
pub struct OrderStatusResponse {
    pub order_id: String,
    pub status: String,
    pub plan: String,
    pub currency: String,
    pub amount: i64,
    pub failure_reason: Option<String>,
    pub subscription_status: Option<String>,
    pub active_subscription_id: Option<String>,
    pub current_period_end: Option<i64>,
    pub cancel_at_period_end: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WebhookResult {
    Processed,
    Duplicate,
}

impl BillingService {
    pub fn new(repo: BillingRepository, auth_repo: AuthRepository, config: &Config) -> Self {
        Self {
            repo,
            auth_repo,
            api_base: config.dodo_api_base.clone(),
            api_key: config.dodo_api_key.clone(),
            webhook_secret: config.dodo_webhook_secret.clone(),
            product_id_inr: config.dodo_product_id_inr.clone(),
            product_id_usd: config.dodo_product_id_usd.clone(),
            frontend_url: config.frontend_url.clone(),
        }
    }

    fn build_dodo_client(&self) -> Result<DodoClient> {
        let base_url = self.api_base.trim().trim_end_matches('/').to_string();
        let cfg = DodoClientConfig::new(base_url)
            .with_api_key(self.api_key.trim().to_string())
            .with_timeout(Duration::from_secs(30));
        DodoClient::new(cfg).map_err(|err| anyhow!("Failed to initialize Dodo client: {}", err))
    }

    pub async fn create_checkout(
        &self,
        user_id_str: &str,
        requested_currency: Option<&str>,
    ) -> Result<CheckoutResponse> {
        if self.api_key.trim().is_empty() {
            return Err(anyhow!("Billing is not configured: missing Dodo API key"));
        }

        let user_id = ObjectId::parse_str(user_id_str)?;
        let user = self
            .auth_repo
            .find_by_id(&user_id)
            .await?
            .ok_or_else(|| anyhow!("User not found"))?;

        if user.plan == PLAN_PRO
            && user.subscription_status.as_deref() == Some(SUBSCRIPTION_STATUS_ACTIVE)
        {
            return Err(anyhow!("User already has an active Pro subscription"));
        }

        let currency = requested_currency.unwrap_or("INR").trim().to_uppercase();
        let (product_id, amount, currency_code, dodo_currency) = match currency.as_str() {
            "USD" => (
                self.product_id_usd.trim(),
                USD_AMOUNT_CENTS,
                "USD".to_string(),
                Currency::Usd,
            ),
            "INR" => (
                self.product_id_inr.trim(),
                INR_AMOUNT_PAISE,
                "INR".to_string(),
                Currency::Inr,
            ),
            _ => return Err(anyhow!("Unsupported billing currency: {}", currency)),
        };

        if product_id.is_empty() {
            return Err(anyhow!(
                "Billing is not configured: missing product id for {}",
                currency_code
            ));
        }

        let now = DateTime::now();
        let order = Order {
            id: None,
            user_id,
            dodo_checkout_session_id: None,
            checkout_url: None,
            expires_at: None,
            dodo_customer_id: user.dodo_customer_id.clone(),
            dodo_subscription_id: None,
            dodo_payment_id: None,
            product_id: product_id.to_string(),
            plan: PLAN_PRO.to_string(),
            billing_cycle: "monthly".to_string(),
            amount,
            currency: currency_code.clone(),
            status: ORDER_STATUS_PENDING.to_string(),
            failure_reason: None,
            metadata: doc! {
                "user_id": user_id.to_hex(),
            },
            created_at: now,
            updated_at: now,
        };
        let order = self.repo.create_order(order).await?;
        let order_id = order
            .id
            .ok_or_else(|| anyhow!("Order was created without an id"))?;
        let order_id_str = order_id.to_hex();

        let customer = match user
            .dodo_customer_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(customer_id) => {
                CustomerRequest::AttachExistingCustomer(Box::new(AttachExistingCustomer {
                    customer_id: customer_id.to_string(),
                }))
            }
            None => CustomerRequest::NewCustomer(Box::new(NewCustomer {
                email: user.email.clone(),
                name: user
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string),
                phone_number: None,
            })),
        };

        let mut metadata: Metadata = Metadata::new();
        metadata.insert("user_id".to_string(), json!(user_id.to_hex()));
        metadata.insert("order_id".to_string(), json!(order_id_str.clone()));

        let return_url = format!(
            "{}/billing/success?order_id={}",
            self.frontend_url.trim_end_matches('/'),
            order_id_str
        );

        let dodo_client = self.build_dodo_client()?;
        let params = CheckoutSessionsCreateParams {
            product_cart: Some(vec![ProductItemReq {
                product_id: product_id.to_string(),
                quantity: 1,
                addons: None,
                amount: None,
                credit_entitlements: None,
            }]),
            billing_currency: Some(Box::new(dodo_currency)),
            customer: Some(Box::new(customer)),
            return_url: Some(return_url),
            metadata: Some(Box::new(metadata)),
            ..Default::default()
        };

        let session = match dodo_client.checkout_sessions().create().body(params).await {
            Ok(session) => session,
            Err(err) => {
                let reason = match &err {
                    dodopayments::Error::Api { status, .. } => {
                        format!("checkout_create_failed_{}", status)
                    }
                    _ => "checkout_create_failed".to_string(),
                };
                let _ = self.repo.abandon_order(&order_id, Some(reason)).await;
                return Err(anyhow!("Dodo checkout creation failed: {}", err));
            }
        };

        let session_id = session.session_id;
        let checkout_url = session
            .checkout_url
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| anyhow!("Dodo checkout response missing checkout_url"))?;

        self.repo
            .update_order_checkout(&order_id, &session_id, &checkout_url, None)
            .await?;

        Ok(CheckoutResponse {
            checkout_url,
            session_id,
            order_id: order_id_str,
        })
    }

    pub async fn get_status(&self, user_id_str: &str) -> Result<BillingStatusResponse> {
        let user_id = ObjectId::parse_str(user_id_str)?;
        let user = self
            .auth_repo
            .find_by_id(&user_id)
            .await?
            .ok_or_else(|| anyhow!("User not found"))?;

        let subscriptions = self.repo.find_subscriptions_by_user(&user_id).await?;
        let now = DateTime::now();
        let active = subscriptions
            .iter()
            .find(|subscription| subscription_is_entitled(subscription, now));

        Ok(BillingStatusResponse {
            plan: user.plan,
            subscription_status: user.subscription_status,
            active_subscription_id: user.active_subscription_id,
            current_period_end: active
                .and_then(|sub| sub.current_period_end.map(|dt| dt.timestamp_millis())),
            cancel_at_period_end: active.map(|sub| sub.cancel_at_period_end).unwrap_or(false),
        })
    }

    pub async fn get_order_status(
        &self,
        user_id_str: &str,
        order_id_str: &str,
    ) -> Result<OrderStatusResponse> {
        let user_id = ObjectId::parse_str(user_id_str).map_err(|_| anyhow!("Invalid user id"))?;
        let order_id =
            ObjectId::parse_str(order_id_str).map_err(|_| anyhow!("Invalid order id"))?;
        let order = self
            .repo
            .find_order_by_id(&order_id)
            .await?
            .ok_or_else(|| anyhow!("Order not found"))?;

        if order.user_id != user_id {
            return Err(anyhow!("Order not found"));
        }

        let user = self
            .auth_repo
            .find_by_id(&user_id)
            .await?
            .ok_or_else(|| anyhow!("User not found"))?;
        let subscriptions = self.repo.find_subscriptions_by_user(&user_id).await?;
        let now = DateTime::now();
        let active = subscriptions
            .iter()
            .find(|subscription| subscription_is_entitled(subscription, now));

        Ok(OrderStatusResponse {
            order_id: order_id.to_hex(),
            status: order.status,
            plan: user.plan,
            currency: order.currency,
            amount: order.amount,
            failure_reason: order.failure_reason,
            subscription_status: user.subscription_status,
            active_subscription_id: user.active_subscription_id,
            current_period_end: active
                .and_then(|sub| sub.current_period_end.map(|dt| dt.timestamp_millis())),
            cancel_at_period_end: active.map(|sub| sub.cancel_at_period_end).unwrap_or(false),
        })
    }

    pub async fn handle_webhook(
        &self,
        headers: &HeaderMap,
        raw_body: &[u8],
    ) -> Result<WebhookResult> {
        self.verify_webhook_signature(headers, raw_body)?;

        let webhook_id = header_value(headers, "webhook-id")
            .ok_or_else(|| anyhow!("Missing webhook-id header"))?
            .to_string();
        let payload: Value = serde_json::from_slice(raw_body)?;
        let event_type = payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let event_timestamp = parse_datetime_value(payload.get("timestamp"));
        let payload_doc = bson::to_document(&payload).unwrap_or_default();
        let now = DateTime::now();

        let event = WebhookEvent {
            id: None,
            webhook_id,
            event_type: event_type.clone(),
            event_timestamp,
            status: WEBHOOK_STATUS_PROCESSING.to_string(),
            received_at: now,
            processed_at: None,
            last_error: None,
            payload: Some(payload_doc),
        };

        let event_id = match self.repo.claim_webhook(event).await? {
            WebhookClaim::Duplicate => return Ok(WebhookResult::Duplicate),
            WebhookClaim::Process(event_id) | WebhookClaim::Reprocess(event_id) => event_id,
        };

        match self
            .process_event(&event_type, &payload, event_timestamp)
            .await
        {
            Ok(()) => {
                self.repo.finish_webhook(&event_id, true, None).await?;
                Ok(WebhookResult::Processed)
            }
            Err(err) => {
                self.repo
                    .finish_webhook(&event_id, false, Some(err.to_string()))
                    .await?;
                Err(err)
            }
        }
    }

    async fn process_event(
        &self,
        event_type: &str,
        payload: &Value,
        event_timestamp: Option<DateTime>,
    ) -> Result<()> {
        if matches!(
            event_type,
            "subscription.update_payment_method" | "subscription.payment_method_inactive"
        ) {
            return Ok(());
        }
        if event_type.starts_with("refund.") && event_type != "refund.succeeded" {
            return Ok(());
        }

        let data = payload.get("data").unwrap_or(payload);
        let user_id = self.resolve_user_id(data).await?;

        if user_id.is_none() {
            if event_type.starts_with("payment.")
                || event_type.starts_with("subscription.")
                || event_type.starts_with("refund.")
            {
                return Err(anyhow!(
                    "Unable to resolve user for webhook event {}",
                    event_type
                ));
            }
            return Ok(());
        }

        let user_id = user_id.unwrap();

        if event_type.starts_with("payment.") {
            self.handle_payment_event(event_type, data, &user_id, event_timestamp)
                .await
        } else if event_type.starts_with("subscription.") {
            self.handle_subscription_event(event_type, data, &user_id, event_timestamp)
                .await
        } else if event_type.starts_with("refund.") {
            self.handle_refund_event(data, &user_id).await
        } else {
            Ok(())
        }
    }

    async fn resolve_user_id(&self, data: &Value) -> Result<Option<ObjectId>> {
        let metadata = data.get("metadata");

        if let Some(user_id) = metadata
            .and_then(|value| field_str(value, "user_id"))
            .and_then(|value| ObjectId::parse_str(value).ok())
        {
            return Ok(Some(user_id));
        }

        if let Some(order_id) = metadata
            .and_then(|value| field_str(value, "order_id"))
            .and_then(|value| ObjectId::parse_str(value).ok())
        {
            if let Some(order) = self.repo.find_order_by_id(&order_id).await? {
                return Ok(Some(order.user_id));
            }
        }

        if let Some(session_id) =
            field_str(data, "checkout_session_id").or_else(|| field_str(data, "session_id"))
        {
            if let Some(order) = self.repo.find_order_by_session(session_id).await? {
                return Ok(Some(order.user_id));
            }
        }

        if let Some(subscription_id) = field_str(data, "subscription_id") {
            if let Some(subscription) = self
                .repo
                .find_subscription_by_dodo_id(subscription_id)
                .await?
            {
                return Ok(Some(subscription.user_id));
            }
        }

        if let Some(payment_id) = field_str(data, "payment_id") {
            if let Some(payment) = self.repo.find_payment_by_dodo_id(payment_id).await? {
                return Ok(Some(payment.user_id));
            }
        }

        if let Some(customer_id) = extract_customer_id(data) {
            return self.repo.find_user_id_by_customer_id(customer_id).await;
        }

        Ok(None)
    }

    async fn handle_payment_event(
        &self,
        event_type: &str,
        data: &Value,
        user_id: &ObjectId,
        event_timestamp: Option<DateTime>,
    ) -> Result<()> {
        let payment_id = field_str(data, "payment_id")
            .or_else(|| field_str(data, "id"))
            .ok_or_else(|| anyhow!("Payment event missing payment id"))?;
        let subscription_id = field_str(data, "subscription_id");
        let customer_id = extract_customer_id(data);
        let product_id = field_str(data, "product_id");
        let actual_amount = field_i64(data, "total_amount")
            .or_else(|| field_i64(data, "amount"))
            .or_else(|| field_i64(data, "recurring_pre_tax_amount"));
        let amount = actual_amount.unwrap_or(0);
        let currency = field_str(data, "currency").unwrap_or("INR");
        let mut order_id = data
            .get("metadata")
            .and_then(|value| field_str(value, "order_id"))
            .and_then(|value| ObjectId::parse_str(value).ok());
        if order_id.is_none() {
            if let Some(session_id) =
                field_str(data, "checkout_session_id").or_else(|| field_str(data, "session_id"))
            {
                order_id = self
                    .repo
                    .find_order_by_session(session_id)
                    .await?
                    .and_then(|order| order.id);
            }
        }
        if order_id.is_none() {
            order_id = self
                .repo
                .find_payment_by_dodo_id(payment_id)
                .await?
                .and_then(|payment| payment.order_id);
        }
        let metadata = metadata_document(data.get("metadata"));
        let payment_method = extract_payment_method(data);

        let payment_outcome = payment_event_outcome(event_type);
        let is_success = payment_outcome == PaymentEventOutcome::Succeeded;
        let is_failure = matches!(
            payment_outcome,
            PaymentEventOutcome::Failed | PaymentEventOutcome::Cancelled
        );
        let payment_status = match payment_outcome {
            PaymentEventOutcome::Succeeded => PAYMENT_STATUS_SUCCEEDED,
            PaymentEventOutcome::Failed => PAYMENT_STATUS_FAILED,
            PaymentEventOutcome::Cancelled => PAYMENT_STATUS_CANCELLED,
            PaymentEventOutcome::Processing => PAYMENT_STATUS_PROCESSING,
        };

        let now = DateTime::now();
        let payment = Payment {
            id: None,
            user_id: *user_id,
            order_id,
            subscription_id: None,
            dodo_payment_id: Some(payment_id.to_string()),
            dodo_subscription_id: subscription_id.map(str::to_string),
            dodo_customer_id: customer_id.map(str::to_string),
            amount,
            currency: currency.to_string(),
            status: payment_status.to_string(),
            payment_method,
            invoice_id: field_str(data, "invoice_id").map(str::to_string),
            receipt_url: field_str(data, "receipt_url").map(str::to_string),
            webhook_event_id: None,
            refunded_at: None,
            metadata: metadata.clone(),
            created_at: now,
            updated_at: now,
        };
        self.repo.upsert_payment(payment).await?;

        if is_success {
            if let Some(order_id) = order_id {
                self.repo
                    .complete_order(
                        &order_id,
                        Some(payment_id),
                        subscription_id,
                        actual_amount,
                        Some(currency),
                    )
                    .await?;
            }

            if let Some(subscription_id) = subscription_id {
                let existing_subscription = self
                    .repo
                    .find_subscription_by_dodo_id(subscription_id)
                    .await?;
                let is_stale = event_is_stale(
                    event_timestamp,
                    existing_subscription
                        .as_ref()
                        .and_then(|subscription| subscription.last_provider_event_at),
                );
                if !is_stale {
                    self.repo
                        .activate_user_pro(
                            user_id,
                            customer_id,
                            Some(subscription_id),
                            SUBSCRIPTION_STATUS_ACTIVE,
                        )
                        .await?;
                }
                if !is_stale && existing_subscription.is_none() {
                    let period_end =
                        DateTime::from_millis(now.timestamp_millis() + DEFAULT_PERIOD_MS);
                    let subscription = Subscription {
                        id: None,
                        user_id: *user_id,
                        dodo_subscription_id: subscription_id.to_string(),
                        dodo_customer_id: customer_id.map(str::to_string),
                        dodo_product_id: product_id.map(str::to_string),
                        status: SUBSCRIPTION_STATUS_ACTIVE.to_string(),
                        plan: PLAN_PRO.to_string(),
                        currency: currency.to_string(),
                        amount,
                        billing_interval: "monthly".to_string(),
                        billing_interval_count: 1,
                        current_period_start: Some(now),
                        current_period_end: Some(period_end),
                        grace_period_ends_at: None,
                        next_billing_date: Some(period_end),
                        cancel_at: None,
                        cancel_at_period_end: false,
                        cancelled_at: None,
                        latest_payment_id: Some(payment_id.to_string()),
                        metadata,
                        last_event_at: Some(now),
                        last_provider_event_at: event_timestamp,
                        created_at: now,
                        updated_at: now,
                    };
                    self.repo.upsert_subscription(subscription).await?;
                } else if !is_stale {
                    if let Some(mut subscription) = existing_subscription {
                        subscription.status = SUBSCRIPTION_STATUS_ACTIVE.to_string();
                        subscription.grace_period_ends_at = None;
                        subscription.latest_payment_id = Some(payment_id.to_string());
                        subscription.last_event_at = Some(now);
                        subscription.last_provider_event_at =
                            event_timestamp.or(subscription.last_provider_event_at);
                        subscription.updated_at = now;
                        self.repo.upsert_subscription(subscription).await?;
                    }
                }
            } else {
                self.repo
                    .activate_user_pro(user_id, customer_id, None, SUBSCRIPTION_STATUS_ACTIVE)
                    .await?;
            }
        } else if is_failure {
            let existing_subscription = if let Some(subscription_id) = subscription_id {
                self.repo
                    .find_subscription_by_dodo_id(subscription_id)
                    .await?
            } else {
                None
            };
            let is_stale = event_is_stale(
                event_timestamp,
                existing_subscription
                    .as_ref()
                    .and_then(|subscription| subscription.last_provider_event_at),
            );

            if !is_stale {
                if let Some(order_id) = order_id {
                    let reason = match payment_outcome {
                        PaymentEventOutcome::Cancelled => "payment_cancelled",
                        _ => "payment_failed",
                    };
                    self.repo
                        .abandon_order(&order_id, Some(reason.to_string()))
                        .await?;
                }

                if payment_outcome == PaymentEventOutcome::Failed {
                    if let Some(mut subscription) = existing_subscription {
                        subscription.status = SUBSCRIPTION_STATUS_PAST_DUE.to_string();
                        subscription.grace_period_ends_at = Some(DateTime::from_millis(
                            now.timestamp_millis() + GRACE_PERIOD_MS,
                        ));
                        subscription.last_event_at = Some(now);
                        subscription.last_provider_event_at =
                            event_timestamp.or(subscription.last_provider_event_at);
                        subscription.updated_at = now;
                        self.repo.upsert_subscription(subscription).await?;
                        self.repo
                            .set_user_subscription_status(user_id, SUBSCRIPTION_STATUS_PAST_DUE)
                            .await?;
                    }
                }
            }
        }

        Ok(())
    }

    async fn handle_subscription_event(
        &self,
        event_type: &str,
        data: &Value,
        user_id: &ObjectId,
        event_timestamp: Option<DateTime>,
    ) -> Result<()> {
        let subscription_id = field_str(data, "subscription_id")
            .or_else(|| field_str(data, "id"))
            .ok_or_else(|| anyhow!("Subscription event missing subscription id"))?;
        let existing = self
            .repo
            .find_subscription_by_dodo_id(subscription_id)
            .await?;
        if event_is_stale(
            event_timestamp,
            existing
                .as_ref()
                .and_then(|subscription| subscription.last_provider_event_at),
        ) {
            return Ok(());
        }
        let status = subscription_status_for_event(event_type)
            .or_else(|| subscription_status_from_payload(data))
            .or_else(|| {
                existing
                    .as_ref()
                    .and_then(|sub| normalize_subscription_status(&sub.status))
            });
        let Some(status) = status else {
            return Ok(());
        };
        let now = DateTime::now();

        let customer_id = extract_customer_id(data).map(str::to_string).or_else(|| {
            existing
                .as_ref()
                .and_then(|sub| sub.dodo_customer_id.clone())
        });
        let product_id = field_str(data, "product_id")
            .map(str::to_string)
            .or_else(|| {
                existing
                    .as_ref()
                    .and_then(|sub| sub.dodo_product_id.clone())
            });
        let currency = field_str(data, "currency")
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|sub| sub.currency.clone()))
            .unwrap_or_else(|| "INR".to_string());
        let amount = field_i64(data, "total_amount")
            .or_else(|| field_i64(data, "amount"))
            .or_else(|| field_i64(data, "recurring_pre_tax_amount"))
            .or_else(|| existing.as_ref().map(|sub| sub.amount))
            .unwrap_or(0);
        let billing_interval = field_str(data, "billing_interval")
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|sub| sub.billing_interval.clone()))
            .unwrap_or_else(|| "monthly".to_string());
        let billing_interval_count = field_i64(data, "billing_interval_count")
            .map(|value| value as i32)
            .or_else(|| existing.as_ref().map(|sub| sub.billing_interval_count))
            .unwrap_or(1);
        let current_period_start = parse_datetime_value(data.get("current_period_start"))
            .or_else(|| existing.as_ref().and_then(|sub| sub.current_period_start));
        let current_period_end = parse_datetime_value(data.get("current_period_end"))
            .or_else(|| parse_datetime_value(data.get("next_billing_date")))
            .or_else(|| existing.as_ref().and_then(|sub| sub.current_period_end));
        let next_billing_date = parse_datetime_value(data.get("next_billing_date"))
            .or_else(|| existing.as_ref().and_then(|sub| sub.next_billing_date));
        let cancel_at = parse_datetime_value(data.get("cancel_at"))
            .or_else(|| parse_datetime_value(data.get("cancelled_at")))
            .or_else(|| existing.as_ref().and_then(|sub| sub.cancel_at));
        let cancel_at_period_end = data
            .get("cancel_at_period_end")
            .and_then(Value::as_bool)
            .or_else(|| existing.as_ref().map(|sub| sub.cancel_at_period_end))
            .unwrap_or(false);
        let cancelled_at = if status == SUBSCRIPTION_STATUS_CANCELLED {
            Some(now)
        } else {
            existing.as_ref().and_then(|sub| sub.cancelled_at)
        };
        let payload_grace_end = parse_datetime_value(data.get("past_due_ends_at"))
            .or_else(|| parse_datetime_value(data.get("grace_period_ends_at")));
        let grace_period_ends_at = if matches!(
            status,
            SUBSCRIPTION_STATUS_PAST_DUE | SUBSCRIPTION_STATUS_ON_HOLD
        ) {
            payload_grace_end.or_else(|| {
                Some(DateTime::from_millis(
                    now.timestamp_millis() + GRACE_PERIOD_MS,
                ))
            })
        } else {
            payload_grace_end
        };
        let metadata = {
            let parsed = metadata_document(data.get("metadata"));
            if parsed.is_empty() {
                existing
                    .as_ref()
                    .map(|sub| sub.metadata.clone())
                    .unwrap_or_default()
            } else {
                parsed
            }
        };
        let latest_payment_id = field_str(data, "payment_id")
            .map(str::to_string)
            .or_else(|| {
                existing
                    .as_ref()
                    .and_then(|sub| sub.latest_payment_id.clone())
            });
        let created_at = existing.as_ref().map(|sub| sub.created_at).unwrap_or(now);

        let subscription = Subscription {
            id: existing.as_ref().and_then(|sub| sub.id),
            user_id: *user_id,
            dodo_subscription_id: subscription_id.to_string(),
            dodo_customer_id: customer_id.clone(),
            dodo_product_id: product_id,
            status: status.to_string(),
            plan: PLAN_PRO.to_string(),
            currency,
            amount,
            billing_interval,
            billing_interval_count,
            current_period_start,
            current_period_end,
            grace_period_ends_at,
            next_billing_date,
            cancel_at,
            cancel_at_period_end,
            cancelled_at,
            latest_payment_id,
            metadata,
            last_event_at: Some(now),
            last_provider_event_at: event_timestamp.or_else(|| {
                existing
                    .as_ref()
                    .and_then(|subscription| subscription.last_provider_event_at)
            }),
            created_at,
            updated_at: now,
        };
        self.repo.upsert_subscription(subscription).await?;

        self.recalculate_user_plan(user_id, status).await?;

        Ok(())
    }

    async fn handle_refund_event(&self, data: &Value, user_id: &ObjectId) -> Result<()> {
        let payment_id = field_str(data, "payment_id").or_else(|| field_str(data, "id"));
        let metadata_order_id = data
            .get("metadata")
            .and_then(|value| field_str(value, "order_id"))
            .and_then(|value| ObjectId::parse_str(value).ok());

        let payment = if let Some(payment_id) = payment_id {
            self.repo.mark_payment_refunded(payment_id).await?;
            self.repo.find_payment_by_dodo_id(payment_id).await?
        } else {
            None
        };
        let order_id =
            metadata_order_id.or_else(|| payment.as_ref().and_then(|payment| payment.order_id));
        if let Some(order_id) = order_id {
            self.repo.refund_order(&order_id).await?;
        }

        self.recalculate_user_plan(user_id, SUBSCRIPTION_STATUS_CANCELLED)
            .await
    }

    async fn recalculate_user_plan(&self, user_id: &ObjectId, fallback_status: &str) -> Result<()> {
        let subscriptions = self.repo.find_subscriptions_by_user(user_id).await?;
        let now = DateTime::now();

        if let Some(subscription) = subscriptions
            .into_iter()
            .find(|subscription| subscription_is_entitled(subscription, now))
        {
            self.repo
                .activate_user_pro(
                    user_id,
                    subscription.dodo_customer_id.as_deref(),
                    Some(&subscription.dodo_subscription_id),
                    &subscription.status,
                )
                .await?;
        } else {
            self.repo
                .set_user_plan_free(user_id, fallback_status)
                .await?;
        }

        Ok(())
    }

    fn verify_webhook_signature(&self, headers: &HeaderMap, raw_body: &[u8]) -> Result<()> {
        if self.webhook_secret.trim().is_empty() {
            return Err(anyhow!("Webhook secret is not configured"));
        }

        let webhook_id =
            header_value(headers, "webhook-id").ok_or_else(|| anyhow!("Missing webhook-id"))?;
        let timestamp = header_value(headers, "webhook-timestamp")
            .ok_or_else(|| anyhow!("Missing webhook-timestamp"))?;
        let signature_header = header_value(headers, "webhook-signature")
            .ok_or_else(|| anyhow!("Missing webhook-signature"))?;

        let timestamp_seconds: i64 = timestamp
            .parse()
            .map_err(|_| anyhow!("Invalid webhook timestamp"))?;
        let now_seconds = Utc::now().timestamp();
        if (now_seconds - timestamp_seconds).abs() > 5 * 60 {
            return Err(anyhow!("Webhook timestamp outside allowed tolerance"));
        }

        let secret = self
            .webhook_secret
            .strip_prefix("whsec_")
            .unwrap_or(&self.webhook_secret);
        let key = STANDARD
            .decode(secret)
            .unwrap_or_else(|_| secret.as_bytes().to_vec());
        let body = std::str::from_utf8(raw_body)?;
        let signed_content = format!("{}.{}.{}", webhook_id, timestamp, body);

        let mut mac = Hmac::<Sha256>::new_from_slice(&key)
            .map_err(|_| anyhow!("Invalid webhook signing key"))?;
        mac.update(signed_content.as_bytes());
        let expected = STANDARD.encode(mac.finalize().into_bytes());

        let valid = signature_header.split_whitespace().any(|part| {
            part.split_once(',').is_some_and(|(version, signature)| {
                version == "v1" && constant_time_eq(signature.as_bytes(), expected.as_bytes())
            })
        });

        if !valid {
            return Err(anyhow!("Invalid webhook signature"));
        }

        Ok(())
    }
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.ct_eq(right).into()
}

fn field_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn field_i64(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

fn extract_customer_id(value: &Value) -> Option<&str> {
    field_str(value, "customer_id").or_else(|| {
        value
            .get("customer")
            .and_then(|customer| field_str(customer, "customer_id"))
            .or_else(|| {
                value
                    .get("customer")
                    .and_then(|customer| field_str(customer, "id"))
            })
    })
}

#[derive(Debug, PartialEq, Eq)]
enum PaymentEventOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Processing,
}

fn payment_event_outcome(event_type: &str) -> PaymentEventOutcome {
    match event_type {
        "payment.succeeded" => PaymentEventOutcome::Succeeded,
        "payment.failed" => PaymentEventOutcome::Failed,
        "payment.cancelled" => PaymentEventOutcome::Cancelled,
        _ => PaymentEventOutcome::Processing,
    }
}

fn event_is_stale(incoming: Option<DateTime>, latest: Option<DateTime>) -> bool {
    matches!(
        (incoming, latest),
        (Some(incoming), Some(latest))
            if incoming.timestamp_millis() < latest.timestamp_millis()
    )
}

fn extract_payment_method(value: &Value) -> Option<String> {
    value.get("payment_method").and_then(|payment_method| {
        payment_method
            .as_str()
            .map(str::to_string)
            .or_else(|| field_str(payment_method, "type").map(str::to_string))
            .or_else(|| field_str(payment_method, "payment_method").map(str::to_string))
    })
}

fn metadata_document(value: Option<&Value>) -> Document {
    value
        .and_then(|value| bson::to_document(value).ok())
        .unwrap_or_default()
}

fn parse_datetime_value(value: Option<&Value>) -> Option<DateTime> {
    let value = value?;

    if let Some(text) = value.as_str() {
        if let Ok(parsed) = ChronoDateTime::parse_from_rfc3339(text) {
            return Some(DateTime::from_millis(parsed.timestamp_millis()));
        }
        if let Ok(seconds) = text.parse::<i64>() {
            return Some(DateTime::from_millis(seconds * 1000));
        }
    }

    if let Some(number) = value.as_i64() {
        if number.abs() > 10_000_000_000 {
            return Some(DateTime::from_millis(number));
        }
        return Some(DateTime::from_millis(number * 1000));
    }

    value.as_f64().map(|number| {
        if number.abs() > 10_000_000_000.0 {
            DateTime::from_millis(number as i64)
        } else {
            DateTime::from_millis((number * 1000.0) as i64)
        }
    })
}

fn subscription_status_for_event(event_type: &str) -> Option<&'static str> {
    match event_type {
        "subscription.active"
        | "subscription.renewed"
        | "subscription.plan_changed"
        | "subscription.unpaused" => Some(SUBSCRIPTION_STATUS_ACTIVE),
        "subscription.on_hold" => Some(SUBSCRIPTION_STATUS_ON_HOLD),
        "subscription.past_due" => Some(SUBSCRIPTION_STATUS_PAST_DUE),
        "subscription.paused" => Some(SUBSCRIPTION_STATUS_PAUSED),
        "subscription.cancelled" => Some(SUBSCRIPTION_STATUS_CANCELLED),
        "subscription.expired" => Some(SUBSCRIPTION_STATUS_EXPIRED),
        "subscription.failed" => Some(SUBSCRIPTION_STATUS_FAILED),
        _ => None,
    }
}

fn subscription_status_from_payload(data: &Value) -> Option<&'static str> {
    field_str(data, "status").and_then(normalize_subscription_status)
}

fn normalize_subscription_status(status: &str) -> Option<&'static str> {
    match status.to_ascii_lowercase().as_str() {
        "active" => Some(SUBSCRIPTION_STATUS_ACTIVE),
        "past_due" => Some(SUBSCRIPTION_STATUS_PAST_DUE),
        "on_hold" => Some(SUBSCRIPTION_STATUS_ON_HOLD),
        "paused" => Some(SUBSCRIPTION_STATUS_PAUSED),
        "cancelled" => Some(SUBSCRIPTION_STATUS_CANCELLED),
        "expired" => Some(SUBSCRIPTION_STATUS_EXPIRED),
        "failed" => Some(SUBSCRIPTION_STATUS_FAILED),
        _ => None,
    }
}

fn subscription_is_entitled(subscription: &Subscription, now: DateTime) -> bool {
    match subscription.status.as_str() {
        SUBSCRIPTION_STATUS_ACTIVE => true,
        SUBSCRIPTION_STATUS_PAST_DUE | SUBSCRIPTION_STATUS_ON_HOLD => subscription
            .grace_period_ends_at
            .map(|end| end.timestamp_millis() > now.timestamp_millis())
            .unwrap_or(false),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_subscription(
        status: &str,
        grace_period_ends_at: Option<DateTime>,
        current_period_end: Option<DateTime>,
    ) -> Subscription {
        let now = DateTime::now();
        Subscription {
            id: None,
            user_id: ObjectId::new(),
            dodo_subscription_id: "sub_test".to_string(),
            dodo_customer_id: None,
            dodo_product_id: None,
            status: status.to_string(),
            plan: PLAN_PRO.to_string(),
            currency: "INR".to_string(),
            amount: INR_AMOUNT_PAISE,
            billing_interval: "monthly".to_string(),
            billing_interval_count: 1,
            current_period_start: Some(now),
            current_period_end,
            grace_period_ends_at,
            next_billing_date: None,
            cancel_at: None,
            cancel_at_period_end: false,
            cancelled_at: None,
            latest_payment_id: None,
            metadata: Document::new(),
            last_event_at: None,
            last_provider_event_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn maps_known_subscription_events() {
        assert_eq!(
            subscription_status_for_event("subscription.active"),
            Some(SUBSCRIPTION_STATUS_ACTIVE)
        );
        assert_eq!(
            subscription_status_for_event("subscription.unpaused"),
            Some(SUBSCRIPTION_STATUS_ACTIVE)
        );
        assert_eq!(
            subscription_status_for_event("subscription.renewed"),
            Some(SUBSCRIPTION_STATUS_ACTIVE)
        );
        assert_eq!(
            subscription_status_for_event("subscription.failed"),
            Some(SUBSCRIPTION_STATUS_FAILED)
        );
        assert_eq!(
            subscription_status_for_event("subscription.cancelled"),
            Some(SUBSCRIPTION_STATUS_CANCELLED)
        );
        assert_eq!(
            subscription_status_for_event("subscription.expired"),
            Some(SUBSCRIPTION_STATUS_EXPIRED)
        );
        assert_eq!(
            subscription_status_for_event("subscription.update_payment_method"),
            None
        );
        assert_eq!(subscription_status_for_event("subscription.unknown"), None);
    }

    #[test]
    fn reads_status_from_payload() {
        assert_eq!(
            subscription_status_from_payload(&json!({ "status": "past_due" })),
            Some(SUBSCRIPTION_STATUS_PAST_DUE)
        );
        assert_eq!(
            subscription_status_from_payload(&json!({ "status": "CANCELLED" })),
            Some(SUBSCRIPTION_STATUS_CANCELLED)
        );
        assert_eq!(subscription_status_from_payload(&json!({})), None);
    }

    #[test]
    fn maps_payment_events_to_terminal_outcomes() {
        assert_eq!(
            payment_event_outcome("payment.succeeded"),
            PaymentEventOutcome::Succeeded
        );
        assert_eq!(
            payment_event_outcome("payment.failed"),
            PaymentEventOutcome::Failed
        );
        assert_eq!(
            payment_event_outcome("payment.cancelled"),
            PaymentEventOutcome::Cancelled
        );
        assert_eq!(
            payment_event_outcome("payment.processing"),
            PaymentEventOutcome::Processing
        );
    }

    #[test]
    fn ignores_older_subscription_events() {
        let latest = DateTime::from_millis(2_000);
        assert!(event_is_stale(
            Some(DateTime::from_millis(1_000)),
            Some(latest)
        ));
        assert!(!event_is_stale(
            Some(DateTime::from_millis(3_000)),
            Some(latest)
        ));
        assert!(!event_is_stale(Some(latest), Some(latest)));
        assert!(!event_is_stale(None, Some(latest)));
    }

    #[test]
    fn failed_subscription_is_never_entitled() {
        let now = DateTime::now();
        let subscription = test_subscription(
            SUBSCRIPTION_STATUS_FAILED,
            Some(DateTime::from_millis(
                now.timestamp_millis() + GRACE_PERIOD_MS,
            )),
            Some(DateTime::from_millis(
                now.timestamp_millis() + GRACE_PERIOD_MS,
            )),
        );

        assert!(!subscription_is_entitled(&subscription, now));
    }

    #[test]
    fn grace_period_controls_past_due_access() {
        let now = DateTime::now();
        let with_grace = test_subscription(
            SUBSCRIPTION_STATUS_PAST_DUE,
            Some(DateTime::from_millis(
                now.timestamp_millis() + GRACE_PERIOD_MS,
            )),
            None,
        );
        let expired_grace = test_subscription(
            SUBSCRIPTION_STATUS_ON_HOLD,
            Some(DateTime::from_millis(now.timestamp_millis() - 1)),
            None,
        );
        let no_grace = test_subscription(SUBSCRIPTION_STATUS_PAST_DUE, None, None);

        assert!(subscription_is_entitled(&with_grace, now));
        assert!(!subscription_is_entitled(&expired_grace, now));
        assert!(!subscription_is_entitled(&no_grace, now));
    }

    #[test]
    fn cancelled_is_never_entitled() {
        let now = DateTime::now();
        let future_end = test_subscription(
            SUBSCRIPTION_STATUS_CANCELLED,
            None,
            Some(DateTime::from_millis(now.timestamp_millis() + 60_000)),
        );
        let past_end = test_subscription(
            SUBSCRIPTION_STATUS_CANCELLED,
            None,
            Some(DateTime::from_millis(now.timestamp_millis() - 1)),
        );

        assert!(!subscription_is_entitled(&future_end, now));
        assert!(!subscription_is_entitled(&past_end, now));
    }
}
