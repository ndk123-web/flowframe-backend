pub const FREE_MAX_WORKSPACES: usize = 2;
pub const FREE_MAX_DIAGRAMS_PER_WORKSPACE: usize = 2;
pub const FREE_MAX_NODES_PER_DIAGRAM: usize = 25;
pub const FREE_DAILY_SIMULATIONS: i32 = 30;
pub const FREE_MONTHLY_AI_PROMPTS: i32 = 3;

pub const PRO_MAX_WORKSPACES: usize = 60;
pub const PRO_MAX_DIAGRAMS_PER_WORKSPACE: usize = 100;
pub const PRO_MAX_NODES_PER_DIAGRAM: usize = 500;
pub const PRO_DAILY_SIMULATIONS: i32 = 300;
pub const PRO_MONTHLY_AI_PROMPTS: i32 = 200;

pub const PRO_OWNER_EMAILS: [&str; 1] = ["navnathkadam284@gmail.com"];

pub fn is_pro_owner_email(email: &str) -> bool {
    let normalized = email.trim().to_lowercase();
    PRO_OWNER_EMAILS
        .iter()
        .any(|owner| owner.eq_ignore_ascii_case(&normalized))
}

pub fn is_pro_plan(plan: &str, email: &str) -> bool {
    let normalized = plan.trim();
    if normalized.eq_ignore_ascii_case("pro") {
        return true;
    }
    if normalized.eq_ignore_ascii_case("free") {
        return false;
    }
    is_pro_owner_email(email)
}

pub fn ai_monthly_limit(plan: &str, email: &str) -> i32 {
    if is_pro_plan(plan, email) {
        PRO_MONTHLY_AI_PROMPTS
    } else {
        FREE_MONTHLY_AI_PROMPTS
    }
}

pub fn workspace_limit(plan: &str, email: &str) -> usize {
    if is_pro_plan(plan, email) {
        PRO_MAX_WORKSPACES
    } else {
        FREE_MAX_WORKSPACES
    }
}

pub fn diagram_limit(plan: &str, email: &str) -> usize {
    if is_pro_plan(plan, email) {
        PRO_MAX_DIAGRAMS_PER_WORKSPACE
    } else {
        FREE_MAX_DIAGRAMS_PER_WORKSPACE
    }
}

pub fn node_limit(plan: &str, email: &str) -> usize {
    if is_pro_plan(plan, email) {
        PRO_MAX_NODES_PER_DIAGRAM
    } else {
        FREE_MAX_NODES_PER_DIAGRAM
    }
}
