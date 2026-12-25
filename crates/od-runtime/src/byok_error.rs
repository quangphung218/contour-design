//! What an error of an API-key provider means for the user (#706): one
//! reading for the chat ([`crate::byok`]) and for Test in Settings
//! ([`crate::byok_probe`]).
//!
//! The words of the body come before the HTTP status, as a status alone
//! misleads: Gemini and xAI answer HTTP 400 to a wrong key, Qianfan 401 to an
//! unknown model, Moonshot and Zhipu 429 to an empty account. The table in
//! the tests has every preset with what its provider answers.

use crate::byok_probe::TestKind;
use od_contracts::{
    PROVIDER_CREDIT_CODE, PROVIDER_DENIED_CODE, PROVIDER_DOWN_CODE, PROVIDER_KEY_CODE,
    PROVIDER_LIMIT_CODE, PROVIDER_REQUEST_CODE,
};
use serde_json::Value;

/// Why the provider did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorCause {
    /// The account has no money or no paid quota left.
    Credit,
    /// The key is wrong, expired or missing.
    Key,
    /// No such model, or not one this key may use.
    Model,
    /// Too many requests for now.
    Limit,
    /// The key may not do this.
    Denied,
    /// An error on the provider's side.
    Down,
    /// Anything else in the request.
    Request,
}

impl ErrorCause {
    /// The code the UI words in the chat.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Credit => PROVIDER_CREDIT_CODE,
            Self::Key => PROVIDER_KEY_CODE,
            Self::Limit => PROVIDER_LIMIT_CODE,
            Self::Denied => PROVIDER_DENIED_CODE,
            Self::Down => PROVIDER_DOWN_CODE,
            Self::Model | Self::Request => PROVIDER_REQUEST_CODE,
        }
    }

    /// The same for Test in Settings.
    pub(crate) fn kind(self) -> TestKind {
        match self {
            Self::Credit => TestKind::OutOfCredit,
            Self::Key => TestKind::AuthFailed,
            Self::Model => TestKind::NotFoundModel,
            Self::Limit => TestKind::RateLimited,
            Self::Denied => TestKind::Forbidden,
            Self::Down => TestKind::UpstreamUnavailable,
            Self::Request => TestKind::Unknown,
        }
    }

    fn of_status(status: u16) -> Self {
        match status {
            401 => Self::Key,
            402 => Self::Credit,
            403 => Self::Denied,
            404 => Self::Model,
            429 => Self::Limit,
            500..=599 => Self::Down,
            _ => Self::Request,
        }
    }

    /// `word`: a `code`, `type` or the like, as one word in small letters.
    fn of_word(word: &str) -> Option<Self> {
        let has = |parts: &[&str]| parts.iter().any(|p| word.contains(p));
        let cause = if has(&[
            "billing",
            "insufficientquota",
            "insufficientuserquota",
            "insufficientbalance",
            "insufficientcredit",
            "notenoughbalance",
            "tokenquotafailed",
            "creditbalance",
            "creditlimit",
            "currentquota",
            "overdue",
            "arrearage",
            "freetieronly",
            "paymentrequired",
            "spendlimit",
        ]) {
            Self::Credit
        } else if has(&["model", "deployment"])
            && has(&[
                "notfound",
                "notexist",
                "invalid",
                "notopen",
                "notsupported",
                "notavailable",
                "accessdenied",
                "offline",
            ])
        {
            Self::Model
        } else if has(&[
            "invalidapikey",
            "incorrectapikey",
            "invalidkey",
            "authentication",
            "unauthenticated",
            "unauthorized",
            "failedtoauth",
            "invalidiamtoken",
        ]) {
            Self::Key
        } else if has(&["overloaded", "outofcapacity"]) {
            Self::Down
        } else if has(&[
            "ratelimit",
            "ratequota",
            "toomanyrequests",
            "throttling",
            "limitrequests",
            "limitexceeded",
            "quotaexceeded",
            "resourceexhausted",
        ]) {
            Self::Limit
        } else if has(&["permission", "accessden", "forbidden"]) {
            Self::Denied
        } else {
            return None;
        };
        Some(cause)
    }

    /// `text`: the provider's sentence, in small letters.
    fn of_text(text: &str) -> Option<Self> {
        let has = |parts: &[&str]| parts.iter().any(|p| text.contains(p));
        let cause = if has(&[
            "credit balance",
            "insufficient balance",
            "balance is insufficient",
            "insufficient credit",
            "available credits",
            "included credits",
            "out of credits",
            "spending limit",
            "api usage limits",
            "budget limit",
            "overdue",
            "quota is not enough",
            "account is in good standing",
            "欠费",
            "余额不足",
            "额度不足",
            "额度已用尽",
        ]) {
            Self::Credit
        } else if has(&["incorrect model id", "invalid model", "模型不存在"])
            || (has(&["model", "deployment"])
                && has(&[
                    "does not exist",
                    "not exist",
                    "not found",
                    "not a valid model",
                    "unknown model",
                    "no longer available",
                    "no available channel",
                    "supported by any provider",
                    "requires a subscription",
                    "no access to model",
                    "access the requested model",
                ]))
            || (text.contains("模型") && has(&["无可用渠道", "无权", "暂未开放"]))
        {
            Self::Model
        } else if has(&["api key", "api-key", "x-api-key", "apikey"])
            && has(&[
                "invalid",
                "incorrect",
                "not valid",
                "valid api key",
                "expired",
                "leaked",
            ])
        {
            Self::Key
        } else if has(&["rate limit", "too many requests", "速率限制"]) {
            Self::Limit
        } else {
            return None;
        };
        Some(cause)
    }
}

