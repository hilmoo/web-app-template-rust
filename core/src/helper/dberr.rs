/// An unexpected database failure from the repository call named `op`, for feature errors to wrap.
#[derive(Debug)]
pub struct DbInternal {
    pub op: &'static str,
    pub source: sqlx::Error,
}

/// Turns a database error into a feature error for a repository call named `op` (e.g. "auth: find user").
/// `RowNotFound` becomes `not_found` and a unique violation becomes `conflict`; pass `None` for a
/// variant the call cannot produce. Anything else becomes the feature's internal error.
pub fn map_db_error<E: From<DbInternal>>(
    err: sqlx::Error,
    op: &'static str,
    not_found: Option<E>,
    conflict: Option<E>,
) -> E {
    match err {
        sqlx::Error::RowNotFound => not_found.unwrap_or_else(|| internal(op, sqlx::Error::RowNotFound)),
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            conflict.unwrap_or_else(|| internal(op, sqlx::Error::Database(db)))
        }
        source => internal(op, source),
    }
}

fn internal<E: From<DbInternal>>(op: &'static str, source: sqlx::Error) -> E {
    E::from(DbInternal { op, source })
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::fmt;

    use sqlx::error::{DatabaseError, ErrorKind};

    use super::*;

    type Case<'a> = (&'a str, sqlx::Error, Option<TestError>, Option<TestError>, TestError);

    #[derive(Debug, PartialEq)]
    enum TestError {
        NotFound,
        Conflict,
        Internal(&'static str),
    }

    impl From<DbInternal> for TestError {
        fn from(e: DbInternal) -> Self {
            TestError::Internal(e.op)
        }
    }

    #[derive(Debug)]
    struct UniqueViolation;

    impl fmt::Display for UniqueViolation {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "duplicate key value violates unique constraint")
        }
    }

    impl std::error::Error for UniqueViolation {}

    impl DatabaseError for UniqueViolation {
        fn message(&self) -> &'static str {
            "duplicate key value violates unique constraint"
        }
        fn code(&self) -> Option<Cow<'_, str>> {
            Some(Cow::Borrowed("23505"))
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> ErrorKind {
            ErrorKind::UniqueViolation
        }
    }

    fn unique() -> sqlx::Error {
        sqlx::Error::Database(Box::new(UniqueViolation))
    }

    #[test]
    fn maps_errors_by_kind() {
        use TestError::{Conflict, Internal, NotFound};
        let cases: Vec<Case> = vec![
            (
                "no rows",
                sqlx::Error::RowNotFound,
                Some(NotFound),
                Some(Conflict),
                NotFound,
            ),
            ("unique violation", unique(), Some(NotFound), Some(Conflict), Conflict),
            (
                "other",
                sqlx::Error::PoolTimedOut,
                Some(NotFound),
                Some(Conflict),
                Internal("op"),
            ),
            (
                "no rows without variant",
                sqlx::Error::RowNotFound,
                None,
                Some(Conflict),
                Internal("op"),
            ),
            ("unique without variant", unique(), Some(NotFound), None, Internal("op")),
        ];
        for (name, err, not_found, conflict, want) in cases {
            assert_eq!(map_db_error(err, "op", not_found, conflict), want, "{name}");
        }
    }
}
