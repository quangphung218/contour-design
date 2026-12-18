use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use od_contracts::{ApiError, ApiErrorResponse, ErrorCode};
use od_store::StoreError;
use std::collections::BTreeMap;

/// An HTTP error with the standard `{ "error": { code, message } }` body.
#[derive(Debug)]
pub struct ApiErr {
    pub status: StatusCode,
    pub code: ErrorCode,
    pub message: String,
    /// Values a client words `code` with (a file name, a limit): the UI
    /// says the refusal in its own language, `message` stays English.
    pub params: BTreeMap<String, String>,
}

pub type ApiResult<T> = Result<T, ApiErr>;

impl ApiErr {
    pub fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            params: BTreeMap::new(),
        }
    }

    /// The error with `value` as its `params.key`.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.params.insert(key.to_owned(), value.to_string());
        self
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::BadRequest, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ErrorCode::Forbidden, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InternalError,
            message,
        )
    }

    /// A multipart upload that could not be read. Past the body limit it
    /// is [`ErrorCode::FileTooLarge`] with `maxMb`, worded by the UI (#441).
    pub fn multipart(e: &axum::extract::multipart::MultipartError) -> Self {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::FileTooLarge,
                e.body_text(),
            )
            .with("maxMb", crate::MAX_BODY_MB)
        } else {
            Self::bad_request(e.body_text())
        }
    }

    /// A file system error, sorted as the store sorts it: a refused
    /// write, a full disk or a name too long gets its own code and words
    /// the user can act on; the rest is internal.
    pub fn io(err: std::io::Error) -> Self {
        StoreError::from(err).into()
    }
}

