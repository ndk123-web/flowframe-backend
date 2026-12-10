use crate::utils::period::current_period_key;
use anyhow::{anyhow, Result};
use bson::{doc, oid::ObjectId, Bson, DateTime, Document};
use futures::TryStreamExt;
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};

pub const MIGRATION_VERSION: &str = "2026-12-billing-schema-v1";

#[derive(Debug, Default, Clone)]
pub struct MigrationReport {
    pub dry_run: bool,
    pub already_applied: bool,
    pub users_missing_plan: u64,
    pub ai_usage_missing_period: u64,
    pub duplicate_ai_usage_groups: u64,
    pub duplicate_ai_usage_extra_docs: u64,
    pub duplicate_docs_removed: u64,
    pub old_indexes_dropped: Vec<String>,
    pub indexes_ensured: Vec<String>,
    pub warnings: Vec<String>,
}

impl MigrationReport {
    pub fn print(&self) {
        println!("──────── BILLING MIGRATION REPORT ────────");
        println!("mode: {}", if self.dry_run { "DRY-RUN (no writes)" } else { "APPLY" });
        println!("already applied: {}", self.already_applied);
        println!("users missing plan: {}", self.users_missing_plan);
        println!("ai_usages missing period_key: {}", self.ai_usage_missing_period);
        println!("duplicate (user_id, period_key) groups: {}", self.duplicate_ai_usage_groups);
        println!("duplicate extra docs: {}", self.duplicate_ai_usage_extra_docs);
        println!("duplicate docs removed: {}", self.duplicate_docs_removed);
        for name in &self.old_indexes_dropped {
            println!("dropped index: {}", name);
        }
        for name in &self.indexes_ensured {
            println!("ensured index: {}", name);
        }
        for warning in &self.warnings {
            println!("WARN: {}", warning);
        }
        println!("──────────────────────────────────────────");
    }
}

struct DuplicateGroup {
    user_id: ObjectId,
    period_key: String,
    count: u64,
    total_requests: i64,
}

pub async fn run_migrations(db: &Database, dry_run: bool) -> Result<MigrationReport> {
    let mut report = MigrationReport {
        dry_run,
        ..Default::default()
    };

    let migrations: Collection<Document> = db.collection("schema_migrations");
    let applied = migrations
        .find_one(doc! { "_id": MIGRATION_VERSION })
        .await?
        .is_some();
    report.already_applied = applied;

    let users: Collection<Document> = db.collection("users");
    report.users_missing_plan = users
        .count_documents(doc! {
            "$or": [
                { "plan": { "$exists": false } },
                { "plan": Bson::Null },
                { "plan": "" },
            ]
        })
        .await?;

    let ai_usage: Collection<Document> = db.collection("ai_usages");
    report.ai_usage_missing_period = ai_usage
        .count_documents(doc! {
            "$or": [
                { "period_key": { "$exists": false } },
                { "period_key": Bson::Null },
                { "period_key": "" },
            ]
        })
        .await?;

    let duplicates = detect_duplicate_ai_usage(db).await?;
    report.duplicate_ai_usage_groups = duplicates.len() as u64;
    report.duplicate_ai_usage_extra_docs = duplicates
        .iter()
        .map(|group| group.count.saturating_sub(1))
        .sum();

    if !applied {
        if dry_run {
            report
                .warnings
                .push("dry-run: no users/ai_usages documents were modified".to_string());
            report
                .warnings
                .push("dry-run: no duplicates were consolidated".to_string());
        } else {
            backfill_users_plan(&users, &mut report).await?;
            backfill_ai_usage_period(&ai_usage, &mut report).await?;
            consolidate_duplicate_ai_usage(db, &duplicates, &mut report).await?;

            let remaining = detect_duplicate_ai_usage(db).await?;
            if !remaining.is_empty() {
                report.warnings.push(format!(
                    "{} duplicate (user_id, period_key) groups still remain; unique index not created",
                    remaining.len()
                ));
                return Err(anyhow!(
                    "Cannot create unique ai_usages index: duplicate (user_id, period_key) records remain"
                ));
            }
        }
    }

    drop_legacy_ai_usage_indexes(db, &mut report).await?;
    ensure_indexes(db, dry_run, &mut report).await?;

    if !dry_run && !applied {
        migrations
            .update_one(
                doc! { "_id": MIGRATION_VERSION },
                doc! {
                    "$setOnInsert": {
                        "applied_at": DateTime::now(),
                        "description": "Additive billing schema, plan defaults, UTC monthly ai_usages period_key",
                    }
                },
            )
            .upsert(true)
            .await?;
    }

    Ok(report)
}

