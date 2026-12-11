use loco_rs::app::AppContext;
use serde::Deserialize;

use crate::modules::backups::public::{BackupError, SecretString};

const MIN_TOKEN_CHARS: usize = 16;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDashboardSettings {
    admin_token: SecretString,
    #[serde(default)]
    viewer_token: Option<SecretString>,
}

/// Validated dashboard bearer token configuration loaded from `settings.dashboard`.
#[derive(Debug, Clone)]
pub struct DashboardSettings {
    pub admin_token: SecretString,
    pub viewer_token: Option<SecretString>,
}

impl DashboardSettings {
    /// Loads and validates `settings.dashboard` from the Loco application context.
    ///
    /// # Errors
    /// Returns [`BackupError::Config`] if `settings.dashboard` is missing, malformed, or uses weak tokens.
    pub fn from_context(ctx: &AppContext) -> Result<Self, BackupError> {
        let raw = ctx
            .config
            .settings
            .as_ref()
            .and_then(|v| v.get("dashboard"))
            .ok_or_else(|| {
                BackupError::Config("missing settings.dashboard configuration".to_owned())
            })?;
        let parsed: RawDashboardSettings = serde_json::from_value(raw.clone())
            .map_err(|err| BackupError::Config(err.to_string()))?;

        let viewer_token = parsed
            .viewer_token
            .filter(|t| !t.expose().trim().is_empty());
        let settings = Self {
            admin_token: parsed.admin_token,
            viewer_token,
        };
        settings.validate()?;
        Ok(settings)
    }

    /// Validates token length and uniqueness invariants.
    ///
    /// # Errors
    /// Returns [`BackupError::Config`] when tokens are shorter than 16 chars or identical.
    pub fn validate(&self) -> Result<(), BackupError> {
        if self.admin_token.expose().trim().len() < MIN_TOKEN_CHARS {
            return Err(BackupError::Config(
                "dashboard.admin_token must be at least 16 characters".to_owned(),
            ));
        }
        if let Some(viewer) = &self.viewer_token {
            if viewer.expose().trim().len() < MIN_TOKEN_CHARS {
                return Err(BackupError::Config(
                    "dashboard.viewer_token must be at least 16 characters when set".to_owned(),
                ));
            }
            if viewer.expose() == self.admin_token.expose() {
                return Err(BackupError::Config(
                    "dashboard.viewer_token must differ from dashboard.admin_token".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_short_or_duplicate_tokens() {
        let short = DashboardSettings {
            admin_token: SecretString::new("too-short"),
            viewer_token: None,
        };
        assert!(short.validate().is_err());

        let dup = DashboardSettings {
            admin_token: SecretString::new("same-token-value-123"),
            viewer_token: Some(SecretString::new("same-token-value-123")),
        };
        assert!(dup.validate().is_err());

        let ok = DashboardSettings {
            admin_token: SecretString::new("valid-admin-token-123"),
            viewer_token: Some(SecretString::new("valid-viewer-token-123")),
        };
        assert!(ok.validate().is_ok());
    }
}