/// Logs an error answer inside the request's span
/// ([`crate::request_id`]): its code and message, at `warn` for a failure
/// of ours (5xx), at `info` for a refused request (4xx but 404). The
/// message is the one the client reads; it names files and agents, never
/// their contents.
pub(crate) fn log_answer(status: StatusCode, code: ErrorCode, message: &str) {
    if status.is_server_error() {
        tracing::warn!(status = status.as_u16(), ?code, error = %message, "error answer");
    } else if status.is_client_error() && status != StatusCode::NOT_FOUND {
        tracing::info!(status = status.as_u16(), ?code, error = %message, "error answer");
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        log_answer(self.status, self.code, &self.message);
        let body = ApiErrorResponse {
            error: ApiError {
                code: self.code,
                message: self.message,
                params: self.params,
            },
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<StoreError> for ApiErr {
    fn from(err: StoreError) -> Self {
        use StatusCode as S;
        let (status, code) = match &err {
            StoreError::InvalidPath => (S::BAD_REQUEST, ErrorCode::InvalidFileName),
            // Worded by the UI in the user's language (#514).
            StoreError::ReservedPath => (S::BAD_REQUEST, ErrorCode::ReservedFileName),
            StoreError::HiddenSegment => (S::FORBIDDEN, ErrorCode::ReservedFileName),
            StoreError::NameTooLong => (S::BAD_REQUEST, ErrorCode::FileNameTooLong),
            StoreError::InvalidId | StoreError::NotHtml | StoreError::BadRequest(_) => {
                (S::BAD_REQUEST, ErrorCode::BadRequest)
            }
            StoreError::PathEscape => (S::FORBIDDEN, ErrorCode::PathEscape),
            StoreError::ProjectNotFound => (S::NOT_FOUND, ErrorCode::ProjectNotFound),
            StoreError::ConversationNotFound => (S::NOT_FOUND, ErrorCode::ConversationNotFound),
            StoreError::FileNotFound => (S::NOT_FOUND, ErrorCode::FileNotFound),
            StoreError::VersionNotFound => (S::NOT_FOUND, ErrorCode::VersionNotFound),
            StoreError::CommentNotFound => (S::NOT_FOUND, ErrorCode::NotFound),
            StoreError::FileExists => (S::CONFLICT, ErrorCode::FileExists),
            StoreError::ProjectFolderMissing | StoreError::Conflict(_) => {
                (S::CONFLICT, ErrorCode::Conflict)
            }
            StoreError::NoWritePermission(_) => (S::FORBIDDEN, ErrorCode::NoWritePermission),
            StoreError::NoReadPermission => (S::FORBIDDEN, ErrorCode::NoReadPermission),
            StoreError::StorageFull => (S::INSUFFICIENT_STORAGE, ErrorCode::StorageFull),
            StoreError::TrashUnavailable => (S::CONFLICT, ErrorCode::TrashUnavailable),
            StoreError::CheckpointNotFound => (S::NOT_FOUND, ErrorCode::NotFound),
            StoreError::TurnNotUndoable(reason) => {
                return Self::new(S::CONFLICT, ErrorCode::TurnNotUndoable, err.to_string())
                    .with("reason", reason);
            }
            _ => {
                tracing::error!(error = %err, "store error");
                (S::INTERNAL_SERVER_ERROR, ErrorCode::InternalError)
            }
        };
        Self::new(status, code, err.to_string())
    }
}

impl From<JsonRejection> for ApiErr {
    fn from(rejection: JsonRejection) -> Self {
        Self::bad_request(rejection.body_text())
    }
}

/// `Json` extractor whose rejections use the standard error body.
#[derive(Debug, Clone, Copy, Default, axum::extract::FromRequest)]
#[from_request(via(axum::Json), rejection(ApiErr))]
pub struct ApiJson<T>(pub T);

impl<T: serde::Serialize> IntoResponse for ApiJson<T> {
    fn into_response(self) -> Response {
        Json(self.0).into_response()
    }
}

/// A real multipart error: past the body limit (a part larger than axum's
/// default 2 MB, which is applied when no layer sets one), or a part cut
/// off before its end.
#[cfg(test)]
pub(crate) async fn multipart_error(
    past_the_limit: bool,
) -> axum::extract::multipart::MultipartError {
    use axum::extract::{FromRequest, Multipart};
    let head = "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.zip\"\r\n\r\n";
    let body = if past_the_limit {
        format!("{head}{}\r\n--b--\r\n", "x".repeat(3 * 1024 * 1024))
    } else {
        format!("{head}cut")
    };
    let req = axum::http::Request::builder()
        .method("POST")
        .header("content-type", "multipart/form-data; boundary=b")
        .body(axum::body::Body::from(body))
        .expect("a request");
    let mut multipart = Multipart::from_request(req, &())
        .await
        .expect("a multipart body");
    let read = async {
        while let Some(field) = multipart.next_field().await? {
            field.bytes().await?;
        }
        Ok::<(), axum::extract::multipart::MultipartError>(())
    };
    read.await.expect_err("the body cannot be read")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QA-029: a refused write and a full disk get codes of their own and
    /// no OS error text.
    #[test]
    fn write_refusals_and_full_disks_are_not_internal_errors() {
        let denied = ApiErr::from(StoreError::from(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        )));
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert_eq!(denied.code, ErrorCode::NoWritePermission);
        assert!(!denied.message.contains("os error"), "{}", denied.message);
        let full = ApiErr::from(StoreError::from(std::io::Error::from(
            std::io::ErrorKind::StorageFull,
        )));
        assert_eq!(full.status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(full.code, ErrorCode::StorageFull);
        assert!(full.message.contains("disk is full"), "{}", full.message);
        // QA-106: a name the disk refuses is the user's to fix, not "try
        // again"; ApiErr::io sorts a plain io::Error the same way.
        let long = ApiErr::io(std::io::Error::from(std::io::ErrorKind::InvalidFilename));
        assert_eq!(long.status, StatusCode::BAD_REQUEST);
        assert!(
            long.message.contains("name is too long"),
            "{}",
            long.message
        );
        let denied = ApiErr::io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(denied.code, ErrorCode::NoWritePermission);
        let other = ApiErr::io(std::io::Error::other("boom"));
        assert_eq!(other.code, ErrorCode::InternalError);
    }

    /// #441: a name the store refuses has a code of its own, so the UI
    /// says it in the user's language.
    #[test]
    fn an_invalid_file_name_has_its_own_code() {
        let e = ApiErr::from(StoreError::InvalidPath);
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(e.code, ErrorCode::InvalidFileName);
        assert_eq!(e.message, "invalid file name");
    }

    /// #514: a hidden or reserved path and a name the disk refuses have
    /// codes of their own, so the UI says them in the user's language.
    #[test]
    fn reserved_paths_and_names_too_long_have_their_own_codes() {
        let reserved = ApiErr::from(StoreError::ReservedPath);
        assert_eq!(
            (reserved.status, reserved.code),
            (StatusCode::BAD_REQUEST, ErrorCode::ReservedFileName)
        );
        let hidden = ApiErr::from(StoreError::HiddenSegment);
        assert_eq!(
            (hidden.status, hidden.code),
            (StatusCode::FORBIDDEN, ErrorCode::ReservedFileName)
        );
        for long in [
            ApiErr::from(StoreError::NameTooLong),
            ApiErr::io(std::io::Error::from(std::io::ErrorKind::InvalidFilename)),
        ] {
            assert_eq!(
                (long.status, long.code),
                (StatusCode::BAD_REQUEST, ErrorCode::FileNameTooLong)
            );
        }
    }

    /// QA-085: a refused read has its own code and says "read".
    #[test]
    fn read_refusals_are_not_write_refusals() {
        let denied = ApiErr::from(StoreError::from_read_io(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        )));
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert_eq!(denied.code, ErrorCode::NoReadPermission);
        assert!(
            denied.message.contains("read") && !denied.message.contains("write"),
            "{}",
            denied.message
        );
    }

    /// #441: an upload past the body limit is `FileTooLarge` with the
    /// limit the UI words it with; any other unreadable upload stays a 400.
    #[tokio::test]
    async fn an_upload_past_the_body_limit_says_the_limit() {
        let e = ApiErr::multipart(&multipart_error(true).await);
        assert_eq!(
            (e.status, e.code),
            (StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::FileTooLarge)
        );
        assert_eq!(e.params.get("maxMb"), Some(&crate::MAX_BODY_MB.to_string()));
        let e = ApiErr::multipart(&multipart_error(false).await);
        assert_eq!(
            (e.status, e.code),
            (StatusCode::BAD_REQUEST, ErrorCode::BadRequest)
        );
        assert!(e.params.is_empty(), "{:?}", e.params);
    }
}