async fn backfill_users_plan(users: &Collection<Document>, report: &mut MigrationReport) -> Result<()> {
    let now = DateTime::now();
    let result = users
        .update_many(
            doc! {
                "$or": [
                    { "plan": { "$exists": false } },
                    { "plan": Bson::Null },
                    { "plan": "" },
                ]
            },
            doc! {
                "$set": {
                    "plan": "free",
                    "plan_updated_at": now,
                }
            },
        )
        .await?;

    println!("users backfilled with plan=free: {}", result.modified_count);
    if result.modified_count == 0 {
        report
            .warnings
            .push("no users required a plan backfill".to_string());
    }
    Ok(())
}

async fn backfill_ai_usage_period(
    ai_usage: &Collection<Document>,
    report: &mut MigrationReport,
) -> Result<()> {
    let period = current_period_key();
    let result = ai_usage
        .update_many(
            doc! {
                "$or": [
                    { "period_key": { "$exists": false } },
                    { "period_key": Bson::Null },
                    { "period_key": "" },
                ]
            },
            doc! { "$set": { "period_key": period } },
        )
        .await?;

    println!("ai_usages backfilled with period_key: {}", result.modified_count);
    if result.modified_count == 0 {
        report
            .warnings
            .push("no ai_usages records required a period_key backfill".to_string());
    }
    Ok(())
}

async fn detect_duplicate_ai_usage(db: &Database) -> Result<Vec<DuplicateGroup>> {
    let ai_usage: Collection<Document> = db.collection("ai_usages");
    let current_period = current_period_key();

    let pipeline = vec![
        doc! {
            "$addFields": {
                "_effective_period": {
                    "$cond": [
                        { "$eq": [{ "$ifNull": ["$period_key", ""] }, ""] },
                        current_period,
                        "$period_key",
                    ]
                }
            }
        },
        doc! {
            "$group": {
                "_id": { "user_id": "$user_id", "period_key": "$_effective_period" },
                "count": { "$sum": 1 },
                "total_requests": { "$sum": { "$ifNull": ["$request_count", 0] } },
            }
        },
        doc! { "$match": { "count": { "$gt": 1 } } },
    ];

    let mut cursor = ai_usage.aggregate(pipeline).await?;
    let mut groups = Vec::new();
    while let Some(raw) = cursor.try_next().await? {
        let id_doc = raw.get_document("_id")?;
        let user_id = id_doc.get_object_id("user_id")?;
        let period_key = id_doc.get_str("period_key")?.to_string();
        groups.push(DuplicateGroup {
            user_id,
            period_key,
            count: bson_to_u64(raw.get("count")),
            total_requests: bson_to_i64(raw.get("total_requests")),
        });
    }
    Ok(groups)
}

