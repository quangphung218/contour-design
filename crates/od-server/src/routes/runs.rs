//! Runs (spec 2.2, 2.3): create, stream (SSE with replay), cancel, steer,
//! list; agent detection.

use crate::error::{ApiErr, ApiJson, ApiResult};
use crate::routes::byok_pages;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use od_content::prompt::{self, PromptInput, TranscriptTurn};
use od_content::skills::skill_cwd_alias_segment;
use od_contracts::{
    AgentInfo, AgentsResponse, ChatRequest, CommentStatus, CreateRunResponse, ErrorCode,
    MessageRole, RunActionResponse, RunResponse, RunStatus, RunsResponse, SkillSource,
    SteerRequest, TurnSkill, TurnSkillKind, UpdateCommentRequest, sse,
};
use od_runs::{Run, RunMeta, RunsError};
use od_runtime::env::{RunEnv, agent_env};
use od_runtime::stage::{SkillToStage, stage_skill};
use od_runtime::{LaunchSpec, PermissionMode, RunOutcome, SteerError};
use od_store::{AgentSession, NewTurn, Store, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing::Instrument;

/// SSE keepalive comment interval (spec 2.2).
pub const KEEPALIVE: Duration = Duration::from_secs(25);
/// Persisted event batches are written at least this often…
const BATCH_INTERVAL: Duration = Duration::from_millis(250);
/// …or when this many events are pending.
const BATCH_MAX: usize = 64;

fn conflict(code: ErrorCode, message: impl Into<String>) -> ApiErr {
    ApiErr::new(StatusCode::CONFLICT, code, message)
}

fn run_not_found() -> ApiErr {
    ApiErr::new(
        StatusCode::NOT_FOUND,
        ErrorCode::RunNotFound,
        "run not found",
    )
}

fn non_default(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "default")
        .map(str::to_owned)
}

/// The user's message as the chat shows and keeps it: `shownMessage` when
/// the turn has one (a prepared turn), else the request itself.
fn shown_message(req: &ChatRequest) -> &str {
    req.shown_message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&req.message)
}

/// Fingerprint of the logical request behind a `clientRequestId`.
fn request_hash(req: &ChatRequest) -> String {
    let logical = json!({
        "agentId": req.agent_id,
        "message": req.message,
        "shownMessage": req.shown_message,
        "projectId": req.project_id,
        "conversationId": req.conversation_id,
        "model": req.model,
        "skillId": req.skill_id,
        "skillIds": req.skill_ids,
        "designSystemId": req.design_system_id,
        "attachments": req.attachments,
        "pluginId": req.plugin_id,
        "pluginInputs": req.plugin_inputs,
        "commentAttachments": req.comment_attachments,
    });
    hex::encode(&Sha256::digest(logical.to_string().as_bytes())[..16])
}

fn safe_client_id(id: Option<&str>) -> ApiResult<Option<String>> {
    match id {
        None => Ok(None),
        Some(id)
            if !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) =>
        {
            Ok(Some(id.to_owned()))
        }
        Some(_) => Err(ApiErr::bad_request("invalid id")),
    }
}

/// `POST /api/runs` → 202.
pub async fn create(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<ChatRequest>,
) -> ApiResult<Response> {
    let def = od_runtime::def::find(&req.agent_id).ok_or_else(|| {
        ApiErr::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::AgentNotFound,
            od_contracts::unknown_agent_message(&req.agent_id),
        )
    })?;
    if req.message.trim().is_empty() {
        return Err(ApiErr::bad_request("message required"));
    }
    // An unknown plugin or missing plugin inputs fail before any run exists.
    crate::routes::media::plugins::applied_plugin(&state.content.snapshot(), &req)?;
    let client_request_id = safe_client_id(req.client_request_id.as_deref())?;
    let user_message_id = safe_client_id(req.user_message_id.as_deref())?.unwrap_or_else(new_id);
    let assistant_message_id =
        safe_client_id(req.assistant_message_id.as_deref())?.unwrap_or_else(new_id);
    let project_id = req.project_id.clone();
    let conversation_id = req.conversation_id.clone();
    // A send or a Retry moves the project up Recent projects, at the time
    // the user sent it (a queued message is sent later); never later than now.
    let sent_at = req.sent_at.map(|at| at.min(od_runs::now_ms()));
    let (project, conversation) = state
        .blocking(move |s| {
            let project = s.get_project(&project_id)?;
            if let Some(at) = sent_at {
                s.mark_project_sent(&project.id, at)?;
            }
            let conversation = match conversation_id {
                Some(cid) => s.get_conversation(&project.id, &cid)?,
                None => s.latest_or_new_conversation(&project.id)?,
            };
            Ok((project, conversation))
        })
        .await?;

    let run_id = new_id();
    let meta = RunMeta {
        run_id: run_id.clone(),
        agent_id: def.id.to_owned(),
        project_id: Some(project.id.clone()),
        conversation_id: Some(conversation.id.clone()),
        assistant_message_id: Some(assistant_message_id.clone()),
        client_request_id: client_request_id.clone(),
        request_hash: Some(request_hash(&req)),
        created_at: od_runs::now_ms(),
        prompt: od_runs::prompt_title(shown_message(&req)),
    };
    let (run, reused) = match state.runs.registry.create_or_reuse(meta) {
        Ok(found) => found,
        Err(RunsError::IdempotencyConflict) => {
            return Err(conflict(
                ErrorCode::IdempotencyConflict,
                "clientRequestId is already associated with a different logical run request",
            ));
        }
        Err(err) => return Err(ApiErr::internal(err.to_string())),
    };
    if reused {
        // Same key and same request (the registry checked the hash).
        return Ok(reused_response(&run));
    }

    // axum drops this future when the client disconnects. Once the run is
    // registered it must launch or end, so the rest runs in its own task.
    let task = state.runs.tasks.spawn(
        {
            let state = state.clone();
            let run = Arc::clone(&run);
            let conversation_id = conversation.id.clone();
            async move {
                let res = prepare_and_launch(
                    &state,
                    def,
                    &req,
                    &project,
                    &conversation_id,
                    &run,
                    &user_message_id,
                )
                .await;
                if let Err(err) = &res {
                    end_unlaunched(
                        &state,
                        &run,
                        &comment_ids(&req),
                        RunStatus::Failed,
                        Some(&err.message),
                        Some(od_contracts::FailureCategory::SpawnFailed),
                    )
                    .await;
                }
                res
            }
        }
        // The request's span: the launch and the run log under its id.
        .in_current_span(),
    );
    let Launched { resumed, skills } = task
        .await
        .map_err(|e| ApiErr::internal(format!("run launch failed: {e}")))??;
    Ok((
        StatusCode::ACCEPTED,
        ApiJson(CreateRunResponse {
            run_id,
            conversation_id: conversation.id,
            assistant_message_id,
            client_request_id,
            reused: false,
            resumed,
            skills,
        }),
    )
        .into_response())
}

