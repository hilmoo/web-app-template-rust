use std::net::SocketAddr;

use connectrpc::RequestContext;
use cookie::time::Duration;
use cookie::{Cookie, SameSite};

use super::service_session::SESSION_DURATION;
use super::types::SessionMeta;
use crate::helper::SESSION_COOKIE_NAME;

pub fn peer_ip(addr: Option<SocketAddr>) -> Option<String> {
    addr.map(|a| a.ip().to_string())
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

pub fn session_meta(ctx: &RequestContext) -> SessionMeta {
    SessionMeta {
        ip_address: peer_ip(ctx.peer_addr()),
        user_agent: ctx
            .header(http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .and_then(non_empty),
    }
}

fn session_cookie_with(token: &str, max_age: Duration, is_prod: bool) -> String {
    Cookie::build((SESSION_COOKIE_NAME, token.to_string()))
        .path("/")
        .max_age(max_age)
        .http_only(true)
        .secure(is_prod)
        .same_site(SameSite::Lax)
        .build()
        .to_string()
}

pub fn session_cookie(token: &str, is_prod: bool) -> String {
    session_cookie_with(token, Duration::seconds(SESSION_DURATION.num_seconds()), is_prod)
}

pub fn clear_session_cookie(is_prod: bool) -> String {
    session_cookie_with("", Duration::ZERO, is_prod)
}

#[cfg(test)]
mod tests {
    use cookie::{Cookie, SameSite};

    use super::*;
    use crate::helper::SESSION_COOKIE_NAME;

    #[test]
    fn session_cookie_attributes() {
        for is_prod in [false, true] {
            let c = Cookie::parse(session_cookie("token", is_prod)).unwrap();
            assert_eq!((c.name(), c.value()), (SESSION_COOKIE_NAME, "token"));
            assert_eq!(c.path(), Some("/"));
            assert_eq!(
                c.max_age().map(cookie::time::SignedDuration::whole_seconds),
                Some(604_800)
            );
            assert_eq!(c.http_only(), Some(true));
            assert_eq!(c.secure().unwrap_or(false), is_prod);
            assert_eq!(c.same_site(), Some(SameSite::Lax));
        }
    }
}