async fn consolidate_duplicate_ai_usage(
    db: &Database,
    groups: &[DuplicateGroup],
    report: &mut MigrationReport,
) -> Result<()> {
    let ai_usage: Collection<Document> = db.collection("ai_usages");

    for group in groups {
        let filter = doc! {
            "user_id": group.user_id,
            "period_key": &group.period_key,
        };

        let mut cursor = ai_usage
            .find(filter.clone())
            .sort(doc! { "_id": 1 })
            .await?;

        let mut docs = Vec::new();
        while let Some(doc) = cursor.try_next().await? {
            docs.push(doc);
        }

        if docs.len() <= 1 {
            continue;
        }

        let keeper = &docs[0];
        let keeper_id = keeper.get_object_id("_id")?;

        let mut total: i64 = 0;
        let mut min_created: Option<DateTime> = None;
        let mut max_updated: Option<DateTime> = None;
        let mut delete_ids: Vec<ObjectId> = Vec::new();
        let mut first_previous_count: Option<i64> = None;

        for (index, doc) in docs.iter().enumerate() {
            let count = bson_to_i64(doc.get("request_count"));
            if index == 0 {
                first_previous_count = Some(count);
            }
            total += count;

            if let Ok(created) = doc.get_datetime("created_at") {
                min_created = Some(match min_created {
                    Some(current) if current <= *created => current,
                    _ => *created,
                });
            }
            if let Ok(updated) = doc.get_datetime("updated_at") {
                max_updated = Some(match max_updated {
                    Some(current) if current >= *updated => current,
                    _ => *updated,
                });
            }

            if let Ok(id) = doc.get_object_id("_id") {
                if id != keeper_id {
                    delete_ids.push(id);
                }
            }
        }

        let mut set_doc = doc! { "request_count": total };
        if let Some(created) = min_created {
            set_doc.insert("created_at", created);
        }
        if let Some(updated) = max_updated {
            set_doc.insert("updated_at", updated);
        }

        ai_usage
            .update_one(doc! { "_id": keeper_id }, doc! { "$set": set_doc })
            .await?;

        if !delete_ids.is_empty() {
            let result = ai_usage
                .delete_many(doc! { "_id": { "$in": delete_ids } })
                .await?;
            report.duplicate_docs_removed += result.deleted_count;
        }

        if let Some(previous) = first_previous_count {
            let merged = total - previous;
            println!(
                "consolidated user {} period {}: kept count {}, merged {} extra requests",
                group.user_id, group.period_key, total, merged
            );
        }
    }

    Ok(())
}

