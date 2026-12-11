use std::future::Future;

use axum::{
    extract::FromRequestParts,
    http::{header::AUTHORIZATION, request::Parts, StatusCode},
    Json,
};
use loco_rs::app::AppContext;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::{dashboard_dtos::ApiErrorDto, dashboard_settings::DashboardSettings};

/// Authenticated dashboard role resolved from a bearer token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorRole {
    Admin,
    Viewer,
}

impl OperatorRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Viewer => "viewer",
        }
    }

    #[must_use]
    pub const fn can_trigger(self) -> bool {
        matches!(self, Self::Admin)
    }

    #[must_use]
    pub const fn can_manage_schedule(self) -> bool {
        matches!(self, Self::Admin)
    }

    #[must_use]
    pub const fn can_manage_config(self) -> bool {
        matches!(self, Self::Admin)
    }
}

/// Extractor requiring any valid dashboard bearer token (`Admin` or `Viewer`).
#[derive(Debug, Clone, Copy)]
pub struct AuthenticatedOperator {
    pub role: OperatorRole,
}

/// Extractor requiring `OperatorRole::Admin` (`403` for `Viewer`).
#[derive(Debug, Clone, Copy)]
pub struct AdminOperator;

type AuthRejection = (StatusCode, Json<ApiErrorDto>);

fn reject(status: StatusCode, message: &str) -> AuthRejection {
    (
        status,
        Json(ApiErrorDto {
            error: message.to_owned(),
        }),
    )
}

fn extract_bearer(parts: &Parts) -> Option<&str> {
    let raw = parts.headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let trimmed = token.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn constant_time_match(candidate: &str, expected: &str) -> bool {
    let a = Sha256::digest(candidate.as_bytes());
    let b = Sha256::digest(expected.as_bytes());
    bool::from(a.ct_eq(&b))
}

fn resolve_role(token: &str, settings: &DashboardSettings) -> Option<OperatorRole> {
    if constant_time_match(token, settings.admin_token.expose()) {
        return Some(OperatorRole::Admin);
    }
    if let Some(viewer) = &settings.viewer_token {
        if constant_time_match(token, viewer.expose()) {
            return Some(OperatorRole::Viewer);
        }
    }
    None
}

impl FromRequestParts<AppContext> for AuthenticatedOperator {
    type Rejection = AuthRejection;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppContext,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let res = (|| {
            let settings = DashboardSettings::from_context(state).map_err(|err| {
                tracing::error!(error = %err, "dashboard auth configuration invalid");
                reject(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "dashboard authentication is not configured",
                )
            })?;
            let token = extract_bearer(parts).ok_or_else(|| {
                reject(
                    StatusCode::UNAUTHORIZED,
                    "missing or malformed bearer token",
                )
            })?;
            let role = resolve_role(token, &settings)
                .ok_or_else(|| reject(StatusCode::UNAUTHORIZED, "invalid dashboard token"))?;
            Ok(Self { role })
        })();
        std::future::ready(res)
    }
}

impl FromRequestParts<AppContext> for AdminOperator {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppContext,
    ) -> Result<Self, Self::Rejection> {
        let op = AuthenticatedOperator::from_request_parts(parts, state).await?;
        if op.role != OperatorRole::Admin {
            return Err(reject(
                StatusCode::FORBIDDEN,
                "forbidden: admin role required",
            ));
        }
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::backups::public::SecretString;

    #[test]
    fn resolves_admin_viewer_and_rejects_unknown_in_constant_time() {
        let settings = DashboardSettings {
            admin_token: SecretString::new("admin-secret-token-001"),
            viewer_token: Some(SecretString::new("viewer-secret-token-001")),
        };
        assert_eq!(
            resolve_role("admin-secret-token-001", &settings),
            Some(OperatorRole::Admin)
        );
        assert_eq!(
            resolve_role("viewer-secret-token-001", &settings),
            Some(OperatorRole::Viewer)
        );
        assert_eq!(resolve_role("wrong-token", &settings), None);
        assert_eq!(resolve_role("", &settings), None);
    }
}
