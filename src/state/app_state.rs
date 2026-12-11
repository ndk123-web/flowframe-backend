use crate::config::configs::Config;
use crate::repositories::auth_repositories::AuthRepository;
use crate::repositories::billing_repository::BillingRepository;
use crate::repositories::diagram_repository::DiagramRepository;
use crate::repositories::workspace_repository::WorkspaceRepository;
use crate::repositories::ai_repository::AiRepository;
use crate::services::auth_services::AuthService;
use crate::services::billing_services::BillingService;
use crate::services::diagram_services::DiagramService;
use crate::services::workspace_services::WorkspaceService;
use crate::services::ai_services::AiService;
use mongodb::Database;

#[allow(dead_code)]
#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: Database,
    pub auth_service: AuthService,
    pub workspace_service: WorkspaceService,
    pub diagram_service: DiagramService,
    pub ai_service: AiService,
    pub billing_service: BillingService,
}

impl AppState {
    pub fn new(config: Config, db: Database) -> Self {
        let auth_repo = AuthRepository::new(&db);
        let workspace_repo = WorkspaceRepository::new(&db);
        let diagram_repo = DiagramRepository::new(&db);
        let ai_repo = AiRepository::new(&db);
        let billing_repo = BillingRepository::new(&db);

        let auth_service = AuthService::new(auth_repo.clone(), config.jwt_secret.clone());
        let billing_service = BillingService::new(billing_repo, auth_repo.clone(), &config);
        let workspace_service = WorkspaceService::new(
            workspace_repo.clone(),
            diagram_repo.clone(),
            auth_repo.clone(),
        );
        let diagram_service = DiagramService::new(
            diagram_repo.clone(),
            workspace_repo.clone(),
            auth_repo.clone(),
        );
        let ai_service = AiService::new(
            ai_repo,
            auth_repo.clone(),
            workspace_repo.clone(),
            diagram_repo.clone(),
            config.gemini_api_keys.clone(),
            config.gemini_model.clone(),
            config.openrouter_api_key.clone(),
        );

        Self {
            config,
            db,
            auth_service,
            workspace_service,
            diagram_service,
            ai_service,
            billing_service,
        }
    }
}
