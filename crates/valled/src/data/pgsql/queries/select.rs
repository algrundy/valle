pub const RESOLVE_RELEASE: &str = r#"
SELECT release FROM component_releases
WHERE component_id=$1
  AND (($2::text IS NOT NULL AND version=$2) OR ($2 IS NULL AND active))
LIMIT 1
"#;

pub const RELEASE_EXISTS: &str =
    "SELECT EXISTS(SELECT 1 FROM component_releases WHERE component_id=$1 AND version=$2)";


pub const SELECT_ACTIVE_ECS_SYSTEM_PLAN: &str =
    "SELECT plan FROM active_ecs_system_plans WHERE world_id = $1 AND system_id = $2";