/// Ends a run whose agent never started (prepare failed, or a cancel came
/// first). The turn may already be recorded; never leave it "running".
async fn end_unlaunched(
    state: &AppState,
    run: &Arc<Run>,
    comments: &[String],
    status: RunStatus,
    error: Option<&str>,
    failure_category: Option<od_contracts::FailureCategory>,
) {
    state.runs.tokens.revoke_run(run.id());
    let meta = run.meta().clone();
    let comments = comments.to_vec();
    let _ = state
        .blocking(move |s| {
            // Only a turn this run recorded: `begin_turn` refuses an
            // `assistantMessageId` another turn has, and that turn, its
            // message and the comments it applies, are not this run's.
            let Some(msg) = &meta.assistant_message_id else {
                return Ok(());
            };
            let ours = s
                .get_message(msg)?
                .is_some_and(|m| m.run_id.as_deref() == Some(meta.run_id.as_str()));
            if !ours {
                return Ok(());
            }
            if failure_category == Some(od_contracts::FailureCategory::AppQuit) {
                keep_app_quit(s, msg, &meta.run_id, 0);
            }
            s.finish_assistant_message(msg, "", status, 0)?;
            if let (Some(project), Some(conversation)) = (&meta.project_id, &meta.conversation_id) {
                set_comments(
                    s,
                    project,
                    conversation,
                    &comments,
                    settled_comment_status(status),
                )?;
            }
            Ok(())
        })
        .await;
    if let Some(error) = error {
        run.emit_error(error, None);
    }
    run.finish(od_contracts::RunEndPayload {
        status,
        code: None,
        signal: None,
        terminal_at: od_runs::now_ms(),
        artifact_paths: Vec::new(),
        resumable: false,
        retryable: false,
        failure_category,
        error: error.map(str::to_owned),
        error_code: None,
        error_params: Vec::new(),
    });
    // Only now: until the run is terminal a shutdown must find the Stop.
    state.runs.pending_cancels().remove(run.id());
}

