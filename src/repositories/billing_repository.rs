use crate::models::billing_model::{
    ORDER_STATUS_ABANDONED, ORDER_STATUS_COMPLETED, ORDER_STATUS_PENDING, ORDER_STATUS_REFUNDED,
    Order, PAYMENT_STATUS_REFUNDED, PLAN_FREE, PLAN_PRO, Payment, Subscription,
    WEBHOOK_STATUS_FAILED, WEBHOOK_STATUS_PROCESSED, WEBHOOK_STATUS_PROCESSING, WebhookEvent,
};
use anyhow::{Result, anyhow};
use bson::{Bson, DateTime, Document, doc, oid::ObjectId};
use futures::TryStreamExt;
use mongodb::{Collection, Database};

#[derive(Clone)]
pub struct BillingRepository {
    order_collection: Collection<Order>,
    subscription_collection: Collection<Subscription>,
    payment_collection: Collection<Payment>,
    webhook_collection: Collection<WebhookEvent>,
    user_collection: Collection<Document>,
}

pub enum WebhookClaim {
    Process(ObjectId),
    Reprocess(ObjectId),
    Duplicate,
}

impl BillingRepository {
    pub fn new(db: &Database) -> Self {
        Self {
            order_collection: db.collection::<Order>("orders"),
            subscription_collection: db.collection::<Subscription>("subscriptions"),
            payment_collection: db.collection::<Payment>("payments"),
            webhook_collection: db.collection::<WebhookEvent>("webhook_events"),
            user_collection: db.collection::<Document>("users"),
        }
    }

    pub async fn create_order(&self, mut order: Order) -> Result<Order> {
        let insert_result = self.order_collection.insert_one(&order).await?;
        if let Some(inserted_id) = insert_result.inserted_id.as_object_id() {
            order.id = Some(inserted_id);
        }
        Ok(order)
    }

    pub async fn update_order_checkout(
        &self,
        order_id: &ObjectId,
        session_id: &str,
        checkout_url: &str,
        expires_at: Option<DateTime>,
    ) -> Result<()> {
        let mut set = doc! {
            "dodo_checkout_session_id": session_id,
            "checkout_url": checkout_url,
            "updated_at": DateTime::now(),
        };
        if let Some(expires_at) = expires_at {
            set.insert("expires_at", expires_at);
        }

        self.order_collection
            .update_one(doc! { "_id": order_id }, doc! { "$set": set })
            .await?;
        Ok(())
    }

    pub async fn find_order_by_id(&self, order_id: &ObjectId) -> Result<Option<Order>> {
        let order = self
            .order_collection
            .find_one(doc! { "_id": order_id })
            .await?;
        Ok(order)
    }

    pub async fn find_order_by_session(&self, session_id: &str) -> Result<Option<Order>> {
        let order = self
            .order_collection
            .find_one(doc! { "dodo_checkout_session_id": session_id })
            .await?;
        Ok(order)
    }

    pub async fn complete_order(
        &self,
        order_id: &ObjectId,
        payment_id: Option<&str>,
        subscription_id: Option<&str>,
        amount: Option<i64>,
        currency: Option<&str>,
    ) -> Result<()> {
        let mut set = doc! {
            "status": ORDER_STATUS_COMPLETED,
            "failure_reason": Bson::Null,
            "updated_at": DateTime::now(),
        };
        if let Some(payment_id) = payment_id {
            set.insert("dodo_payment_id", payment_id);
        }
        if let Some(subscription_id) = subscription_id {
            set.insert("dodo_subscription_id", subscription_id);
        }
        if let Some(amount) = amount {
            set.insert("amount", amount);
        }
        if let Some(currency) = currency {
            set.insert("currency", currency);
        }

        self.order_collection
            .update_one(
                doc! {
                    "_id": order_id,
                    "status": { "$in": [ORDER_STATUS_PENDING, ORDER_STATUS_ABANDONED] },
                },
                doc! { "$set": set },
            )
            .await?;
        Ok(())
    }

