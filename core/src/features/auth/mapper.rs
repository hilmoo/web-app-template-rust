use buffa_types::google::protobuf::Timestamp;
use proto::messages::models::v1::AuthMeUser;

use super::types::User;

pub fn to_proto_me_user(u: &User) -> AuthMeUser {
    AuthMeUser {
        id: u.id.to_string(),
        email: u.email.clone(),
        full_name: u.full_name.clone(),
        created_at: Timestamp::from(u.created_at).into(),
        ..Default::default()
    }
}
