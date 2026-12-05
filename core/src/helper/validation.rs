use proto::Validate;

use super::error::AppError;

pub const INVALID_PAYLOAD_ID: &str = "INVALID_REQUEST_PAYLOAD";

pub fn validate_payload<T: Validate>(message: &T) -> Result<(), AppError> {
    let Err(violations) = message.validate() else {
        return Ok(());
    };
    let mut err = AppError::bad_request()
        .with_id(INVALID_PAYLOAD_ID)
        .with_reason("One or more fields contain validation errors");
    for violation in violations {
        err = err.with_detail(violation.field, violation.description);
    }
    Err(err)
}