async fn drop_legacy_ai_usage_indexes(
    db: &Database,
    report: &mut MigrationReport,
) -> Result<()> {
    let ai_usage: Collection<Document> = db.collection("ai_usages");
    let mut cursor = match ai_usage.list_indexes().await {
        Ok(cursor) => cursor,
        Err(err) if is_namespace_not_found(&err) => {
            if report.dry_run {
                report
                    .warnings
                    .push("dry-run: ai_usages collection does not exist yet".to_string());
            }
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    let mut to_drop = Vec::new();

    while let Some(index) = cursor.try_next().await? {
        let is_single_user_id =
            index.keys.len() == 1 && index.keys.contains_key("user_id");
        if !is_single_user_id {
            continue;
        }
        let unique = index
            .options
            .as_ref()
            .and_then(|options| options.unique)
            .unwrap_or(false);
        if !unique {
            continue;
        }
        let name = index
            .options
            .as_ref()
            .and_then(|options| options.name.clone())
            .unwrap_or_else(|| "user_id_1".to_string());
        to_drop.push(name);
    }

    for name in to_drop {
        if report.dry_run {
            report
                .warnings
                .push(format!("dry-run: would drop legacy unique index '{}'", name));
        } else {
            ai_usage.drop_index(&name).await?;
            report.old_indexes_dropped.push(name);
        }
    }

    Ok(())
}

async fn ensure_indexes(
    db: &Database,
    dry_run: bool,
    report: &mut MigrationReport,
) -> Result<()> {
    ensure_index(
        db,
        "users",
        doc! { "dodo_customer_id": 1 },
        true,
        true,
        "uniq_users_dodo_customer_id",
        report,
    )
    .await?;

    ensure_index(
        db,
        "ai_usages",
        doc! { "user_id": 1, "period_key": 1 },
        true,
        false,
        "uniq_ai_usage_user_period",
        report,
    )
    .await?;

    ensure_index(
        db,
        "orders",
        doc! { "dodo_checkout_session_id": 1 },
        true,
        true,
        "uniq_orders_checkout_session",
        report,
    )
    .await?;
    ensure_index(
        db,
        "orders",
        doc! { "user_id": 1, "created_at": -1 },
        false,
        false,
        "idx_orders_user_created",
        report,
    )
    .await?;

    ensure_index(
        db,
        "subscriptions",
        doc! { "dodo_subscription_id": 1 },
        true,
        false,
        "uniq_subscriptions_dodo_id",
        report,
    )
    .await?;
    ensure_index(
        db,
        "subscriptions",
        doc! { "user_id": 1, "status": 1 },
        false,
        false,
        "idx_subscriptions_user_status",
        report,
    )
    .await?;

    ensure_index(
        db,
        "payments",
        doc! { "dodo_payment_id": 1 },
        true,
        true,
        "uniq_payments_dodo_id",
        report,
    )
    .await?;
    ensure_index(
        db,
        "payments",
        doc! { "webhook_event_id": 1 },
        true,
        true,
        "uniq_payments_webhook_event",
        report,
    )
    .await?;
    ensure_index(
        db,
        "payments",
        doc! { "user_id": 1, "created_at": -1 },
        false,
        false,
        "idx_payments_user_created",
        report,
    )
    .await?;

    ensure_index(
        db,
        "webhook_events",
        doc! { "webhook_id": 1 },
        true,
        false,
        "uniq_webhook_events_id",
        report,
    )
    .await?;
    ensure_index(
        db,
        "webhook_events",
        doc! { "status": 1, "received_at": 1 },
        false,
        false,
        "idx_webhook_events_status_received",
        report,
    )
    .await?;

    if dry_run {
        report
            .warnings
            .push("dry-run: index creation was not performed".to_string());
    }

    Ok(())
}

async fn ensure_index(
    db: &Database,
    collection_name: &str,
    keys: Document,
    unique: bool,
    sparse: bool,
    name: &str,
    report: &mut MigrationReport,
) -> Result<()> {
    let collection: Collection<Document> = db.collection(collection_name);

    let mut already_exists = false;
    let mut conflicting = Vec::new();

    let cursor = match collection.list_indexes().await {
        Ok(cursor) => Some(cursor),
        Err(err) if is_namespace_not_found(&err) => None,
        Err(err) => return Err(err.into()),
    };

    if let Some(mut cursor) = cursor {
        while let Some(index) = cursor.try_next().await? {
            if index.keys != keys {
                continue;
            }

            let existing_unique = index
                .options
                .as_ref()
                .and_then(|options| options.unique)
                .unwrap_or(false);
            let existing_sparse = index
                .options
                .as_ref()
                .and_then(|options| options.sparse)
                .unwrap_or(false);
            let existing_name = index
                .options
                .as_ref()
                .and_then(|options| options.name.clone())
                .unwrap_or_else(|| "unknown".to_string());

            if existing_unique == unique && existing_sparse == sparse {
                already_exists = true;
                break;
            }
            if existing_name != "_id_" {
                conflicting.push(existing_name);
            }
        }
    }

    for conflicting_name in conflicting {
        if report.dry_run {
            report.warnings.push(format!(
                "dry-run: would drop conflicting index '{}.{}'",
                collection_name, conflicting_name
            ));
        } else {
            collection.drop_index(&conflicting_name).await?;
            report
                .old_indexes_dropped
                .push(format!("{}.{}", collection_name, conflicting_name));
        }
    }

    if already_exists {
        return Ok(());
    }

    if report.dry_run {
        report.indexes_ensured.push(format!(
            "{}.{}(would create)",
            collection_name, name
        ));
        return Ok(());
    }

    let options = IndexOptions::builder()
        .unique(unique)
        .sparse(sparse)
        .name(name.to_string())
        .build();

    let index_model = IndexModel::builder().keys(keys).options(options).build();
    collection.create_index(index_model).await?;
    report
        .indexes_ensured
        .push(format!("{}.{}", collection_name, name));

    Ok(())
}

fn is_namespace_not_found(err: &mongodb::error::Error) -> bool {
    let message = err.to_string();
    message.contains("NamespaceNotFound") || message.contains("ns does not exist")
}

fn bson_to_i64(value: Option<&Bson>) -> i64 {
    match value {
        Some(Bson::Int32(value)) => *value as i64,
        Some(Bson::Int64(value)) => *value,
        Some(Bson::Double(value)) => *value as i64,
        _ => 0,
    }
}

fn bson_to_u64(value: Option<&Bson>) -> u64 {
    let parsed = bson_to_i64(value);
    if parsed > 0 { parsed as u64 } else { 0 }
}