/// The body of an error, or the `error` of a stream.
#[derive(Debug)]
pub(crate) struct ProviderError {
    /// Its object. Gemini sends a list of one.
    value: Value,
    /// Text that is no JSON object (a proxy's HTML page).
    raw: String,
}

impl ProviderError {
    pub(crate) fn of_body(body: &str) -> Self {
        let value = match serde_json::from_str(body) {
            Ok(Value::Array(mut list)) if !list.is_empty() => list.swap_remove(0),
            Ok(value) => value,
            Err(_) => Value::Null,
        };
        Self {
            value,
            raw: body.to_owned(),
        }
    }

    /// `event`: a whole event of the stream, with an `error` in it.
    pub(crate) fn of_event(event: &Value) -> Self {
        Self {
            value: event.clone(),
            raw: event.get("error").unwrap_or(event).to_string(),
        }
    }

    /// The object that says more: `error`, else the body itself.
    fn inner(&self) -> &Value {
        match self.value.get("error") {
            Some(error) if error.is_object() => error,
            _ => &self.value,
        }
    }

    /// The provider's sentence, if it is where one is known to be.
    fn sentence(&self) -> Option<&str> {
        let inner = self.inner();
        ["message", "msg", "error", "detail"]
            .iter()
            .find_map(|k| inner.get(k)?.as_str())
    }

    /// The provider's own words, else all it sent.
    pub(crate) fn text(&self) -> &str {
        self.sentence().unwrap_or(&self.raw)
    }

    /// `code`, `type` and the like, the way each provider calls it.
    fn names(&self) -> impl Iterator<Item = &Value> {
        let inner = self.inner();
        [
            "/code",
            "/type",
            "/status",
            "/reason",
            "/metadata/error_type",
            "/details/error_code",
        ]
        .into_iter()
        .filter_map(|at| inner.pointer(at))
    }

    /// Whether the provider says that it refused the content. Azure answers
    /// a filtered prompt with HTTP 400 and a `code`. OpenRouter has the HTTP
    /// status there (403, as for a key without permission) and the cause in
    /// `metadata.error_type`. Moonshot answers HTTP 400 with only a `type`.
    pub(crate) fn is_refusal(&self) -> bool {
        self.names().filter_map(Value::as_str).any(|cause| {
            matches!(
                cause,
                "content_filter" | "content_policy_violation" | "refusal"
            )
        })
    }

    /// Why, by the names in the body, then its sentence, then the HTTP
    /// status: `status`, or in a stream (`None`) the one OpenRouter has as
    /// its `code`. A stream began well, so what is not known there is an
    /// error of the provider.
    pub(crate) fn cause(&self, status: Option<u16>) -> ErrorCause {
        let words: Vec<String> = self
            .names()
            .filter_map(Value::as_str)
            .map(|name| {
                name.chars()
                    .filter(char::is_ascii_alphanumeric)
                    .map(|c| c.to_ascii_lowercase())
                    .collect()
            })
            .collect();
        // The narrowest of them: Volcengine has `type: Forbidden` beside
        // `code: AccountOverdueError`.
        const NARROW_FIRST: [ErrorCause; 6] = [
            ErrorCause::Credit,
            ErrorCause::Model,
            ErrorCause::Key,
            ErrorCause::Down,
            ErrorCause::Limit,
            ErrorCause::Denied,
        ];
        let named: Vec<ErrorCause> = words
            .iter()
            .filter_map(|w| ErrorCause::of_word(w))
            .collect();
        let named = NARROW_FIRST.into_iter().find(|c| named.contains(c));
        let said = || ErrorCause::of_text(&self.sentence()?.to_lowercase());
        // `rate_limit_error` and `Forbidden` say no more than the status
        // does; the sentence may.
        let cause = match named {
            Some(ErrorCause::Limit | ErrorCause::Denied) => match said() {
                Some(ErrorCause::Limit) | None => named,
                more => more,
            },
            Some(_) => named,
            None => said(),
        };
        if let Some(cause) = cause {
            return cause;
        }
        if let Some(status) = status {
            return ErrorCause::of_status(status);
        }
        let numbered = self
            .names()
            .find_map(|n| n.as_u64().and_then(|n| u16::try_from(n).ok()));
        match numbered {
            Some(status) => ErrorCause::of_status(status),
            None if words.iter().any(|w| {
                ["invalidrequest", "notfound", "toolarge", "contextlength"]
                    .iter()
                    .any(|p| w.contains(p))
            }) =>
            {
                ErrorCause::Request
            }
            None => ErrorCause::Down,
        }
    }
}

#[cfg(test)]
#[path = "byok_error_tests.rs"]
mod tests;
