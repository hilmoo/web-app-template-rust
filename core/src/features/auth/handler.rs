use std::sync::Arc;

use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use proto::connect::services::core::v1::AuthService as AuthServiceRpc;
use proto::messages::services::core::v1::{
    AuthLoginRequest, AuthLoginResponse, AuthLogoutRequest, AuthLogoutResponse, AuthMeRequest, AuthMeResponse,
    AuthRegisterRequest, AuthRegisterResponse, AuthUpdateMeRequest, AuthUpdateMeResponse,
};

use super::handler_cookie::{clear_session_cookie, session_cookie, session_meta};
use super::mapper::to_proto_me_user;
use super::service::Service;
use super::types::{LoginInput, RegisterInput, UpdateMeInput};
use crate::helper::{AppError, session_token_from_headers, user_id_from_ctx, validate_payload};

pub struct AuthHandler {
    svc: Arc<dyn Service>,
    is_prod: bool,
}

impl AuthHandler {
    pub fn new(svc: Arc<dyn Service>, is_prod: bool) -> Self {
        Self { svc, is_prod }
    }

    async fn login(
        &self,
        ctx: &RequestContext,
        req: AuthLoginRequest,
    ) -> Result<Response<AuthLoginResponse>, AppError> {
        validate_payload(&req)?;
        let result = self
            .svc
            .login(LoginInput {
                email: req.email,
                password: req.password,
                meta: session_meta(ctx),
            })
            .await?;
        let body = AuthLoginResponse {
            data: to_proto_me_user(&result.user).into(),
            ..Default::default()
        };
        with_cookie(Response::new(body), &session_cookie(&result.token, self.is_prod))
    }

    async fn register(
        &self,
        ctx: &RequestContext,
        req: AuthRegisterRequest,
    ) -> Result<Response<AuthRegisterResponse>, AppError> {
        validate_payload(&req)?;
        let result = self
            .svc
            .register(RegisterInput {
                email: req.email,
                full_name: req.full_name,
                password: req.password,
                meta: session_meta(ctx),
            })
            .await?;
        let body = AuthRegisterResponse {
            data: to_proto_me_user(&result.user).into(),
            ..Default::default()
        };
        with_cookie(Response::new(body), &session_cookie(&result.token, self.is_prod))
    }

    async fn logout(&self, ctx: &RequestContext) -> Result<Response<AuthLogoutResponse>, AppError> {
        let token = session_token_from_headers(ctx.headers())?;
        self.svc.logout(&token).await?;
        with_cookie(
            Response::new(AuthLogoutResponse::default()),
            &clear_session_cookie(self.is_prod),
        )
    }

    async fn me(&self, ctx: &RequestContext) -> Result<Response<AuthMeResponse>, AppError> {
        let user = self.svc.me(user_id_from_ctx(ctx)?).await?;
        Ok(Response::new(AuthMeResponse {
            data: to_proto_me_user(&user).into(),
            ..Default::default()
        }))
    }

    async fn update_me(
        &self,
        ctx: &RequestContext,
        req: AuthUpdateMeRequest,
    ) -> Result<Response<AuthUpdateMeResponse>, AppError> {
        let user_id = user_id_from_ctx(ctx)?;
        validate_payload(&req)?;
        let user = self
            .svc
            .update_me(
                user_id,
                UpdateMeInput {
                    email: req.email,
                    full_name: req.full_name,
                },
            )
            .await?;
        Ok(Response::new(AuthUpdateMeResponse {
            data: to_proto_me_user(&user).into(),
            ..Default::default()
        }))
    }
}

fn with_cookie<B>(response: Response<B>, cookie: &str) -> Result<Response<B>, AppError> {
    response.try_with_header(http::header::SET_COOKIE, cookie).map_err(|e| {
        AppError::internal()
            .with_reason("failed to set session cookie")
            .with_error(e)
    })
}

#[allow(refining_impl_trait, reason = "handlers return the concrete owned response message")]
impl AuthServiceRpc for AuthHandler {
    async fn auth_login(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, AuthLoginRequest>,
    ) -> ServiceResult<AuthLoginResponse> {
        self.login(&ctx, request.to_owned_message())
            .await
            .map_err(AppError::into_connect)
    }

    async fn auth_logout(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, AuthLogoutRequest>,
    ) -> ServiceResult<AuthLogoutResponse> {
        self.logout(&ctx).await.map_err(AppError::into_connect)
    }

    async fn auth_me(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, AuthMeRequest>,
    ) -> ServiceResult<AuthMeResponse> {
        self.me(&ctx).await.map_err(AppError::into_connect)
    }

    async fn auth_register(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, AuthRegisterRequest>,
    ) -> ServiceResult<AuthRegisterResponse> {
        self.register(&ctx, request.to_owned_message())
            .await
            .map_err(AppError::into_connect)
    }

    async fn auth_update_me(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, AuthUpdateMeRequest>,
    ) -> ServiceResult<AuthUpdateMeResponse> {
        self.update_me(&ctx, request.to_owned_message())
            .await
            .map_err(AppError::into_connect)
    }
}
