use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: String,
    pub db_path: PathBuf,
    pub session_ttl_days: i64,
    pub invite_ttl_hours: i64,
    pub max_body_bytes: usize,
    pub auth_rate_limit_per_min: usize,
    pub allow_registration: bool,
}

fn resolve_bind_addr(bind_env: Option<&str>, port_env: Option<&str>) -> String {
    if let Some(bind) = bind_env.map(str::trim).filter(|s| !s.is_empty()) {
        return bind.to_string();
    }
    if let Some(port) = port_env
        .map(str::trim)
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p > 0)
    {
        return format!("0.0.0.0:{port}");
    }
    "127.0.0.1:8080".to_string()
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let bind_env = env::var("GEMA_BIND_ADDR").ok();
        let port_env = env::var("PORT").ok();
        let bind_addr = resolve_bind_addr(bind_env.as_deref(), port_env.as_deref());

        let db_path = env::var("GEMA_DB_PATH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data/gema-server.db"));

        let session_ttl_days = env::var("GEMA_SESSION_TTL_DAYS")
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(30)
            .clamp(1, 365);

        let invite_ttl_hours = env::var("GEMA_INVITE_TTL_HOURS")
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(24)
            .clamp(1, 720);

        let max_body_bytes = env::var("GEMA_MAX_BODY_BYTES")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(4 * 1024 * 1024)
            .clamp(64 * 1024, 32 * 1024 * 1024);

        let auth_rate_limit_per_min = env::var("GEMA_AUTH_RATE_LIMIT")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(30);

        let allow_registration = env::var("GEMA_ALLOW_REGISTRATION")
            .ok()
            .map(|s| {
                !matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);

        Self {
            bind_addr,
            db_path,
            session_ttl_days,
            invite_ttl_hours,
            max_body_bytes,
            auth_rate_limit_per_min,
            allow_registration,
        }
    }

    pub fn for_test(db_path: PathBuf) -> Self {
        Self {
            bind_addr: "127.0.0.1:0".to_string(),
            db_path,
            session_ttl_days: 30,
            invite_ttl_hours: 24,
            max_body_bytes: 4 * 1024 * 1024,
            auth_rate_limit_per_min: 100,
            allow_registration: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_bind_addr;

    #[test]
    fn resolve_bind_addr_prefers_explicit_bind_then_port_then_localhost() {
        assert_eq!(
            resolve_bind_addr(Some("10.0.0.5:9090"), Some("3000")),
            "10.0.0.5:9090"
        );
        assert_eq!(resolve_bind_addr(Some("   "), Some("3000")), "0.0.0.0:3000");
        assert_eq!(resolve_bind_addr(None, Some("8080")), "0.0.0.0:8080");
        assert_eq!(resolve_bind_addr(None, Some("0")), "127.0.0.1:8080");
        assert_eq!(resolve_bind_addr(None, Some("bad")), "127.0.0.1:8080");
        assert_eq!(resolve_bind_addr(None, None), "127.0.0.1:8080");
    }
}
