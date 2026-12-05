use thiserror::Error;

const MIN_PROD_SECRET_LEN: usize = 32;
const PLACEHOLDER_SECRET: &str = "supersecret";
const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:8080";

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_host: String,
    pub listen_port: u16,
    pub log_level: String,
    pub log_output: String,
    pub secret: String,
    pub service_secret: String,
    pub is_prod: bool,
    pub database_url: String,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("env config: required environment variable {0} is not set")]
    Missing(&'static str),
    #[error("invalid LISTEN_ADDR {addr:?}: {reason}")]
    InvalidListenAddr { addr: String, reason: String },
    #[error("invalid port in LISTEN_ADDR {addr:?}: {reason}")]
    InvalidPort { addr: String, reason: String },
    #[error("port in LISTEN_ADDR {0:?} out of range (0-65535)")]
    PortOutOfRange(String),
    #[error(
        "{0} must be at least {MIN_PROD_SECRET_LEN} characters and not the .env.example placeholder when APP_ENV=production"
    )]
    WeakSecret(&'static str),
    #[error("SECRET and SERVICE_SECRET must differ when APP_ENV=production")]
    SecretsEqual,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |key: &str| lookup(key).filter(|v| !v.is_empty());
        let get_or = |key: &str, default: &str| get(key).unwrap_or_else(|| default.to_string());
        let require = |key: &'static str| get(key).ok_or(ConfigError::Missing(key));

        let secret = require("SECRET")?;
        let service_secret = require("SERVICE_SECRET")?;
        let database_url = require("DATABASE_URL")?;
        let listen_addr = get_or("LISTEN_ADDR", DEFAULT_LISTEN_ADDR);
        let (listen_host, listen_port) = split_listen_addr(&listen_addr)?;
        let is_prod = get("APP_ENV").as_deref() == Some("production");

        let config = Self {
            listen_host,
            listen_port,
            log_level: get_or("LOG_LEVEL", "INFO"),
            log_output: get_or("LOG_OUTPUT", "stdout"),
            secret,
            service_secret,
            is_prod,
            database_url,
        };
        if config.is_prod {
            config.validate_prod_secrets()?;
        }
        Ok(config)
    }

    fn validate_prod_secrets(&self) -> Result<(), ConfigError> {
        for (name, value) in [("SECRET", &self.secret), ("SERVICE_SECRET", &self.service_secret)] {
            if value == PLACEHOLDER_SECRET || value.len() < MIN_PROD_SECRET_LEN {
                return Err(ConfigError::WeakSecret(name));
            }
        }
        if self.secret == self.service_secret {
            return Err(ConfigError::SecretsEqual);
        }
        Ok(())
    }
}

fn split_listen_addr(addr: &str) -> Result<(String, u16), ConfigError> {
    let invalid = |reason: &str| ConfigError::InvalidListenAddr {
        addr: addr.to_string(),
        reason: reason.to_string(),
    };
    let (host, port) = addr.rsplit_once(':').ok_or_else(|| invalid("missing port"))?;
    let host = match host.strip_prefix('[') {
        Some(inner) => inner
            .strip_suffix(']')
            .ok_or_else(|| invalid("missing ']' in address"))?,
        None if host.contains(':') => return Err(invalid("too many colons in address")),
        None => host,
    };
    let port: i64 = port
        .parse()
        .map_err(|e: std::num::ParseIntError| ConfigError::InvalidPort {
            addr: addr.to_string(),
            reason: e.to_string(),
        })?;
    let port = u16::try_from(port).map_err(|_| ConfigError::PortOutOfRange(addr.to_string()))?;
    Ok((host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);

    const STRONG_SECRET_A: &str = "0123456789abcdef0123456789abcdef";
    const STRONG_SECRET_B: &str = "fedcba9876543210fedcba9876543210";

    fn load(overrides: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let mut env: HashMap<String, String> = [
            ("DATABASE_URL", "postgresql://localhost/db"),
            ("SECRET", "supersecret"),
            ("SERVICE_SECRET", "supersecret"),
            ("LISTEN_ADDR", ""),
            ("APP_ENV", ""),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in overrides {
            env.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_lookup(|key| env.get(key).cloned())
    }

    #[test]
    fn ipv6_listen_addr() {
        let cfg = load(&[("LISTEN_ADDR", "[::1]:9000")]).unwrap();
        assert_eq!((cfg.listen_host.as_str(), cfg.listen_port), ("::1", 9000));
    }

    #[test]
    fn invalid_listen_addr() {
        for addr in ["nonsense", "127.0.0.1:abc", "127.0.0.1:70000", "127.0.0.1:-1"] {
            assert!(load(&[("LISTEN_ADDR", addr)]).is_err(), "LISTEN_ADDR={addr}");
        }
    }

    #[test]
    fn production_secrets() {
        let cases: [Case; 4] = [
            ("placeholder secrets", &[], "SECRET"),
            (
                "short service secret",
                &[("SECRET", STRONG_SECRET_A), ("SERVICE_SECRET", "short")],
                "SERVICE_SECRET",
            ),
            (
                "identical secrets",
                &[("SECRET", STRONG_SECRET_A), ("SERVICE_SECRET", STRONG_SECRET_A)],
                "must differ",
            ),
            (
                "strong distinct secrets",
                &[("SECRET", STRONG_SECRET_A), ("SERVICE_SECRET", STRONG_SECRET_B)],
                "",
            ),
        ];
        for (name, overrides, want_err) in cases {
            let mut env = overrides.to_vec();
            env.push(("APP_ENV", "production"));
            let result = load(&env);
            if want_err.is_empty() {
                assert!(result.unwrap().is_prod, "{name}");
            } else {
                let err = result.unwrap_err().to_string();
                assert!(err.contains(want_err), "{name}: {err}");
            }
        }
    }
}
