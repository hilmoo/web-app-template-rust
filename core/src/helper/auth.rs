use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use connectrpc::interceptor::{StreamRequest, StreamResponse, UnaryRequest, UnaryResponse};
use connectrpc::{ConnectError, Interceptor, Next, NextStream, PayloadStream, RequestContext};
use http::HeaderMap;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::error::AppError;

pub const SESSION_COOKIE_NAME: &str = "session";
/// Lets a service caller act on behalf of a user. Only honoured together with valid service credentials.
pub const SERVICE_USER_ID_HEADER: &str = "x-user-id";

const BEARER_PREFIX: &str = "bearer ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Authenticated,
    Public,
    Service,
}

/// Per-procedure overrides of the default, [`Access::Authenticated`], so new services are protected by default.
pub type AccessPolicy = &'static [(&'static str, Access)];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Principal {
    pub service: bool,
    /// The session's owner, or for service callers the user named in [`SERVICE_USER_ID_HEADER`].
    pub user_id: Option<Uuid>,
}

/// The user the request acts as. Fails when there is none.
pub fn user_id_from_ctx(ctx: &RequestContext) -> Result<Uuid, AppError> {
    ctx.extensions()
        .get::<Principal>()
        .and_then(|p| p.user_id)
        .ok_or_else(|| AppError::unauthorized().with_reason("user session required"))
}

/// Maps a raw session token to the id of its user. Any error means the token is not a valid, unexpired session.
#[async_trait]
pub trait SessionResolver: Send + Sync {
    async fn user_id_by_token(&self, token: &str) -> anyhow::Result<Uuid>;
}

pub struct AuthInterceptor {
    sessions: Arc<dyn SessionResolver>,
    service_secret: String,
    policy: HashMap<&'static str, Access>,
}

impl AuthInterceptor {
    #[must_use]
    pub fn new(sessions: Arc<dyn SessionResolver>, service_secret: &str, policies: &[AccessPolicy]) -> Self {
        let policy = policies.iter().flat_map(|p| p.iter().copied()).collect();
        Self {
            sessions,
            service_secret: service_secret.to_string(),
            policy,
        }
    }

    /// `Ok(None)` means a public procedure was called with unusable credentials, which are ignored
    /// so a stale cookie can't block login.
    pub async fn authenticate(&self, procedure: &str, headers: &HeaderMap) -> Result<Option<Principal>, AppError> {
        let policy = self.policy.get(procedure).copied().unwrap_or(Access::Authenticated);

        let principal = match self.resolve(headers).await {
            Ok(p) => p,
            Err(_) if policy == Access::Public => return Ok(None),
            Err(e) => return Err(e),
        };

        if policy == Access::Service && !principal.service {
            return Err(AppError::forbidden().with_reason("service credentials required"));
        }
        if policy == Access::Authenticated && !principal.service && principal.user_id.is_none() {
            return Err(AppError::unauthorized().with_reason("authentication required"));
        }
        Ok(Some(principal))
    }

    /// No credentials yields an empty [`Principal`] and no error.
    async fn resolve(&self, headers: &HeaderMap) -> Result<Principal, AppError> {
        if let Some(bearer) = bearer_token(headers) {
            let valid =
                !self.service_secret.is_empty() && bool::from(bearer.as_bytes().ct_eq(self.service_secret.as_bytes()));
            if !valid {
                return Err(AppError::unauthorized().with_reason("invalid service credentials"));
            }
            let mut principal = Principal {
                service: true,
                user_id: None,
            };
            if let Some(value) = headers.get(SERVICE_USER_ID_HEADER).and_then(|v| v.to_str().ok())
                && !value.is_empty()
            {
                let user_id = Uuid::parse_str(value).map_err(|_| {
                    AppError::bad_request().with_reason(format!("invalid {SERVICE_USER_ID_HEADER} header"))
                })?;
                principal.user_id = Some(user_id);
            }
            return Ok(principal);
        }

        let Ok(token) = session_token_from_headers(headers) else {
            return Ok(Principal::default());
        };
        let user_id = self.sessions.user_id_by_token(&token).await.map_err(|e| {
            AppError::unauthorized()
                .with_reason("authentication required")
                .with_debug(format!("{e:#}"))
        })?;
        Ok(Principal {
            service: false,
            user_id: Some(user_id),
        })
    }

    async fn apply(&self, ctx: &mut RequestContext) -> Result<(), ConnectError> {
        let procedure = ctx.path().unwrap_or_default().to_string();
        match self.authenticate(&procedure, ctx.headers()).await {
            Ok(Some(principal)) => {
                ctx.extensions_mut().insert(principal);
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e.into_connect()),
        }
    }
}

#[async_trait]
impl Interceptor for AuthInterceptor {
    async fn intercept_unary(&self, mut req: UnaryRequest, next: Next<'_>) -> Result<UnaryResponse, ConnectError> {
        self.apply(&mut req.ctx).await?;
        next.run(req).await
    }