fn reused_response(run: &Arc<Run>) -> Response {
    let meta = run.meta();
    (
        StatusCode::ACCEPTED,
        ApiJson(CreateRunResponse {
            run_id: meta.run_id.clone(),
            conversation_id: meta.conversation_id.clone().unwrap_or_default(),
            assistant_message_id: meta.assistant_message_id.clone().unwrap_or_default(),
            client_request_id: meta.client_request_id.clone(),
            reused: true,
            resumed: false,
            skills: Vec::new(),
        }),
    )
        .into_response()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn comment_ids(req: &ChatRequest) -> Vec<String> {
    req.comment_attachments
        .iter()
        .filter_map(|c| c.id.clone())
        .collect()
}

/// Moves the turn's preview comments to `status`: `applying` while the run
/// works on them, then `resolved` on success or back to `attached` so the
/// next turn carries them again. Comments deleted meanwhile are skipped.
fn set_comments(
    s: &Store,
    project_id: &str,
    conversation_id: &str,
    ids: &[String],
    status: CommentStatus,
) -> Result<(), StoreError> {
    for id in ids {
        let req = UpdateCommentRequest {
            status: Some(status),
            ..UpdateCommentRequest::default()
        };
        match s.update_comment(project_id, conversation_id, id, req) {
            Ok(_) | Err(StoreError::CommentNotFound) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn settled_comment_status(run: RunStatus) -> CommentStatus {
    if run == RunStatus::Succeeded {
        CommentStatus::Resolved
    } else {
        CommentStatus::Attached
    }
}

/// Everything resolved on the blocking pool before launch.
struct Prepared {
    cwd: PathBuf,
    prompt: String,
    fallback_prompt: Option<String>,
    resume_session_id: Option<String>,
    stable_hash: String,
    permission: PermissionMode,
    byok: Option<od_runtime::byok::ByokConfig>,
    /// Design Jury on for this run.
    critique: bool,
    /// The prompt asks the agent to look at its render (`--look`).
    look: bool,
    /// The pages an API-key run was sent.
    pages: od_runtime::pages::Pages,
}

/// Design Jury for this run (spec 1.5): a skill that requires it or opts
/// out decides; else the project's switch; else `OD_CRITIQUE_ENABLED`.
fn critique_enabled(project: &od_contracts::Project, skills: &[&od_content::SkillEntry]) -> bool {
    use od_contracts::CritiquePolicy;
    let policies = skills.iter().filter_map(|s| s.info.critique_policy);
    let mut decided = None;
    for policy in policies {
        match policy {
            CritiquePolicy::Required => decided = Some(true),
            CritiquePolicy::OptOut if decided.is_none() => decided = Some(false),
            _ => {}
        }
    }
    decided
        .or_else(|| crate::routes::agent_w3::critique_switch(project))
        .or_else(|| {
            std::env::var(crate::routes::agent_w3::CRITIQUE_ENV)
                .ok()
                .map(|v| matches!(v.trim(), "1" | "true" | "on"))
        })
        .unwrap_or(false)
}

/// What [`prepare_and_launch`] tells the request: whether the run resumes
/// a session, and the skills its turn asked for.
struct Launched {
    resumed: bool,
    skills: Vec<TurnSkill>,
}

/// The skills a turn asks for, in the order the agent gets them, each with
/// why and whether it still exists: the `@` skills (`skill_ids`), then the
/// request's `skill_id` (the project's, which the app sends with every
/// turn, or one the CLI picked), else the project's own; then the
/// plugin's. First mention wins; `dedup` alone only drops neighbours.
/// Does not fail: an id `kind_of` finds nothing for is kept as not found.
fn turn_skills(
    kind_of: impl Fn(&str) -> Option<TurnSkillKind>,
    req: &ChatRequest,
    project: &od_contracts::Project,
    plugin_skills: &[String],
) -> Vec<TurnSkill> {
    let project_skill = project.skill_id.as_deref();
    let mut asked: Vec<(&str, SkillSource)> = req
        .skill_ids
        .iter()
        .map(|id| (id.as_str(), SkillSource::Mention))
        .collect();
    asked.extend(req.skill_id.as_deref().map(|id| {
        let source = if Some(id) == project_skill {
            SkillSource::Project
        } else {
            SkillSource::Mention
        };
        (id, source)
    }));
    if asked.is_empty() {
        asked.extend(project_skill.map(|id| (id, SkillSource::Project)));
    }
    asked.extend(
        plugin_skills
            .iter()
            .map(|id| (id.as_str(), SkillSource::Plugin)),
    );
    let mut seen = std::collections::HashSet::new();
    asked
        .into_iter()
        .filter(|(id, _)| seen.insert(*id))
        .map(|(id, source)| {
            let kind = kind_of(id);
            TurnSkill {
                id: id.to_owned(),
                source,
                found: kind.is_some(),
                kind,
            }
        })
        .collect()
}

/// Records the turn, composes the prompt, decides on resume, stages
/// skills and launches.
async fn prepare_and_launch(
    state: &AppState,
    def: &'static od_runtime::RuntimeDef,
    req: &ChatRequest,
    project: &od_contracts::Project,
    conversation_id: &str,
    run: &Arc<Run>,
    user_message_id: &str,
) -> ApiResult<Launched> {
    let assistant_message_id = run.meta().assistant_message_id.clone().unwrap_or_default();
    let model = non_default(req.model.as_deref());
    let content = state.content.snapshot();
    let req2 = req.clone();
    let project2 = project.clone();
    let conversation = conversation_id.to_owned();
    let run_id = run.id().to_owned();
    let assistant = assistant_message_id.clone();
    let user_message = user_message_id.to_owned();
    let model2 = model.clone();
    // The key of this turn's `<od-next>` markers: shown only in its prompt,
    // so a page or file the agent reads cannot plant a suggestion.
    let next_step_key: String = uuid::Uuid::new_v4().simple().to_string()[..16].to_owned();
    let key_for_launch = next_step_key.clone();
    let bound = crate::routes::library::plugins::project_plugin_request(req, project);
    let plugin =
        crate::routes::media::plugins::applied_plugin(&content, bound.as_ref().unwrap_or(req))?;
    let turn_skills = turn_skills(
        |id| {
            if content.find_skill(id).is_some() {
                Some(TurnSkillKind::Skill)
            } else {
                content
                    .find_design_template(id)
                    .map(|_| TurnSkillKind::DesignTemplate)
            }
        },
        req,
        project,
        plugin.as_ref().map_or(&[][..], |p| p.skill_ids.as_slice()),
    );
    let skills_kept = turn_skills.clone();
    let prepared = state
        .blocking(move |s| {
            let root = s.project_root(&project2)?;
            let cwd = root.dir.clone();
            let prior = s.list_messages(&conversation)?;
            s.begin_turn(&NewTurn {
                conversation_id: &conversation,
                user_message_id: &user_message,
                assistant_message_id: &assistant,
                content: shown_message(&req2),
                prepared_message: req2
                    .shown_message
                    .is_some()
                    .then_some(req2.message.as_str()),
                attachments: &req2.attachments,
                agent_id: def.id,
                run_id: &run_id,
                skills: &skills_kept,
            })?;
            set_comments(
                s,
                &project2.id,
                &conversation,
                &comment_ids(&req2),
                CommentStatus::Applying,
            )?;

            // The skills found, in the turn's order (`turn_skills`).
            let skills: Vec<&od_content::SkillEntry> = skills_kept
                .iter()
                .filter_map(|t| {
                    content
                        .find_skill(&t.id)
                        .or_else(|| content.find_design_template(&t.id))
                })
                .collect();
            let ds_id = req2
                .design_system_id
                .clone()
                .or_else(|| project2.design_system_id.clone());
            let ds = ds_id
                .as_deref()
                .and_then(|id| content.find_design_system(id));
            let is_deck = project2
                .metadata
                .as_ref()
                .and_then(|m| m.kind)
                .is_some_and(|k| k == od_contracts::ProjectKind::Deck);
            let skill_requires: Vec<String> = skills
                .iter()
                .flat_map(|s| s.info.craft_requires.iter().cloned())
                .chain(plugin.iter().flat_map(|p| p.craft_requires.iter().cloned()))
                .collect();
            let requested =
                od_content::craft::resolve_craft_requirements(&od_content::craft::CraftRequest {
                    is_deck,
                    skill_requires: &skill_requires,
                    design_system_applies: &[],
                    design_system_exemptions: &[],
                });
            let (craft_body, craft_sections) =
                od_content::craft::load_craft_sections(&content.craft_dir, &requested);
            // The request's mode wins and sticks to the conversation;
            // otherwise the conversation's own mode.
            let session_mode = match req2.session_mode {
                Some(mode) => {
                    s.update_conversation(
                        &project2.id,
                        &conversation,
                        od_contracts::UpdateConversationRequest {
                            session_mode: Some(mode),
                            title: None,
                        },
                    )?;
                    mode
                }
                None => {
                    s.get_conversation(&project2.id, &conversation)?
                        .session_mode
                }
            };
            // "Remember…" and Settings ▸ Memory (switch, MEMORY.md, hooks):
            // global facts first, then the project's (track C2).
            let turn_memory =
                crate::routes::c2::memory::prepare_turn(s, &project2.id, &req2.message)?;
            let memory = turn_memory.facts;
            let critique = critique_enabled(&project2, &skills).then(|| prompt::CritiqueBrief {
                brand_name: ds.map_or("Unbranded", |d| d.summary.title.as_str()),
                brand_body: ds.map_or("", |d| d.body.as_str()),
                skill_id: skills.first().map_or("freeform", |s| s.info.id.as_str()),
            });
            // Settings ▸ Instructions & rules (the original's customInstructions).
            let user_instructions = s
                .data_dir()
                .app_setting("customInstructions")
                .and_then(|v| v.as_str().map(str::to_owned));
            let user_instructions = match (user_instructions, turn_memory.hooks) {
                (Some(u), Some(h)) => Some(format!("{u}\n\n{h}")),
                (u, h) => u.or(h),
            };
            let look = session_mode != od_contracts::SessionMode::Chat
                && prompt::agent_reads_images(def.id);
            let instructions = prompt::compose_instructions(&PromptInput {
                session_mode,
                locale: req2.locale.as_deref(),
                metadata: project2.metadata.as_ref(),
                user_instructions: user_instructions.as_deref(),
                project_instructions: project2.custom_instructions.as_deref(),
                design_system: ds,
                craft: Some((craft_body.as_str(), craft_sections.as_slice())),
                skills: &skills,
                plugin_block: plugin.as_ref().map(|p| p.prompt_block.as_str()),
                memory: &memory,
                critique,
                reads_images: look,
            });
            let critique = critique.is_some() && session_mode == od_contracts::SessionMode::Design;
            let is_api_run = def.stream_format == od_runtime::def::StreamFormat::Byok;
            let instructions = if is_api_run {
                prompt::without_image_reading(&instructions)
            } else {
                instructions
            };
            let stable_hash = prompt::stable_hash(&instructions);
            let cwd_str = cwd.to_string_lossy().into_owned();

            // Resume only when the stored session still matches (spec 2.3).
            let stored = s.get_agent_session(&conversation, def.id)?;
            let latest = s.latest_completed_assistant_id(&conversation)?;
            let resume = stored.filter(|st| {
                st.model == model2
                    && st.cwd.as_deref() == Some(cwd_str.as_str())
                    && st.last_message_id == latest
            });
            // An API-key model reads no file: it gets the pages as they are
            // on the disk now, once (#659).
            let answers = if is_api_run {
                byok_pages::answers(&root.dir, &prior)
            } else {
                Vec::new()
            };
            let shown = if is_api_run {
                let entry = project2.metadata.as_ref();
                byok_pages::for_turn(
                    &root,
                    entry.and_then(|m| m.entry_file.as_deref()),
                    &req2,
                    &prior,
                    &answers,
                    // Ask and Plan write no file: no page stops them.
                    session_mode == od_contracts::SessionMode::Design,
                )
            } else {
                byok_pages::TurnPages::default()
            };
            let unsaved = if is_api_run {
                let sent = shown.pages.sent.iter();
                let sent = sent.map(|p| p.text.len()).sum();
                byok_pages::said(
                    &prior,
                    &answers,
                    sent,
                    |path| byok_pages::is_there(&root.dir, path),
                    |m, path| byok_pages::is_undone(s, m, path),
                )
            } else {
                byok_pages::Said::default()
            };
            // A keep turn's row (#602) is no agent's turn and tells the
            // agent nothing: as after an undo, it reads the files as they
            // are. Its role is not `assistant`, so `latest` (the resume
            // key) never names it either.
            let said: Vec<(bool, std::borrow::Cow<'_, str>)> = prior
                .iter()
                .filter(|m| m.role != MessageRole::Keep)
                .map(|m| {
                    let assistant = m.role == MessageRole::Assistant;
                    let content = if assistant {
                        // Before the transcript cuts a long message: a cut
                        // block could not be told from prose.
                        od_contracts::artifact::replace_blocks(&m.content, |name, label| {
                            unsaved.note(&m.id, name).or_else(|| {
                                let page = shown.of_block(&answers, &m.id, name, label)?;
                                Some(format!("[An earlier version of {page} was here.]"))
                            })
                        })
                    } else {
                        m.content.as_str().into()
                    };
                    (assistant, content)
                })
                .collect();
            let turns: Vec<TranscriptTurn<'_>> = said
                .iter()
                .map(|(assistant, content)| TranscriptTurn {
                    assistant: *assistant,
                    content,
                })
                .collect();
            let transcript = prompt::transcript(&turns);
            // Each comment at its slide on the page the agent will read.
            let sent = crate::slide_follow::sent_on_disk(
                s,
                &project2.id,
                &conversation,
                &req2.comment_attachments,
            )?;
            let request = prompt::with_comment_attachments(&req2.message, &sent);
            let mut turn = prompt::next_steps_block(&next_step_key, req2.locale.as_deref());
            if is_api_run {
                let key = uuid::Uuid::new_v4().simple().to_string();
                let run = prompt::ApiRun {
                    pages: &shown.shown(),
                    not_shown: &shown.not_shown,
                    taken: &shown.taken(),
                    said: &unsaved.pages,
                    writes: session_mode == od_contracts::SessionMode::Design,
                };
                let block = prompt::api_run_block(&key, &run);
                turn = format!("{block}\n\n---\n{turn}");
            }
            let full = prompt::compose_user_message(
                Some(&instructions),
                (!is_api_run).then_some(cwd_str.as_str()),
                Some(&transcript),
                Some(&turn),
                &request,
                &req2.attachments,
            );
            let (prompt, fallback, resume_id) = match resume {
                Some(st) => {
                    let same = st.stable_prompt_hash.as_deref() == Some(stable_hash.as_str());
                    let short = prompt::compose_user_message(
                        (!same).then_some(instructions.as_str()),
                        None,
                        None,
                        Some(&turn),
                        &request,
                        &req2.attachments,
                    );
                    (short, Some(full), Some(st.session_id))
                }
                None => (full, None, None),
            };

            for skill in &skills {
                let alias = skill_cwd_alias_segment(&skill.dir);
                stage_skill(
                    &cwd,
                    &SkillToStage {
                        source_dir: &skill.dir,
                        alias: &alias,
                        skill_md: &skill.body,
                    },
                )?;
            }
            let byok = s
                .data_dir()
                .app_setting(od_runtime::byok::APP_CONFIG_KEY)
                .and_then(|v| od_runtime::byok::ByokConfig::from_value(&v));
            let permission = s
                .data_dir()
                .app_setting("agent_permission_mode")
                .or_else(|| s.data_dir().app_setting("agentPermissionMode"))
                .and_then(|v| v.as_str().map(PermissionMode::from_setting))
                .unwrap_or_default();
            // Last, once nothing can fail the turn: the project as the
            // agent finds it, for "Undo this turn" (#525). Never fails it.
            s.begin_checkpoint(&project2.id, &run_id);
            Ok(Prepared {
                cwd,
                prompt,
                fallback_prompt: fallback,
                resume_session_id: resume_id,
                stable_hash,
                permission,
                byok,
                critique,
                look,
                pages: shown.pages,
            })
        })
        .await?;

    let resumed = prepared.resume_session_id.is_some();
    let mcp = crate::routes::platform::mcp::for_agent(state, def.mcp, run.id()).await;
    let engine = &state.runs.engine;
    // The pictures the agent takes of its render (`od export --look`):
    // a folder of the turn's own, outside the project, removed at its end.
    let look_dir = prepared.look.then(|| look_dir(run.id())).flatten();
    let launched = {
        // Held across the check and `launch` so a concurrent cancel either
        // finds the run in the engine or leaves a pending cancel seen here.
        // The cancel stays pending until the run has ended
        // (`end_unlaunched`): a shutdown in between must still see the
        // user's Stop, not a run nobody stopped.
        let pending = state.runs.pending_cancels();
        if pending.contains(run.id()) {
            None
        } else {
            let token = state.runs.tokens.issue(
                run.id(),
                Some(&project.id),
                od_runtime::tokens::MIN_TOOL_TOKEN_TTL,
            );
            let od_bin = std::env::current_exe().ok();
            let hyperframes_bin = od_render_cdp::hyperframes_cli::find_hyperframes();
            let data_root = state.store.data_dir().root().to_path_buf();
            let mut env = agent_env(
                def,
                &engine.config().base_env,
                &engine.config().path,
                &RunEnv {
                    data_dir: Some(&data_root),
                    daemon_url: state.config.daemon_url.as_deref(),
                    tool_token: Some(&token),
                    project_id: Some(&project.id),
                    project_dir: Some(&prepared.cwd),
                    od_bin: od_bin.as_deref(),
                    run_id: Some(run.id()),
                    hyperframes_bin: hyperframes_bin.as_deref(),
                },
            );
            env.extend(mcp.env);
            if let Some(dir) = &look_dir {
                env.push((LOOK_DIR_ENV.into(), dir.path().into()));
            }
            env.extend(crate::routes::manage::settings::env_for(&data_root, def.id));
            Some(engine.launch(LaunchSpec {
                run: Arc::clone(run),
                def,
                cwd: prepared.cwd.clone(),
                prompt: prepared.prompt,
                fallback_prompt: prepared.fallback_prompt,
                model: model.clone(),
                reasoning: non_default(req.reasoning.as_deref()).or_else(|| {
                    // Settings ▸ Reasoning effort, per agent.
                    let models = state.store.data_dir().app_setting("agentModels")?;
                    non_default(models.get(def.id)?.get("reasoning")?.as_str())
                }),
                service_tier: {
                    // Settings ▸ Service tier, per agent.
                    let models = state.store.data_dir().app_setting("agentModels");
                    models.and_then(|m| non_default(m.get(def.id)?.get("serviceTier")?.as_str()))
                },
                bin: crate::routes::manage::settings::custom_bin(&data_root, def.id),
                extra_dirs: {
                    // Claude in Ask mode reads only the folders it is given.
                    let mut dirs = super::chat_ops::linked_dirs(&state.store, project);
                    dirs.extend(look_dir.as_ref().map(|d| d.path().to_path_buf()));
                    dirs
                },
                resume_session_id: prepared.resume_session_id,
                permission: prepared.permission,
                env,
                project_id: Some(project.id.clone()),
                byok: prepared.byok,
                pages: prepared.pages,
                mcp: mcp.launch,
                next_step_key: Some(key_for_launch),
            }))
        }
    };
    let Some(handle) = launched else {
        if let Some(file) = &mcp.file {
            let _ = std::fs::remove_file(file);
        }
        drop(look_dir);
        // Never launched: no turn to undo.
        let (pid, rid) = (project.id.clone(), run.id().to_owned());
        let _ = state
            .blocking(move |s| {
                s.drop_checkpoint(&pid, &rid);
                Ok(())
            })
            .await;
        // Stopped by a shutdown, not by Stop: told as Contour quitting.
        let category = state
            .runs
            .cut_by_shutdown(run.id())
            .then_some(od_contracts::FailureCategory::AppQuit);
        end_unlaunched(
            state,
            run,
            &comment_ids(req),
            RunStatus::Canceled,
            None,
            category,
        )
        .await;
        return Ok(Launched {
            resumed,
            skills: turn_skills,
        });
    };
    state.runs.tasks.spawn(
        persist_run(
            state.clone(),
            Arc::clone(run),
            handle,
            Finalize {
                project_id: project.id.clone(),
                comment_ids: comment_ids(req),
                conversation_id: conversation_id.to_owned(),
                agent_id: def.id.to_owned(),
                assistant_message_id,
                model,
                cwd: prepared.cwd.to_string_lossy().into_owned(),
                stable_hash: prepared.stable_hash,
                critique: prepared.critique,
                mcp_file: mcp.file,
                look_dir,
            },
        )
        .instrument(tracing::info_span!("run", run_id = %run.id())),
    );
    Ok(Launched {
        resumed,
        skills: turn_skills,
    })
}

struct Finalize {
    project_id: String,
    comment_ids: Vec<String>,
    conversation_id: String,
    agent_id: String,
    assistant_message_id: String,
    model: Option<String>,
    cwd: String,
    stable_hash: String,
    critique: bool,
    /// The run's MCP config (holds tokens); removed when the run ends.
    mcp_file: Option<PathBuf>,
    /// The agent's pictures of its render; removed when the run ends.
    look_dir: Option<tempfile::TempDir>,
}

/// Where `od export --look` writes (`od-cli` reads the same name).
const LOOK_DIR_ENV: &str = "OD_LOOK_DIR";

/// The name every turn's look folder starts with: `contour-look-<run>.<random>`.
const LOOK_PREFIX: &str = "contour-look-";

/// A look folder of no run this daemon knows (another data folder's, or
/// from before the run id was in the name) goes after this long.
pub(crate) const LOOK_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A new folder for one turn's pictures in the system temp folder (never
/// in the project: the file list and the turn's changes never see it),
/// named after its run so a start-up after a crash finds it
/// ([`sweep_look_dirs`]). `None` when it cannot be made: the agent then
/// skips the look.
fn look_dir(run_id: &str) -> Option<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(&format!("{LOOK_PREFIX}{run_id}."))
        .tempdir()
        .inspect_err(|e| tracing::warn!(error = %e, "no folder for the agent's look"))
        .ok()
}

/// Removes the look folders in `tmp` a crash left (#443): those of a run
/// `ended` says is over (every run of this data folder, at start-up), and
/// any older than `max_age`. A folder of another daemon's run, still going,
/// stays; a link is never followed. Returns how many went.
pub(crate) fn sweep_look_dirs(
    tmp: &std::path::Path,
    ended: impl Fn(&str) -> bool,
    max_age: Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(rest) = name.strip_prefix(LOOK_PREFIX) else {
            continue;
        };
        // `DirEntry::metadata` does not follow a link.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let of_an_ended_run = rest.rsplit_once('.').is_some_and(|(run, _)| ended(run));
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if !(of_an_ended_run || old) {
            continue;
        }
        match std::fs::remove_dir_all(entry.path()) {
            Ok(()) => removed += 1,
            Err(e) => {
                tracing::warn!(folder = %name, error = %e, "a look folder left by a crash stays")
            }
        }
    }
    removed
}

/// Agent payloads that are only meaningful live.
fn persisted(data: &Value) -> bool {
    !matches!(
        data.get("type").and_then(Value::as_str),
        Some("tool_input_delta" | "tool_in_flight")
    )
}

/// Writes the run's `agent` events into `message_event_batches` while it
/// streams, then finalizes the assistant message and the agent session.
async fn persist_run(
    state: AppState,
    run: Arc<Run>,
    handle: tokio::task::JoinHandle<RunOutcome>,
    mut fin: Finalize,
) {
    let mut sub = run.subscribe(0);
    let mut pending: Vec<Value> = Vec::new();
    let mut seq = 0i64;
    let mut last_id = 0u64;
    let mut tick = tokio::time::interval(BATCH_INTERVAL);
    let mut jury = fin.critique.then(od_runtime::critique::CritiqueReader::new);
    loop {
        let flush = tokio::select! {
            ev = sub.next() => match ev {
                Some(ev) => {
                    last_id = ev.id;
                    if ev.event == sse::AGENT && persisted(&ev.data) {
                        pending.push(ev.data.clone());
                    }
                    if let (Some(reader), Some(delta)) = (jury.as_mut(), text_delta(&ev))
                        && let Some(report) = reader.push(delta) {
                            // Comes back through `sub` and is persisted then.
                            run.emit(sse::AGENT, critique_event(&report));
                        }
                    pending.len() >= BATCH_MAX
                }
                None => break,
            },
            _ = tick.tick() => !pending.is_empty(),
        };
        if flush {
            let batch = std::mem::take(&mut pending);
            let (msg, rid) = (fin.assistant_message_id.clone(), run.id().to_owned());
            let n = seq;
            seq += 1;
            if let Err(err) = state
                .blocking(move |s| s.append_event_batch(&msg, &rid, n, &batch, last_id))
                .await
            {
                tracing::warn!(run = %run.id(), error = %err.message, "event batch write failed");
            }
        }
    }
    if !pending.is_empty() {
        let (msg, rid) = (fin.assistant_message_id.clone(), run.id().to_owned());
        let _ = state
            .blocking(move |s| s.append_event_batch(&msg, &rid, seq, &pending, last_id))
            .await;
    }
    let outcome = match handle.await {
        Ok(o) => o,
        Err(err) => {
            tracing::error!(run = %run.id(), error = %err, "run task failed");
            RunOutcome {
                status: run.status(),
                session_id: None,
                resumed: false,
                resume_failed: false,
                text: String::new(),
                exit_code: None,
                failure_category: None,
            }
        }
    };
    // A run fails after its request was answered (202): its id leads
    // Report Issue and Export diagnostics, as a failed request's does.
    if outcome.status == RunStatus::Failed {
        crate::request_id::remember_failed(run.id());
    }
    state.runs.tokens.revoke_run(run.id());
    // What the turn changed, before its message settles: a client that
    // sees it settled finds its checkpoint (#525). Before the jury's
    // file, which the app writes, not the agent.
    {
        let (pid, rid) = (fin.project_id.clone(), run.id().to_owned());
        let _ = state
            .blocking(move |s| {
                s.end_checkpoint(&pid, &rid);
                Ok(())
            })
            .await;
    }
    if let Some(file) = &fin.mcp_file {
        let _ = std::fs::remove_file(file);
    }
    if let Some(dir) = fin.look_dir.take()
        && let Err(e) = dir.close()
    {
        tracing::warn!(error = %e, "removing the agent's look folder");
    }
    let status = run.status();
    // Stopped, by Stop or by Contour quitting (QA-114): not the agent failing.
    let cut_off = status == RunStatus::Canceled;
    let verdict = jury
        .as_mut()
        .and_then(od_runtime::critique::CritiqueReader::finish);
    let run_id = run.id().to_owned();
    if status == RunStatus::Succeeded {
        // Before the message settles: a client that saw it settled reads
        // the project with its entry kept.
        let (rid, pid, end) = (run_id.clone(), fin.project_id.clone(), run.end_payload());
        let _ = state
            .blocking(move |s| {
                super::preview_tools::pin_entry(s, &rid, &pid, end);
                Ok(())
            })
            .await;
    }
    let res = state
        .blocking(move |s| {
            // The jury's file and report are extras: failing them must not
            // leave the message running.
            if let Some((mut report, artifact)) = verdict {
                // An interrupted jury ships its best closed round (track C2),
                // also when Contour closing interrupted it.
                let ships = status == RunStatus::Succeeded
                    || (cut_off && report.status == od_contracts::CritiqueStatus::Interrupted);
                if let Some(html) = artifact.filter(|_| ships) {
                    let path = format!(
                        "critique/{}.html",
                        run_id.chars().take(8).collect::<String>()
                    );
                    match s.write_file(&fin.project_id, &path, html.as_bytes(), true, None) {
                        Ok(_) => report.artifact_path = Some(path),
                        Err(err) => {
                            tracing::warn!(run = %run_id, error = %err, "critique artifact write failed");
                            report.degraded_reason =
                                Some(format!("the shipped artifact could not be saved: {err}"));
                        }
                    }
                }
                // The settled report closes the stored events.
                if let Err(err) = s.append_event_batch(
                    &fin.assistant_message_id,
                    &run_id,
                    i64::MAX,
                    &[critique_event(&report)],
                    last_id,
                ) {
                    tracing::warn!(run = %run_id, error = %err, "critique report write failed");
                }
            }
            if outcome.failure_category == Some(od_contracts::FailureCategory::AppQuit) {
                keep_app_quit(s, &fin.assistant_message_id, &run_id, last_id);
            }
            s.finish_assistant_message(&fin.assistant_message_id, &outcome.text, status, last_id)?;
            set_comments(
                s,
                &fin.project_id,
                &fin.conversation_id,
                &fin.comment_ids,
                settled_comment_status(status),
            )?;
            match (&outcome.session_id, status) {
                (Some(session), RunStatus::Succeeded) => s.save_agent_session(&AgentSession {
                    conversation_id: fin.conversation_id,
                    agent_id: fin.agent_id,
                    session_id: session.clone(),
                    stable_prompt_hash: Some(fin.stable_hash),
                    model: fin.model,
                    cwd: Some(fin.cwd),
                    last_message_id: Some(fin.assistant_message_id),
                })?,
                _ if outcome.resume_failed => {
                    s.delete_agent_session(&fin.conversation_id, &fin.agent_id)?;
                }
                _ => {}
            }
            Ok(())
        })
        .await;
    if let Err(err) = res {
        tracing::warn!(run = %run.id(), error = %err.message, "finalizing the message failed");
    }
}

/// Records the turn of each run whose `end` reached its log while the
/// daemon stopped before `persist_run` saw it ([`od_runs::LoadReport::ended_on_disk`]):
/// the events not yet in its message, the reply, and the run's status.
/// Start-up, before [`Store::fail_interrupted_messages`], which would
/// otherwise call the turn failed. A message of another run, or one no
/// longer running, is left as it is.
///
/// # Errors
/// SQLite or JSON errors.
pub(crate) async fn record_runs_ended_on_disk(
    store: &Store,
    runs: &od_runs::Runs,
    ids: &[String],
) -> Result<usize, StoreError> {
    let mut recorded = 0;
    for id in ids {
        let Some(run) = runs.get(id) else { continue };
        let Some(msg) = run.meta().assistant_message_id.clone() else {
            continue;
        };
        let Some(message) = store.get_message(&msg)? else {
            continue;
        };
        if message.run_id.as_deref() != Some(id.as_str())
            || message.run_status != Some(RunStatus::Running)
        {
            continue;
        }
        let stored = message.last_run_event_id.unwrap_or(0);
        let (mut missing, mut text, mut last_id) = (Vec::new(), String::new(), stored);
        // The run has ended: its whole log, then `None`.
        let mut sub = run.subscribe(0);
        while let Some(ev) = sub.next().await {
            last_id = last_id.max(ev.id);
            text.push_str(text_delta(&ev).unwrap_or_default());
            if ev.id > stored && ev.event == sse::AGENT && persisted(&ev.data) {
                missing.push(ev.data.clone());
            }
        }
        if !missing.is_empty() {
            // After every batch `persist_run` wrote (it counts up from 0).
            store.append_event_batch(&msg, id, i64::MAX - 1, &missing, last_id)?;
        }
        let text = od_contracts::next_step::strip(&text).into_owned();
        store.finish_assistant_message(&msg, &text, run.status(), last_id)?;
        recorded += 1;
    }
    Ok(recorded)
}

fn text_delta(ev: &od_runs::RunEvent) -> Option<&str> {
    if ev.event != sse::AGENT || ev.data.get("type").and_then(Value::as_str) != Some("text_delta") {
        return None;
    }
    ev.data.get("delta").and_then(Value::as_str)
}

/// Stores with turn `message` that Contour quitting stopped it, as an
/// `error` event coded [`od_contracts::APP_QUIT_CODE`]: the chat says so
/// when the turn is opened again, without the run's log (QA-114). Before
/// the critique report's batch (`i64::MAX`), which closes the events.
fn keep_app_quit(s: &Store, message: &str, run_id: &str, last_id: u64) {
    let event = serde_json::to_value(od_contracts::AgentEvent::Error {
        message: "Contour was quit while this run was in progress".to_owned(),
        code: Some(od_contracts::APP_QUIT_CODE.to_owned()),
        terminal: true,
    })
    .unwrap_or(Value::Null);
    if let Err(err) = s.append_event_batch(message, run_id, i64::MAX - 1, &[event], last_id) {
        tracing::warn!(run = %run_id, error = %err, "app quit mark write failed");
    }
}

/// The `agent` payload carrying a Design Jury report.
fn critique_event(report: &od_contracts::CritiqueReport) -> Value {
    serde_json::to_value(od_contracts::AgentEvent::Critique {
        report: report.clone(),
    })
    .unwrap_or(Value::Null)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsQuery {
    #[serde(default)]
    after: Option<u64>,
}

/// `GET /api/runs/:id/events`: SSE with replay from `Last-Event-ID` or
/// `?after=N`; a finished run sends its history and closes.
pub async fn events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let run = state.runs.registry.get(&id).ok_or_else(run_not_found)?;
    let after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or(q.after)
        .unwrap_or(0);
    let sub = run.subscribe(after);
    let body = stream::unfold(sub, |mut sub| async move {
        let ev = sub.next().await?;
        let event = Event::default()
            .id(ev.id.to_string())
            .event(ev.event.clone())
            .data(ev.data.to_string());
        Some((Ok::<_, Infallible>(event), sub))
    });
    let sse = Sse::new(body).keep_alive(KeepAlive::new().interval(KEEPALIVE).text("keepalive"));
    Ok((
        [
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        sse,
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    conversation_id: Option<String>,
    /// What the UI's run watcher asks on each poll (`od-ui` `notify.rs`):
    /// the runs still going and the runs made at or after `since` (ms),
    /// not the whole history again.
    #[serde(default)]
    since: Option<i64>,
}

/// Whether `since` lists a run: still going, or made at or after it.
fn since_keeps(since: Option<i64>, status: RunStatus, created_at: i64) -> bool {
    since.is_none_or(|s| !status.is_terminal() || created_at >= s)
}

pub async fn list(
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> ApiJson<RunsResponse> {
    let runs = state
        .runs
        .registry
        .list()
        .into_iter()
        .filter(|r| {
            q.project_id
                .as_deref()
                .is_none_or(|p| r.meta().project_id.as_deref() == Some(p))
                && q.conversation_id
                    .as_deref()
                    .is_none_or(|c| r.meta().conversation_id.as_deref() == Some(c))
        })
        .map(|r| r.info())
        .filter(|r| since_keeps(q.since, r.status, r.created_at))
        .collect();
    ApiJson(RunsResponse { runs })
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<RunResponse>> {
    let run = state.runs.registry.get(&id).ok_or_else(run_not_found)?;
    Ok(ApiJson(RunResponse { run: run.info() }))
}

/// `POST /api/runs/:id/cancel`. Idempotent: a finished run reports its
/// final status.
pub async fn cancel(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ApiJson<RunActionResponse>> {
    let run = state.runs.registry.get(&id).ok_or_else(run_not_found)?;
    state.runs.stop(&run);
    Ok(ApiJson(RunActionResponse {
        ok: true,
        status: run.status(),
    }))
}

/// `POST /api/runs/:id/steer`: 202, or 409 with `runtime_unsupported`,
/// `run_terminal` or `stdin_closed`.
pub async fn steer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<SteerRequest>,
) -> ApiResult<Response> {
    let run = state.runs.registry.get(&id).ok_or_else(run_not_found)?;
    if body.message.trim().is_empty() {
        return Err(ApiErr::bad_request("message required"));
    }
    match state.runs.engine.steer(&run, &body.message).await {
        Ok(()) => Ok((
            StatusCode::ACCEPTED,
            ApiJson(RunActionResponse {
                ok: true,
                status: run.status(),
            }),
        )
            .into_response()),
        Err(SteerError::NotFound) => Err(run_not_found()),
        Err(err) => {
            let code = match err {
                SteerError::RuntimeUnsupported => ErrorCode::RuntimeUnsupported,
                SteerError::RunTerminal | SteerError::NotFound => ErrorCode::RunTerminal,
                SteerError::StdinClosed => ErrorCode::StdinClosed,
            };
            Err(conflict(code, err.to_string()))
        }
    }
}

/// Whether a BYOK key is saved, which makes the BYOK agent available.
pub(crate) fn byok_configured(state: &AppState) -> bool {
    state
        .store
        .data_dir()
        .app_setting(od_runtime::byok::APP_CONFIG_KEY)
        .and_then(|v| od_runtime::byok::ByokConfig::from_value(&v))
        .is_some()
}

/// `GET /api/agents`: from the daemon's memory while each agent's binary
/// and `PATH` are as they were (`od_runtime::agent_cache`), the others
/// probed now. An answer all from memory is followed by a detection in the
/// background, for the next request.
pub async fn agents(State(state): State<AppState>) -> ApiJson<AgentsResponse> {
    let config = state.runs.engine.config();
    let byok = byok_configured(&state);
    let detected = state.runs.agents.detect_all(&config.path, byok).await;
    if detected.cached {
        let cache = Arc::clone(&state.runs.agents);
        crate::spawn::spawn_in_span(async move {
            cache.refresh_if_idle(&config.path, byok).await;
        });
    }
    found(&state, detected.agents).await
}

/// Records setup step 2 when an agent CLI is available.
async fn found(state: &AppState, agents: Vec<AgentInfo>) -> ApiJson<AgentsResponse> {
    if agents
        .iter()
        .any(|a| a.available && a.id != od_runtime::def::BYOK.id)
    {
        crate::routes::manage::usage::record_setup(state, od_contracts::SetupStep::AgentFound)
            .await;
    }
    ApiJson(AgentsResponse { agents })
}

/// Start-up: the first detection runs before the window asks, so its
/// `GET /api/agents` waits for this one instead of starting its own.
pub fn detect_agents_early(state: &AppState) {
    let config = state.runs.engine.config();
    let byok = byok_configured(state);
    let cache = Arc::clone(&state.runs.agents);
    crate::spawn::spawn_in_span(async move {
        cache.refresh(&config.path, byok).await;
    });
}

/// Onboarding ▸ Check again: the login shell's `PATH` is read again (an
/// agent installed while the app runs), then every agent is detected.
pub async fn rescan_agents(State(state): State<AppState>) -> ApiJson<AgentsResponse> {
    let path_changed = state.runs.engine.rescan_path().await;
    let config = state.runs.engine.config();
    let agents = state
        .runs
        .agents
        .refresh(&config.path, byok_configured(&state))
        .await;
    let available = agents
        .iter()
        .filter(|a| a.available && a.id != od_runtime::def::BYOK.id)
        .count();
    tracing::info!(path_changed, available, "agents rescanned");
    found(&state, agents).await
}

#[cfg(test)]
mod tests {
    /// A crash (`kill -9` mid-turn) leaves the turn's look folder; the next
    /// start removes it, and only what is this daemon's or old (#443).
    #[test]
    fn a_look_folder_left_by_a_crash_goes_at_start() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let made = |run: &str| {
            let d = tempfile::Builder::new()
                .prefix(&format!("{}{run}.", super::LOOK_PREFIX))
                .tempdir_in(tmp.path())
                .unwrap()
                .keep();
            fs::write(d.join("look-1.png"), b"png").unwrap();
            d
        };
        let ours = made("r-1.a");
        let theirs = made("r-2");
        let unnamed = tmp.path().join("contour-look-AbC123");
        fs::create_dir(&unnamed).unwrap();
        let file = tmp.path().join("contour-look-r-1.a.file");
        fs::write(&file, b"x").unwrap();
        let other = tmp.path().join("other-r-1.a.x");
        fs::create_dir(&other).unwrap();
        let ended = |run: &str| run == "r-1.a";
        assert_eq!(
            super::sweep_look_dirs(tmp.path(), ended, super::LOOK_MAX_AGE),
            1
        );
        assert!(!ours.exists());
        assert!(theirs.join("look-1.png").exists(), "another daemon's run");
        assert!(unnamed.exists() && file.exists() && other.exists());
        // Past the age, any look folder goes, but no other name.
        assert_eq!(
            super::sweep_look_dirs(tmp.path(), |_| false, Duration::ZERO),
            2
        );
        assert!(!theirs.exists() && !unnamed.exists());
        assert!(file.exists() && other.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_look_sweep_never_follows_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep.png"), b"x").unwrap();
        let link = tmp.path().join("contour-look-r-1.x");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        assert_eq!(
            super::sweep_look_dirs(tmp.path(), |_| true, Duration::ZERO),
            0
        );
        assert!(outside.path().join("keep.png").exists());
    }

    use super::*;
    use od_contracts::SkillSource::{Mention, Plugin, Project};

    fn project(skill: Option<&str>) -> od_contracts::Project {
        serde_json::from_value(json!({
            "id": "p", "name": "P", "skillId": skill, "createdAt": 0, "updatedAt": 0
        }))
        .unwrap_or_else(|e| panic!("{e}"))
    }

    fn req(skill_id: Option<&str>, skill_ids: &[&str]) -> ChatRequest {
        ChatRequest {
            skill_id: skill_id.map(str::to_owned),
            skill_ids: skill_ids.iter().map(|s| (*s).to_owned()).collect(),
            ..ChatRequest::default()
        }
    }

    fn got(skills: &[TurnSkill]) -> Vec<(&str, SkillSource, bool)> {
        skills
            .iter()
            .map(|s| (s.id.as_str(), s.source, s.found))
            .collect()
    }

    /// The run watcher's poll: a run going is listed however old, an ended
    /// one only when made at or after `since`; no `since` lists them all.
    #[test]
    fn since_lists_the_runs_going_and_the_ones_made_since() {
        assert!(since_keeps(Some(100), RunStatus::Running, 5));
        assert!(since_keeps(Some(100), RunStatus::Succeeded, 100));
        assert!(since_keeps(Some(100), RunStatus::Failed, 150));
        assert!(!since_keeps(Some(100), RunStatus::Succeeded, 99));
        assert!(!since_keeps(Some(100), RunStatus::Canceled, 0));
        assert!(since_keeps(None, RunStatus::Failed, 0));
    }

    const ALL: fn(&str) -> Option<TurnSkillKind> = |_| Some(TurnSkillKind::Skill);

    #[test]
    fn a_skill_picked_with_at_is_a_mention() {
        let skills = turn_skills(ALL, &req(None, &["article-magazine"]), &project(None), &[]);
        assert_eq!(got(&skills), [("article-magazine", Mention, true)]);
    }

    /// The app sends the project's skill with every turn (`skillId`).
    #[test]
    fn the_projects_skill_is_from_the_project_sent_or_not() {
        let p = project(Some("x"));
        for r in [req(Some("x"), &[]), req(None, &[])] {
            assert_eq!(got(&turn_skills(ALL, &r, &p, &[])), [("x", Project, true)]);
        }
        // `od run --skill y` on a project whose skill is x.
        assert_eq!(
            got(&turn_skills(ALL, &req(Some("y"), &[]), &p, &[])),
            [("y", Mention, true)]
        );
    }

    #[test]
    fn mentions_come_first_then_the_plugins_once_each() {
        let skills = turn_skills(
            ALL,
            &req(None, &["x", "y"]),
            &project(None),
            &["y".to_owned(), "z".to_owned()],
        );
        assert_eq!(
            got(&skills),
            [
                ("x", Mention, true),
                ("y", Mention, true),
                ("z", Plugin, true)
            ]
        );
        // As before: a mention keeps the project's skill sent along, after it.
        let skills = turn_skills(ALL, &req(Some("p"), &["x", "p"]), &project(Some("p")), &[]);
        assert_eq!(got(&skills), [("x", Mention, true), ("p", Mention, true)]);
    }

    #[test]
    fn a_skill_that_is_gone_is_kept_as_not_found() {
        let skills = turn_skills(
            |id| (id != "my-skill").then_some(TurnSkillKind::Skill),
            &req(None, &["my-skill", "other"]),
            &project(None),
            &[],
        );
        assert_eq!(
            got(&skills),
            [("my-skill", Mention, false), ("other", Mention, true)]
        );
    }
}
