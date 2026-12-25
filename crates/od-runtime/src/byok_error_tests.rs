use super::*;
use od_contracts::byok_presets::PRESETS;
use serde_json::json;

/// What a provider answers: HTTP status and body.
#[derive(Clone, Copy)]
enum Answer {
    /// As it came to a request with a made-up key on 2026-12-25.
    Live(u16, &'static str),
    /// As the provider's documentation or its source code tells it, or a user
    /// posted it. Where only a name or a sentence is told, it stands in the
    /// shape of the provider's other errors, with nothing else made up. An
    /// empty body: only the status is told.
    Doc(u16, &'static str),
    /// Not told anywhere, or it cannot happen: why.
    Untold(&'static str),
}
use Answer::{Doc, Live, Untold};

/// One preset: a wrong key, an empty account, too many requests, a wrong
/// model.
struct Row {
    preset: &'static str,
    docs: &'static str,
    key: Answer,
    credit: Answer,
    limit: Answer,
    model: Answer,
}

const LOCAL: Answer = Untold("a server of the user has no account and no limit");

const ROWS: &[Row] = &[
    Row {
        preset: "anthropic",
        docs: "https://platform.claude.com/docs/en/api/errors",
        key: Live(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
        ),
        credit: Doc(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits."}}"#,
        ),
        limit: Doc(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error"}}"#,
        ),
        model: Doc(
            404,
            r#"{"type":"error","error":{"type":"not_found_error","message":"The requested resource could not be found."}}"#,
        ),
    },
    Row {
        preset: "openai",
        docs: "https://developers.openai.com/api/docs/guides/error-codes",
        key: Live(
            401,
            r#"{"error":{"message":"Incorrect API key provided: invalid-****-key. You can find your API key at https://platform.openai.com/account/api-keys.","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
        ),
        credit: Doc(
            429,
            r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details","type":"insufficient_quota","param":null,"code":"insufficient_quota"}}"#,
        ),
        limit: Doc(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#),
        model: Doc(
            404,
            r#"{"error":{"message":"The model gpt-4o-audio does not exist or you do not have access to it.","type":"invalid_request_error","param":null,"code":"model_not_found"}}"#,
        ),
    },
    Row {
        preset: "azure",
        docs: "https://learn.microsoft.com/en-us/azure/ai-foundry/openai/how-to/quota",
        key: Doc(
            401,
            r#"{"error":{"code":"401","message":"Access denied due to invalid subscription key or wrong API endpoint."}}"#,
        ),
        credit: Untold("Azure bills a subscription; no error is documented"),
        limit: Doc(
            429,
            r#"{"error":{"code":"429","message":"Requests to the ChatCompletions_Create Operation under Azure OpenAI API have exceeded token rate limit of your current OpenAI S0 pricing tier."}}"#,
        ),
        model: Doc(
            404,
            r#"{"error":{"code":"DeploymentNotFound","message":"The API deployment for this resource does not exist."}}"#,
        ),
    },
    Row {
        preset: "atlas",
        docs: "https://www.atlascloud.ai/docs/errors.md",
        key: Live(
            401,
            r#"{"error":{"code":"invalid_api_key","message":"unauthorized","param":null,"type":"invalid_request_error"}}"#,
        ),
        credit: Doc(402, ""),
        limit: Doc(429, ""),
        model: Doc(404, ""),
    },
    Row {
        preset: "gemini",
        docs: "https://aistudio.google.com/docs/api-errors",
        key: Live(
            400,
            r#"[{"error":{"code":400,"message":"Please pass a valid API key","status":"INVALID_ARGUMENT"}}]"#,
        ),
        credit: Doc(
            402,
            r#"[{"error":{"code":402,"message":"Your Prepay credit balance is depleted."}}]"#,
        ),
        limit: Doc(
            429,
            r#"[{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details.","status":"RESOURCE_EXHAUSTED"}}]"#,
        ),
        model: Doc(
            404,
            r#"[{"error":{"code":404,"message":"The specified model was not found.","status":"NOT_FOUND"}}]"#,
        ),
    },
    Row {
        preset: "ollama-cloud",
        docs: "https://docs.ollama.com/api/errors.md",
        key: Live(
            401,
            r#"{"error":{"message":"Unauthorized","type":"api_error","param":null,"code":null}}"#,
        ),
        credit: Doc(402, ""),
        limit: Doc(
            429,
            r#"{"error":{"message":"you have reached your session usage limit, upgrade for higher limits: https://ollama.com/upgrade","type":"api_error"}}"#,
        ),
        model: Doc(
            403,
            r#"{"error":"this model requires a subscription, upgrade for access: https://ollama.com/upgrade"}"#,
        ),
    },
    Row {
        preset: "siliconflow-cn",
        docs: "https://api-docs.siliconflow.cn/docs/userguide/faqs/error-code",
        key: Live(
            401,
            r#"{"code":30014,"data":null,"message":"Token is invalid."}"#,
        ),
        credit: Untold("HTTP 403 is for no balance and for no permission; no text is documented"),
        limit: Doc(429, ""),
        model: Doc(
            400,
            r#"{"code":20012,"message":"Model does not exist. Please check it carefully.","data":null}"#,
        ),
    },
    Row {
        preset: "siliconflow",
        docs: "https://docs.siliconflow.com/en/faqs/error-code.md",
        key: Live(
            401,
            r#"{"code":30014,"data":null,"message":"Token is invalid."}"#,
        ),
        credit: Untold("HTTP 403 is for no balance and for no permission; no text is documented"),
        limit: Doc(429, ""),
        model: Doc(
            400,
            r#"{"code":20012,"message":"Model does not exist. Please check it carefully.","data":null}"#,
        ),
    },
    Row {
        preset: "ppio",
        docs: "https://ppio.com/docs/models/reference-error-code.md",
        key: Live(
            401,
            r#"{"code":401,"reason":"FAILED_TO_AUTH","message":"failed to authenticate API key","metadata":{}}"#,
        ),
        credit: Doc(403, r#"{"code":403,"reason":"NOT_ENOUGH_BALANCE"}"#),
        limit: Doc(429, r#"{"code":429,"reason":"TOKEN_LIMIT_EXCEEDED"}"#),
        model: Doc(403, r#"{"code":403,"reason":"model_access_denied"}"#),
    },
    Row {
        preset: "novita",
        docs: "https://docs.novita.ai/api-reference/basic-error-code.md",
        key: Live(
            401,
            r#"{"code":401,"reason":"FAILED_TO_AUTH","message":"failed to authenticate API key","metadata":{}}"#,
        ),
        credit: Doc(403, r#"{"code":403,"reason":"NOT_ENOUGH_BALANCE"}"#),
        limit: Doc(429, r#"{"code":429,"reason":"RATE_LIMIT_EXCEEDED"}"#),
        model: Doc(404, r#"{"code":404,"reason":"MODEL_NOT_FOUND"}"#),
    },
    Row {
        preset: "nvidia",
        docs: "https://forums.developer.nvidia.com/t/316930",
        key: Untold("it looks at the model before the key; a user tells of HTTP 403"),
        credit: Doc(
            402,
            r#"{"status":402,"title":"Payment Required","detail":"Account 'x': Cloud credits expired - Please contact NVIDIA representatives"}"#,
        ),
        limit: Doc(429, r#"{"status":429,"title":"Too Many Requests"}"#),
        model: Live(
            410,
            r#"{"type":"about:blank","title":"Gone","status":410,"detail":"The model 'openai/gpt-oss-120b' has reached its end of life on 2026-09-03T08:00:00Z and is no longer available."}"#,
        ),
    },
    Row {
        preset: "stepfun",
        docs: "https://platform.stepfun.com/docs/zh/api-reference/error-codes",
        key: Live(
            401,
            r#"{"error":{"message":"Incorrect API key provided","type":"invalid_api_key"}}"#,
        ),
        credit: Doc(402, r#"{"error":{"type":"insufficient_credit"}}"#),
        limit: Doc(429, ""),
        model: Untold("HTTP 404 is documented for a wrong path only"),
    },
    Row {
        preset: "deepseek",
        docs: "https://api-docs.deepseek.com/quick_start/error_codes",
        key: Live(
            401,
            r#"{"error":{"message":"Authentication Fails, Your api key: ****-key is invalid","type":"authentication_error","param":null,"code":"authentication_error"}}"#,
        ),
        credit: Doc(
            402,
            r#"{"error":{"message":"Insufficient Balance","type":"unknown_error","param":null,"code":"invalid_request_error"}}"#,
        ),
        limit: Doc(429, ""),
        model: Untold("the list of errors has none for a model"),
    },
    Row {
        preset: "openrouter",
        docs: "https://openrouter.ai/docs/api/reference/errors-and-debugging",
        key: Live(
            401,
            r#"{"error":{"message":"Missing Authentication header","code":401}}"#,
        ),
        credit: Doc(
            403,
            r#"{"error":{"code":403,"message":"Budget limit exceeded (weekly limit). Contact your org admin. $52.00 of $50.00 used; resets 2026-10-12T00:00:00.000Z."}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"code":429,"message":"Rate limit exceeded","metadata":{"error_type":"rate_limit_exceeded"}}}"#,
        ),
        model: Untold("no error is documented for a model"),
    },
    Row {
        preset: "mistral",
        docs: "https://docs.mistral.ai/resources/error-glossary",
        key: Live(401, r#"{"detail":"Invalid API Key"}"#),
        credit: Doc(
            403,
            r#"{"object":"error","message":"Organization is inactive.","type":"billing_organization_inactive","param":null,"code":"2305","raw_status_code":403}"#,
        ),
        limit: Doc(
            429,
            r#"{"object":"error","message":"Rate limit exceeded","type":"rate_limited","param":null,"code":"1300","raw_status_code":429}"#,
        ),
        model: Doc(
            400,
            r#"{"object":"error","message":"Invalid model: x","type":"invalid_model","param":null,"code":"1500","raw_status_code":400}"#,
        ),
    },
    Row {
        preset: "xai",
        docs: "https://docs.x.ai/developers/debugging",
        key: Live(
            400,
            r#"{"code":"invalid-argument","error":"Incorrect API key provided. You can obtain an API key from https://console.x.ai."}"#,
        ),
        // Its status is not told.
        credit: Doc(
            429,
            r#"{"error":"Your team x has either used all available credits or reached its monthly spending limit. To continue making API requests, please purchase more credits or raise your spending limit."}"#,
        ),
        limit: Doc(429, ""),
        model: Doc(404, ""),
    },
    Row {
        preset: "together",
        docs: "https://docs.together.ai/docs/error-codes",
        key: Live(
            401,
            r#"{"error":{"message":"Invalid API key provided. You can find your API key at https://api.together.ai/settings/api-keys.","type":"invalid_request_error","code":"invalid_api_key","param":null}}"#,
        ),
        credit: Doc(402, ""),
        limit: Doc(429, ""),
        model: Doc(
            400,
            r#"{"error":{"message":"Unable to access non-serverless model x.","type":"invalid_request_error","param":null,"code":"model_not_available"}}"#,
        ),
    },
    Row {
        preset: "huggingface",
        docs: "https://discuss.huggingface.co/t/144968",
        key: Live(401, r#"{"error":"Invalid username or password."}"#),
        credit: Doc(
            402,
            r#"{"error":"You have exceeded your monthly included credits for Inference Providers."}"#,
        ),
        limit: Untold("no page of errors; HTTP 429 is a guess"),
        model: Doc(
            400,
            r#"{"error":{"message":"The requested model 'x' is not supported by any provider you have enabled.","type":"invalid_request_error","param":"model","code":"model_not_supported"}}"#,
        ),
    },
    Row {
        preset: "qwen",
        docs: "https://help.aliyun.com/zh/model-studio/error-code",
        key: Live(
            401,
            r#"{"error":{"message":"Invalid API-key provided.","type":"invalid_request_error","code":"invalid_api_key"}}"#,
        ),
        credit: Doc(
            403,
            r#"{"error":{"code":"Arrearage","param":null,"message":"Access denied, please make sure your account is in good standing.","type":"Arrearage"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"code":"limit_requests","message":"Requests rate limit exceeded, please try again later."}}"#,
        ),
        model: Doc(
            403,
            r#"{"error":{"code":"Model.AccessDenied","message":"Model access denied."}}"#,
        ),
    },
    Row {
        preset: "volcengine",
        docs: "https://docs.volcengine.com/docs/82379/1299023",
        key: Live(
            401,
            r#"{"error":{"code":"AuthenticationError","message":"The API key format is incorrect.","param":"","type":"Unauthorized"}}"#,
        ),
        credit: Doc(
            403,
            r#"{"error":{"code":"AccountOverdueError","message":"The request failed because your account has an overdue balance.","type":"Forbidden"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"code":"RateLimitExceeded.EndpointRPMExceeded","message":"The Requests Per Minute (RPM) limit of the associated endpoint for your account has been exceeded.","type":"TooManyRequests"}}"#,
        ),
        model: Doc(
            404,
            r#"{"error":{"code":"InvalidEndpointOrModel.NotFound","message":"The model or endpoint x does not exist or you do not have access to it.","type":"NotFound"}}"#,
        ),
    },
    Row {
        preset: "qianfan",
        docs: "https://cloud.baidu.com/doc/qianfan-api/s/Om9b4yj3w",
        key: Live(
            401,
            r#"{"error":{"code":"invalid_iam_token","message":"invalid_iam_token","type":"invalid_request_error"},"id":"as-x"}"#,
        ),
        credit: Doc(
            403,
            r#"{"error":{"code":"account_overdue","message":"Access denied due to overdue account","type":"access_denied"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"code":"rpm_rate_limit_exceeded","message":"Rate limit reached for RPM","type":"rate_limit_exceeded"}}"#,
        ),
        model: Doc(
            401,
            r#"{"error":{"code":"invalid_model","message":"The model does not exist or you do not have access to it.","type":"invalid_request_error"}}"#,
        ),
    },
    Row {
        preset: "vllm",
        docs: "https://github.com/vllm-project/vllm (serve/middleware/authenticate.py, serve/engine)",
        key: Doc(401, r#"{"error":"Unauthorized"}"#),
        credit: LOCAL,
        limit: LOCAL,
        model: Doc(
            404,
            r#"{"error":{"message":"The model `x` does not exist.","type":"NotFoundError","param":"model","code":404}}"#,
        ),
    },
    Row {
        preset: "ollama",
        docs: "https://github.com/ollama/ollama (openai/openai.go, server/routes.go)",
        key: Untold("a local model needs no key"),
        credit: LOCAL,
        limit: LOCAL,
        model: Doc(
            404,
            r#"{"error":{"message":"model \"x\" not found, try pulling it first","type":"not_found_error","param":null,"code":null}}"#,
        ),
    },
    Row {
        preset: "mimo",
        docs: "https://mimo.mi.com/docs/zh-CN/api/guidance/error-codes",
        key: Live(
            401,
            r#"{"error":{"message":"Invalid API Key","param":"Please provide valid API Key","code":"401","type":"invalid_key"}}"#,
        ),
        credit: Doc(402, ""),
        limit: Doc(429, ""),
        model: Untold("HTTP 400, like any other wrong request; no text is documented"),
    },
    Row {
        preset: "minimax",
        docs: "https://platform.minimax.io/docs/api-reference/errorcode.md",
        key: Live(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"login fail: Please carry the API secret key in the 'X-Api-Key' field of the request header"}}"#,
        ),
        credit: Untold("1008, insufficient balance; neither its HTTP status nor its body is told"),
        limit: Doc(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"usage limit exceeded, 5-hour usage limit reached for Token Plan Starter (0/0 used), resets at 2026-05-15T15:00:00Z (2056)"}}"#,
        ),
        model: Untold("2022; neither its HTTP status nor its body is told"),
    },
    Row {
        preset: "moonshot",
        docs: "https://platform.kimi.com/docs/api/errors",
        key: Live(
            401,
            r#"{"error":{"message":"Invalid Authentication","type":"invalid_authentication_error"}}"#,
        ),
        credit: Doc(
            429,
            r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details","type":"exceeded_current_quota_error"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"message":"Organization-level RPM limit reached","type":"rate_limit_reached_error"}}"#,
        ),
        model: Doc(
            404,
            r#"{"error":{"message":"Model not found, or this account does not have permission to access the model","type":"resource_not_found_error"}}"#,
        ),
    },
    Row {
        preset: "zhipu",
        docs: "https://docs.bigmodel.cn/cn/faq/api-code",
        key: Live(
            401,
            r#"{"error":{"code":"401","message":"令牌已过期或验证不正确"}}"#,
        ),
        credit: Doc(
            429,
            r#"{"error":{"code":"1113","message":"您的账户已欠费，请充值后重试"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"code":"1302","message":"您的账户已达到速率限制，请您控制请求频率"}}"#,
        ),
        model: Doc(
            400,
            r#"{"error":{"code":"1211","message":"模型不存在，请检查模型代码"}}"#,
        ),
    },
    Row {
        preset: "aihubmix",
        docs: "https://docs.aihubmix.com/cn/FAQs/HTTP-Codes.md",
        key: Live(
            401,
            r#"{"error":{"message":"invalid key: nvalid (tid: 1)","type":"Aihubmix_api_error"}}"#,
        ),
        credit: Doc(
            403,
            r#"{"error":{"message":"Your account balance is insufficient. Please recharge your account to continue using the API.","type":"Aihubmix_api_error","code":"insufficient_user_quota"}}"#,
        ),
        limit: Doc(
            429,
            r#"{"error":{"message":"The xx model Too many requests; please try again later.","type":"Aihubmix_api_error"}}"#,
        ),
        model: Doc(
            400,
            r#"{"error":{"message":"Incorrect model ID. Please request to view the model page or you do not have permission to use this model","type":"Aihubmix_api_error"},"type":"error"}"#,
        ),
    },
];

/// Every preset has its row; a new one needs one too.
#[test]
fn every_preset_has_a_row() {
    let rows: Vec<_> = ROWS.iter().map(|r| r.preset).collect();
    let presets: Vec<_> = PRESETS
        .iter()
        .map(|p| p.id)
        .filter(|id| *id != "custom")
        .collect();
    assert_eq!(rows, presets);
}

/// #706: each cause is read as itself, whatever status it comes with.
#[test]
fn every_provider_error_is_read_as_its_cause() {
    let mut wrong = Vec::new();
    for row in ROWS {
        for (want, answer) in [
            (ErrorCause::Key, row.key),
            (ErrorCause::Credit, row.credit),
            (ErrorCause::Limit, row.limit),
            (ErrorCause::Model, row.model),
        ] {
            let (Live(status, body) | Doc(status, body)) = answer else {
                let Untold(why) = answer else { unreachable!() };
                assert!(!why.is_empty() && !row.docs.is_empty());
                continue;
            };
            let got = ProviderError::of_body(body).cause(Some(status));
            if got != want {
                wrong.push(format!(
                    "{} {want:?} read as {got:?}: {status} {body} ({})",
                    row.preset, row.docs
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Answers beside the table: other ones of the same providers, gateways, and
/// words that look like another cause.
#[test]
fn errors_that_look_like_others_are_told_apart() {
    for (status, body, want) in [
        (
            400,
            r#"{"type":"error","error":{"type":"billing_error","message":"x"}}"#,
            ErrorCause::Credit,
        ),
        (
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"You have reached your API usage limits","details":{"error_code":"enforced_spend_limit_reached"}}}"#,
            ErrorCause::Credit,
        ),
        // A limit the user set: its type says nothing (Anthropic's errors page).
        (
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified API usage limits. You will regain access on 2027-01-01 at 00:00 UTC."}}"#,
            ErrorCause::Credit,
        ),
        (
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified workspace API usage limits. You will regain access on 2027-01-01 at 00:00 UTC."}}"#,
            ErrorCause::Credit,
        ),
        (
            403,
            r#"[{"error":{"code":403,"message":"Your API key was reported as leaked. Please use another API key.","status":"PERMISSION_DENIED"}}]"#,
            ErrorCause::Key,
        ),
        (
            429,
            r#"{"error":{"message":"The engine is currently overloaded, please try again later","type":"engine_overloaded_error"}}"#,
            ErrorCause::Down,
        ),
        (
            429,
            r#"{"error":{"code":"1311","message":"当前订阅套餐暂未开放glm权限，模型不可用"}}"#,
            ErrorCause::Model,
        ),
        (
            404,
            r#"{"status":404,"title":"Not Found","detail":"Function not found for account"}"#,
            ErrorCause::Model,
        ),
        // one-api and new-api, which many gateways run.
        (
            401,
            r#"{"error":{"message":"该令牌额度已用尽","type":"one_api_error"}}"#,
            ErrorCause::Credit,
        ),
        (
            401,
            r#"{"error":{"message":"无效的令牌","type":"one_api_error"}}"#,
            ErrorCause::Key,
        ),
        (
            503,
            r#"{"error":{"code":"model_not_found","message":"No available channel for model x under group default (distributor)","type":"new_api_error"}}"#,
            ErrorCause::Model,
        ),
        // The same words in an error of the request itself.
        (
            400,
            r#"{"error":{"message":"This model's maximum context length is 8192 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
            ErrorCause::Request,
        ),
        (
            400,
            r#"{"error":{"message":"max_tokens is too large for this model","type":"invalid_request_error"}}"#,
            ErrorCause::Request,
        ),
        (
            400,
            r#"{"code":"invalid-argument","error":"Messages must not be empty."}"#,
            ErrorCause::Request,
        ),
        // No JSON object: the status alone.
        (502, "<html>invalid API key</html>", ErrorCause::Down),
        (401, "", ErrorCause::Key),
        (403, "[]", ErrorCause::Denied),
        (302, "null", ErrorCause::Request),
        (400, r#""text""#, ErrorCause::Request),
    ] {
        let got = ProviderError::of_body(body).cause(Some(status));
        assert_eq!(got, want, "{status} {body}");
    }
}

#[test]
fn an_error_in_the_stream_is_read_the_same_way() {
    for (error, want) in [
        (json!({"type": "authentication_error"}), ErrorCause::Key),
        (json!({"type": "permission_error"}), ErrorCause::Denied),
        (json!({"type": "rate_limit_error"}), ErrorCause::Limit),
        (json!({"type": "overloaded_error"}), ErrorCause::Down),
        (json!({"type": "api_error"}), ErrorCause::Down),
        (json!({"type": "not_found_error"}), ErrorCause::Request),
        (json!({"code": 402}), ErrorCause::Credit),
        (json!({"code": 429}), ErrorCause::Limit),
        (json!({"code": 502}), ErrorCause::Down),
        (
            json!({"code": null, "type": "insufficient_quota"}),
            ErrorCause::Credit,
        ),
        (
            json!({"code": "model_not_found", "type": "x"}),
            ErrorCause::Model,
        ),
        (json!("boom"), ErrorCause::Down),
    ] {
        let got = ProviderError::of_event(&json!({ "error": error })).cause(None);
        assert_eq!(got, want, "{error}");
    }
}

#[test]
fn the_text_is_the_providers_own_words() {
    for (body, text) in [
        (r#"[{"error":{"message":"bad key"}}]"#, "bad key"),
        (r#"{"error":"bad key"}"#, "bad key"),
        (r#"{"code":"x","error":"bad key"}"#, "bad key"),
        (r#"{"detail":"bad key"}"#, "bad key"),
        (r#"{"code":401,"msg":"bad key"}"#, "bad key"),
        ("<html>bad gateway</html>", "<html>bad gateway</html>"),
        (r#"{"a":1}"#, r#"{"a":1}"#),
        ("", ""),
    ] {
        assert_eq!(ProviderError::of_body(body).text(), text);
    }
}
