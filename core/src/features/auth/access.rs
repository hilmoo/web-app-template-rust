use proto::connect::services::core::v1::{AUTH_SERVICE_AUTH_LOGIN_SPEC, AUTH_SERVICE_AUTH_REGISTER_SPEC};

use crate::helper::{Access, AccessPolicy};

pub const ACCESS: AccessPolicy = &[
    (AUTH_SERVICE_AUTH_LOGIN_SPEC.procedure, Access::Public),
    (AUTH_SERVICE_AUTH_REGISTER_SPEC.procedure, Access::Public),
];