    async fn intercept_streaming(
        &self,
        mut req: StreamRequest,
        inbound: PayloadStream,
        next: NextStream<'_>,
    ) -> Result<StreamResponse, ConnectError> {
        self.apply(&mut req.ctx).await?;
        next.run(req, inbound).await
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(http::header::AUTHORIZATION)?.to_str().ok()?;
    if value.len() <= BEARER_PREFIX.len() || !value.is_char_boundary(BEARER_PREFIX.len()) {
        return None;
    }
    let (prefix, rest) = value.split_at(BEARER_PREFIX.len());
    prefix.eq_ignore_ascii_case(BEARER_PREFIX).then(|| rest.trim())
}

/// The raw session token from the request's `Cookie` headers.
pub fn session_token_from_headers(headers: &HeaderMap) -> Result<String, AppError> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(cookie::Cookie::split_parse)
        .filter_map(Result::ok)
        .find(|c| c.name() == SESSION_COOKIE_NAME && !c.value().is_empty())
        .map(|c| c.value().to_string())
        .ok_or_else(|| {
            AppError::unauthorized()
                .with_reason("authentication required")
                .with_debug("missing session cookie")
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use connectrpc::ErrorCode;
    use http::{HeaderMap, HeaderName, HeaderValue};

    use super::*;

    type Case<'a> = (&'a str, &'a str, HeaderMap, Result<Option<Uuid>, ErrorCode>);

    const TEST_PROCEDURE: &str = "/test.v1/Do";
    const PUBLIC_PROCEDURE: &str = "/test.v1/Public";
    const INTERNAL_PROCEDURE: &str = "/test.v1/Internal";
    const SERVICE_SECRET: &str = "service-secret";
    const POLICY: AccessPolicy = &[
        (PUBLIC_PROCEDURE, Access::Public),
        (INTERNAL_PROCEDURE, Access::Service),
    ];

    struct FakeSessions(HashMap<&'static str, Uuid>);

    #[async_trait]
    impl SessionResolver for FakeSessions {
        async fn user_id_by_token(&self, token: &str) -> anyhow::Result<Uuid> {
            self.0
                .get(token)
                .copied()
                .ok_or_else(|| anyhow::anyhow!("no such session"))
        }
    }

    fn interceptor(user_id: Uuid) -> AuthInterceptor {
        AuthInterceptor::new(
            Arc::new(FakeSessions(HashMap::from([("good", user_id)]))),
            SERVICE_SECRET,
            &[POLICY],
        )
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        map
    }

    #[tokio::test]
    async fn authenticate_cases() {
        let user_id = Uuid::new_v4();
        let bearer = format!("Bearer {SERVICE_SECRET}");
        let user = user_id.to_string();

        let cases: Vec<Case> = vec![
            (
                "valid session",
                TEST_PROCEDURE,
                headers(&[("cookie", "session=good")]),
                Ok(Some(user_id)),
            ),
            (
                "unknown session",
                TEST_PROCEDURE,
                headers(&[("cookie", "session=bad")]),
                Err(ErrorCode::Unauthenticated),
            ),
            (
                "no credentials",
                TEST_PROCEDURE,
                headers(&[]),
                Err(ErrorCode::Unauthenticated),
            ),
            ("public without credentials", PUBLIC_PROCEDURE, headers(&[]), Ok(None)),
            (
                "public ignores stale cookie",
                PUBLIC_PROCEDURE,
                headers(&[("cookie", "session=bad")]),
                Ok(None),
            ),
            (
                "service secret",
                TEST_PROCEDURE,
                headers(&[("authorization", &bearer)]),
                Ok(None),
            ),
            (
                "wrong service secret",
                TEST_PROCEDURE,
                headers(&[("authorization", "Bearer nope")]),
                Err(ErrorCode::Unauthenticated),
            ),
            (
                "service acts as user",
                TEST_PROCEDURE,
                headers(&[("authorization", &bearer), (SERVICE_USER_ID_HEADER, &user)]),
                Ok(Some(user_id)),
            ),
            (
                "user session on service-only",
                INTERNAL_PROCEDURE,
                headers(&[("cookie", "session=good")]),
                Err(ErrorCode::PermissionDenied),
            ),
            (
                "service on service-only",
                INTERNAL_PROCEDURE,
                headers(&[("authorization", &bearer)]),
                Ok(None),
            ),
        ];

        let interceptor = interceptor(user_id);
        for (name, procedure, headers, want) in cases {
            let got = interceptor.authenticate(procedure, &headers).await;
            match want {
                Ok(want_user) => {
                    let principal = got.unwrap_or_else(|e| panic!("{name}: unexpected error {e}"));
                    assert_eq!(principal.and_then(|p| p.user_id), want_user, "{name}");
                }
                Err(code) => {
                    let err = got.expect_err(name);
                    assert_eq!(err.kind.connect_code(), code, "{name}");
                }
            }
        }
    }

    #[tokio::test]
    async fn invalid_user_id_header_is_bad_request() {
        let interceptor = interceptor(Uuid::new_v4());
        let h = headers(&[
            ("authorization", &format!("Bearer {SERVICE_SECRET}")),
            (SERVICE_USER_ID_HEADER, "nope"),
        ]);
        let err = interceptor.authenticate(TEST_PROCEDURE, &h).await.unwrap_err();
        assert_eq!(err.kind.connect_code(), ErrorCode::InvalidArgument);
    }

    #[tokio::test]
    async fn empty_service_secret_rejects_bearer() {
        let interceptor = AuthInterceptor::new(Arc::new(FakeSessions(HashMap::new())), "", &[POLICY]);
        let err = interceptor
            .authenticate(TEST_PROCEDURE, &headers(&[("authorization", "Bearer ")]))
            .await
            .unwrap_err();
        assert_eq!(err.kind.connect_code(), ErrorCode::Unauthenticated);
    }

    #[test]
    fn bearer_prefix_is_case_insensitive_and_trimmed() {
        assert_eq!(
            bearer_token(&headers(&[("authorization", "bEaReR  abc ")])),
            Some("abc")
        );
        assert_eq!(bearer_token(&headers(&[("authorization", "Basic abc")])), None);
        assert_eq!(bearer_token(&headers(&[])), None);
    }

    #[test]
    fn session_token_found_among_other_cookies() {
        let h = headers(&[("cookie", "theme=dark; session=tok; other=1")]);
        assert_eq!(session_token_from_headers(&h).unwrap(), "tok");
        assert!(session_token_from_headers(&headers(&[("cookie", "session=")])).is_err());
    }
}
