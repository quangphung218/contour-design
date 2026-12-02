//! Speech providers outside [`crate::provider`]'s main table: OpenAI's
//! `audio/speech` (`gpt-4o-mini-tts`) and MiniMax `t2a_v2`
//! (`minimax-tts`, the speech default of the bundled `audio-jingle`
//! template). Request and response shapes follow the original renderers;
//! every call uses the user's key and base URL.

use crate::config::Credentials;
use crate::provider::{
    Job, MediaError, ModelDef, Provider, Rendered, Surface, base, json_of, key, truncate, upstream,
};
use serde_json::{Value, json};

const DEFAULT_SPEECH_TEXT: &str = "This is a test.";

fn prompt_or<'a>(job: &'a Job, fallback: &'a str) -> &'a str {
    if job.prompt.trim().is_empty() {
        fallback
    } else {
        job.prompt.trim()
    }
}

fn wire(def: ModelDef, creds: &Credentials) -> String {
    creds.model.clone().unwrap_or_else(|| def.wire.to_owned())
}

async fn post(
    http: &reqwest::Client,
    url: &str,
    bearer: Option<&str>,
    body: &Value,
    tag: &str,
) -> Result<reqwest::Response, MediaError> {
    let mut req = http.post(url).json(body);
    if let Some(k) = bearer {
        req = req.bearer_auth(k);
    }
    req.send().await.map_err(|e| upstream(tag, e))
}

/// Binary body of a successful response; an error status carries its text.
async fn bytes_of(res: reqwest::Response, tag: &str) -> Result<Vec<u8>, MediaError> {
    let status = res.status();
    if !status.is_success() {
        let text = res.text().await.unwrap_or_default();
        return Err(MediaError::Upstream(format!(
            "{tag} {}: {}",
            status.as_u16(),
            truncate(&text, 240)
        )));
    }
    let bytes = res.bytes().await.map_err(|e| upstream(tag, e))?.to_vec();
    if bytes.is_empty() {
        return Err(MediaError::Upstream(format!("{tag} returned zero bytes")));
    }
    Ok(bytes)
}

fn speech_url(base_url: &str) -> String {
    let (head, query) = base_url
        .split_once('?')
        .map_or((base_url, None), |(h, q)| (h, Some(q)));
    let path = format!("{}/audio/speech", head.trim_end_matches('/'));
    match query {
        Some(q) => format!("{path}?{q}"),
        None => path,
    }
}

/// Voices OpenAI's speech endpoint takes; anything else is a style note.
const OPENAI_TTS_VOICES: [&str; 11] = [
    "alloy", "ash", "ballad", "coral", "echo", "fable", "onyx", "nova", "sage", "shimmer", "verse",
];

fn note(parts: &[&str]) -> String {
    parts.join(" · ")
}

/// Calls the speech renderer for `def` (a pair not handled in
/// [`crate::provider::render`]).
///
/// # Errors
/// A pair with no renderer, a missing key, upstream failures.
pub async fn render(
    http: &reqwest::Client,
    def: ModelDef,
    job: &Job,
    creds: &Credentials,
) -> Result<Rendered, MediaError> {
    match (def.provider, def.surface) {
        (Provider::OpenAi, Surface::Audio) => openai_speech(http, def, job, creds).await,
        (Provider::MiniMax, Surface::Audio) => minimax_tts(http, def, job, creds).await,
        (p, s) => Err(MediaError::BadRequest(format!(
            "{} cannot make {s:?}",
            p.id()
        ))),
    }
}