    pub async fn abandon_order(&self, order_id: &ObjectId, reason: Option<String>) -> Result<()> {
        let mut set = doc! {
            "status": ORDER_STATUS_ABANDONED,
            "updated_at": DateTime::now(),
        };
        if let Some(reason) = reason {
            set.insert("failure_reason", reason);
        }

        self.order_collection
            .update_one(
                doc! { "_id": order_id, "status": ORDER_STATUS_PENDING },
                doc! { "$set": set },
            )
            .await?;
        Ok(())
    }

    pub async fn refund_order(&self, order_id: &ObjectId) -> Result<()> {
        self.order_collection
            .update_one(
                doc! { "_id": order_id },
                doc! { "$set": {
                    "status": ORDER_STATUS_REFUNDED,
                    "updated_at": DateTime::now(),
                }},
            )
            .await?;
        Ok(())
    }

    pub async fn claim_webhook(&self, event: WebhookEvent) -> Result<WebhookClaim> {
        match self.webhook_collection.insert_one(&event).await {
            Ok(insert_result) => {
                let event_id = insert_result
                    .inserted_id
                    .as_object_id()
                    .ok_or_else(|| anyhow!("Webhook event insert returned non-ObjectId id"))?;
                Ok(WebhookClaim::Process(event_id))
            }
            Err(err) => {
                let message = err.to_string();
                if !message.contains("E11000") && !message.to_lowercase().contains("duplicate key")
                {
                    return Err(err.into());
                }

                let existing = self
                    .webhook_collection
                    .find_one(doc! { "webhook_id": &event.webhook_id })
                    .await?
                    .ok_or_else(|| {
                        anyhow!("Duplicate webhook insert but existing event missing")
                    })?;

                let event_id = existing
                    .id
                    .ok_or_else(|| anyhow!("Existing webhook event missing id"))?;
                let age_ms =
                    DateTime::now().timestamp_millis() - existing.received_at.timestamp_millis();
                let is_stale_processing =
                    existing.status == WEBHOOK_STATUS_PROCESSING && age_ms > 5 * 60 * 1000;

                if existing.status == WEBHOOK_STATUS_FAILED || is_stale_processing {
                    self.webhook_collection
                        .update_one(
                            doc! { "_id": event_id },
                            doc! {
                                "$set": { "status": WEBHOOK_STATUS_PROCESSING },
                                "$unset": { "last_error": "", "processed_at": "" },
                            },
                        )
                        .await?;
                    Ok(WebhookClaim::Reprocess(event_id))
                } else {
                    Ok(WebhookClaim::Duplicate)
                }
            }
        }
    }

    pub async fn finish_webhook(
        &self,
        event_id: &ObjectId,
        success: bool,
        last_error: Option<String>,
    ) -> Result<()> {
        let update = if success {
            doc! {
                "$set": {
                    "status": WEBHOOK_STATUS_PROCESSED,
                    "processed_at": DateTime::now(),
                    "last_error": Bson::Null,
                }
            }
        } else {
            doc! {
                "$set": {
                    "status": WEBHOOK_STATUS_FAILED,
                    "last_error": last_error.unwrap_or_else(|| "unknown".to_string()),
                }
            }
        };

        self.webhook_collection
            .update_one(doc! { "_id": event_id }, update)
            .await?;
        Ok(())
    }

    pub async fn find_subscription_by_dodo_id(
        &self,
        subscription_id: &str,
    ) -> Result<Option<Subscription>> {
        let subscription = self
            .subscription_collection
            .find_one(doc! { "dodo_subscription_id": subscription_id })
            .await?;
        Ok(subscription)
    }

    pub async fn find_subscriptions_by_user(
        &self,
        user_id: &ObjectId,
    ) -> Result<Vec<Subscription>> {
        let mut cursor = self
            .subscription_collection
            .find(doc! { "user_id": user_id })
            .await?;
        let mut subscriptions = Vec::new();
        while let Some(subscription) = cursor.try_next().await? {
            subscriptions.push(subscription);
        }
        Ok(subscriptions)
    }

