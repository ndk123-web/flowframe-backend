use std::env;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub database_name: String,
    pub jwt_secret: String,
    pub gemini_api_keys: Vec<String>,
    pub gemini_model: String,
    pub openrouter_api_key: String,
    pub dodo_api_base: String,
    pub dodo_api_key: String,
    pub dodo_webhook_secret: String,
    pub dodo_product_id_inr: String,
    pub dodo_product_id_usd: String,
    pub frontend_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        let database_url = env::var("MONGODB_URI")
            .unwrap_or_else(|_| "mongodb://localhost:27017".to_string());
        let database_name = env::var("DATABASE_NAME")
            .unwrap_or_else(|_| "flowframe".to_string());
        let jwt_secret = env::var("JWT_SECRET")
            .unwrap_or_else(|_| "default_super_secret_key_12345".to_string());
        let mut gemini_api_keys = Vec::new();
        for name in [
            "GEMINI_API",
            "GEMINI_API_2",
            "GEMINI_API_3",
            "GEMINI_API_4",
        ] {
            if let Ok(key) = env::var(name) {
                let key = key.trim().to_string();
                if !key.is_empty() && !gemini_api_keys.contains(&key) {
                    gemini_api_keys.push(key);
                }
            }
        }
        let gemini_model = env::var("GEMINI_MODEL")
            .unwrap_or_else(|_| "gemini-flash-latest".to_string());
        let openrouter_api_key = env::var("OPENROUTER_API_KEY").unwrap_or_default();
        let dodo_api_base = env::var("DODO_API_BASE")
            .unwrap_or_else(|_| "https://test.dodopayments.com".to_string());
        let dodo_api_key = env::var("DODO_TEST_APIKEY")
            .or_else(|_| env::var("DODO_LIVE_APIKEY"))
            .unwrap_or_default();
        let dodo_webhook_secret = env::var("DODO_WEBHOOK_APIKEY")
            .or_else(|_| env::var("DODO_PRO_WEBHOOK_APIKEY"))
            .unwrap_or_default();
        let dodo_product_id_inr = env::var("DODO_PRO_PRODUCTID")
            .or_else(|_| env::var("DODO_PRO_LIVE_PRODUCTID"))
            .unwrap_or_default();
        let dodo_product_id_usd = env::var("DODO_PRO_PRODUCTID")
            .unwrap_or_default();
        let frontend_url = env::var("FRONTEND_URL")
            .unwrap_or_else(|_| "http://localhost:3000".to_string());

        Self {
            database_url,
            database_name,
            jwt_secret,
            gemini_api_keys,
            gemini_model,
            openrouter_api_key,
            dodo_api_base,
            dodo_api_key,
            dodo_webhook_secret,
            dodo_product_id_inr,
            dodo_product_id_usd,
            frontend_url,
        }
    }
}