async fn openai_speech(
    http: &reqwest::Client,
    def: ModelDef,
    job: &Job,
    creds: &Credentials,
) -> Result<Rendered, MediaError> {
    let k = key(creds, Provider::OpenAi)?;
    let wire = wire(def, creds);
    let (voice, instructions) = match job
        .voice
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(v) if OPENAI_TTS_VOICES.contains(&v) => (v.to_owned(), None),
        Some(style) => ("alloy".to_owned(), Some(style.to_owned())),
        None => ("alloy".to_owned(), None),
    };
    let mut body = json!({
        "model": wire,
        "input": prompt_or(job, DEFAULT_SPEECH_TEXT),
        "voice": voice,
        "response_format": "mp3",
    });
    if let (Some(style), "gpt-4o-mini-tts") = (&instructions, def.id) {
        body["instructions"] = json!(style);
    }
    let url = speech_url(&base(creds, Provider::OpenAi));
    let res = post(http, &url, Some(k), &body, "openai speech").await?;
    let bytes = bytes_of(res, "openai speech").await?;
    let size = format!("{} bytes", bytes.len());
    let mut bits = vec![format!("openai/{wire}"), voice];
    if instructions.is_some() {
        bits.push("styled".to_owned());
    }
    bits.extend(["mp3".to_owned(), size]);
    Ok(Rendered {
        note: bits.join(" · "),
        bytes,
        ext: ".mp3",
    })
}

/// MiniMax and SenseAudio answer 200 with `base_resp.status_code != 0` on
/// errors.
fn check_base_resp(data: &Value, tag: &str) -> Result<(), MediaError> {
    match data
        .pointer("/base_resp/status_code")
        .and_then(Value::as_i64)
    {
        Some(0) | None => Ok(()),
        Some(code) => Err(MediaError::Upstream(format!(
            "{tag} api error {code}: {}",
            data.pointer("/base_resp/status_msg")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ))),
    }
}

/// Hex audio of a `t2a_v2` answer (MiniMax, SenseAudio) and its length.
fn t2a_audio(data: &Value, tag: &str) -> Result<(Vec<u8>, String), MediaError> {
    check_base_resp(data, tag)?;
    let audio = data
        .pointer("/data/audio")
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| MediaError::Upstream(format!("{tag} response missing data.audio")))?;
    let bytes = hex::decode(audio).map_err(|e| upstream(tag, e))?;
    if bytes.is_empty() {
        return Err(MediaError::Upstream(format!("{tag} decoded zero bytes")));
    }
    let seconds = data
        .pointer("/extra_info/audio_length")
        .and_then(Value::as_f64)
        .map_or_else(
            || "?".to_owned(),
            |ms| format!("{}", (ms / 100.0).round() / 10.0),
        );
    Ok((bytes, seconds))
}

fn voice_or(job: &Job, fallback: &str) -> String {
    job.voice
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

async fn minimax_tts(
    http: &reqwest::Client,
    def: ModelDef,
    job: &Job,
    creds: &Credentials,
) -> Result<Rendered, MediaError> {
    let k = key(creds, Provider::MiniMax)?;
    let voice = voice_or(job, "male-qn-qingse");
    let body = json!({
        "model": def.wire,
        "text": prompt_or(job, DEFAULT_SPEECH_TEXT),
        "stream": false,
        "voice_setting": {"voice_id": voice, "speed": 1.0, "vol": 1.0, "pitch": 0},
        "audio_setting": {"sample_rate": 32000, "format": "mp3"},
    });
    let url = format!("{}/t2a_v2", base(creds, Provider::MiniMax));
    let res = post(http, &url, Some(k), &body, "minimax tts").await?;
    let data = json_of(res, "minimax tts").await?;
    let (bytes, seconds) = t2a_audio(&data, "minimax tts")?;
    Ok(Rendered {
        note: note(&[
            &format!("minimax/{}", def.wire),
            &voice,
            &format!("{seconds}s"),
            &format!("{} bytes", bytes.len()),
        ]),
        bytes,
        ext: ".mp3",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speech_url_keeps_what_was_typed() {
        assert_eq!(speech_url("https://x/v1/"), "https://x/v1/audio/speech");
        assert_eq!(
            speech_url("https://x/v1?k=1"),
            "https://x/v1/audio/speech?k=1"
        );
    }
}