    pub async fn upsert_subscription(
        &self,
        mut subscription: Subscription,
    ) -> Result<Subscription> {
        let existing = self
            .subscription_collection
            .find_one(doc! { "dodo_subscription_id": &subscription.dodo_subscription_id })
            .await?;

        if let Some(existing) = existing {
            subscription.id = existing.id;
            subscription.created_at = existing.created_at;
            subscription.updated_at = DateTime::now();
            if let Some(id) = subscription.id {
                self.subscription_collection
                    .replace_one(doc! { "_id": id }, &subscription)
                    .await?;
            }
            Ok(subscription)
        } else {
            let insert_result = self
                .subscription_collection
                .insert_one(&subscription)
                .await?;
            if let Some(inserted_id) = insert_result.inserted_id.as_object_id() {
                subscription.id = Some(inserted_id);
            }
            Ok(subscription)
        }
    }

    pub async fn find_payment_by_dodo_id(&self, payment_id: &str) -> Result<Option<Payment>> {
        let payment = self
            .payment_collection
            .find_one(doc! { "dodo_payment_id": payment_id })
            .await?;
        Ok(payment)
    }

    pub async fn upsert_payment(&self, mut payment: Payment) -> Result<Payment> {
        let existing = if let Some(payment_id) = payment.dodo_payment_id.as_deref() {
            self.find_payment_by_dodo_id(payment_id).await?
        } else {
            None
        };

        if let Some(existing) = existing {
            payment.id = existing.id;
            payment.created_at = existing.created_at;
            payment.updated_at = DateTime::now();
            if let Some(id) = payment.id {
                self.payment_collection
                    .replace_one(doc! { "_id": id }, &payment)
                    .await?;
            }
            Ok(payment)
        } else {
            let insert_result = self.payment_collection.insert_one(&payment).await?;
            if let Some(inserted_id) = insert_result.inserted_id.as_object_id() {
                payment.id = Some(inserted_id);
            }
            Ok(payment)
        }
    }

    pub async fn mark_payment_refunded(&self, payment_id: &str) -> Result<()> {
        self.payment_collection
            .update_one(
                doc! { "dodo_payment_id": payment_id },
                doc! { "$set": {
                    "status": PAYMENT_STATUS_REFUNDED,
                    "refunded_at": DateTime::now(),
                    "updated_at": DateTime::now(),
                }},
            )
            .await?;
        Ok(())
    }

    pub async fn activate_user_pro(
        &self,
        user_id: &ObjectId,
        customer_id: Option<&str>,
        subscription_id: Option<&str>,
        subscription_status: &str,
    ) -> Result<()> {
        let now = DateTime::now();
        let mut set = doc! {
            "plan": PLAN_PRO,
            "subscription_status": subscription_status,
            "plan_updated_at": now,
            "updated_at": now,
        };
        if let Some(customer_id) = customer_id {
            set.insert("dodo_customer_id", customer_id);
        }
        if let Some(subscription_id) = subscription_id {
            set.insert("active_subscription_id", subscription_id);
        }

        self.user_collection
            .update_one(doc! { "_id": user_id }, doc! { "$set": set })
            .await?;
        Ok(())
    }

    pub async fn set_user_plan_free(
        &self,
        user_id: &ObjectId,
        subscription_status: &str,
    ) -> Result<()> {
        let now = DateTime::now();
        self.user_collection
            .update_one(
                doc! { "_id": user_id },
                doc! { "$set": {
                    "plan": PLAN_FREE,
                    "active_subscription_id": Bson::Null,
                    "subscription_status": subscription_status,
                    "plan_updated_at": now,
                    "updated_at": now,
                }},
            )
            .await?;
        Ok(())
    }

    pub async fn set_user_subscription_status(
        &self,
        user_id: &ObjectId,
        subscription_status: &str,
    ) -> Result<()> {
        let now = DateTime::now();
        self.user_collection
            .update_one(
                doc! { "_id": user_id },
                doc! { "$set": {
                    "subscription_status": subscription_status,
                    "plan_updated_at": now,
                    "updated_at": now,
                }},
            )
            .await?;
        Ok(())
    }

    pub async fn find_user_id_by_customer_id(&self, customer_id: &str) -> Result<Option<ObjectId>> {
        let user = self
            .user_collection
            .find_one(doc! { "dodo_customer_id": customer_id })
            .await?;
        Ok(user.and_then(|doc| doc.get_object_id("_id").ok()))
    }
}
