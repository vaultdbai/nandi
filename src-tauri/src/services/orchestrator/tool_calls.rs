//! Running a planned tool call once its checks pass (`call_gate`).

use super::*;

/// How a planned call stands after [`run_call`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Called {
    /// It has its result (or was skipped)
    Done,
    /// The run now waits on a person (an approval)
    OnPerson,
    /// It waits on the child chat it started (`a2a::children`)
    OnChild,
}

/// Runs one planned call if its checks pass (`call_gate`).
pub(super) async fn run_call(
    deps: &RunDeps,
    delegation: &DelegationSlot,
    engine: &Engine,
    ctx: &RunContext,
    messages: &[MessageRow],
    call: &PlannedCall,
    pipeline: &[Box<dyn TurnMiddleware>],
) -> Result<Called, String> {
    let bus = &deps.bus;
    let existing = messages.iter().find(|m| m.id == call.id);
    let done = existing
        .and_then(|m| serde_json::from_value::<ToolCallMeta>(m.metadata.clone()).ok())
        .is_some_and(|meta| meta.status == ToolCallStatus::Done);
    if done {
        return Ok(Called::Done);
    }
    // A call whose child chat started already: its answer, once it ended
    if call.tool == a2a::tool::NAME {
        match a2a::children::outcome_for_call(&bus.db, &ctx.run_id, &call.id).await? {
            Some(Some(outcome)) => {
                bus.tool_result(ctx, call, &outcome).await?;
                return Ok(Called::Done);
            }
            Some(None) => return Ok(Called::OnChild),
            None => {}
        }
    }

    // The same call keeps failing in this run: say so before asking anyone
    // to approve it or paying for it again
    if let Some(reason) = repeated_failure(messages, &ctx.run_id, call) {
        if existing.is_none() {
            bus.tool_call(ctx, call).await?;
        }
        let outcome = ToolOutcome {
            result: reason,
            is_error: true,
        };
        bus.tool_result(ctx, call, &outcome).await?;
        return Ok(Called::Done);
    }

    let gate = CallGate::new(LiveChecks {
        deps,
        ctx,
        pipeline,
    });
    let Clearance {
        connectors: allowed_connectors,
        plan: check,
    } = match gate.decide(call).await? {
        Verdict::Run(clearance) => clearance,
        Verdict::Refuse(reason) => {
            if existing.is_none() {
                bus.tool_call(ctx, call).await?;
            }
            let outcome = ToolOutcome {
                result: reason,
                is_error: true,
            };
            bus.tool_result(ctx, call, &outcome).await?;
            return Ok(Called::Done);
        }
        Verdict::Wait => return Ok(Called::OnPerson),
        // Rejected or expired: skip (the model is told when it replans)
        Verdict::Declined => return Ok(Called::Done),
    };

    if existing.is_none() {
        bus.tool_call(ctx, call).await?;
    }
    let data_run = if ctx.agent_id == STUDIO_AGENT_ID {
        None
    } else {
        data_run(deps, &ctx.run_id).await
    };
    // Screenshots go into the run's files, named for the current step
    let screenshot = check
        .screenshot
        .then(|| screenshot_call(ctx, call, check.plan.as_ref()))
        .flatten();
    let call = screenshot.as_ref().map_or(call, |(call, _)| call);
    let outcome = match engine {
        // A check-started run: nothing but the notes and that check's
        // tools, even if a model names another one
        _ if data_run.is_some_and(|source| !data_run_allows(source, &call.tool)) => ToolOutcome {
            result: format!(
                "Tool '{}' is not available in a turn started by the {} check",
                call.tool,
                if data_run == Some(SourceType::CalendarCheck) {
                    "calendar"
                } else {
                    "email"
                }
            ),
            is_error: true,
        },
        // A write into a shared folder the person allowed though it's
        // read-only for the agent (`folder_writes`): on the host, since the
        // container's mount may be read-only
        _ if call.tool == crate::services::folder_writes::WRITE_TOOL
            && allowed_connectors
                .as_deref()
                .is_some_and(crate::services::folder_writes::on_host) =>
        {
            let folders = deps
                .store
                .skill(&ctx.agent_id)
                .map(|skill| skill.folders)
                .unwrap_or_default();
            match crate::services::folder_writes::write_on_host(&folders, &call.args) {
                Ok(written) => ToolOutcome {
                    result: written.to_string(),
                    is_error: false,
                },
                Err(error) => ToolOutcome {
                    result: error,
                    is_error: true,
                },
            }
        }
        // Calendars and files (read-only): on the host, like mail
        _ if ctx.agent_id != STUDIO_AGENT_ID
            && crate::services::workspace::tool::is_workspace_tool(&call.tool) =>
        {
            match app_state(deps) {
                Some(state) => {
                    let allowed = allowed_connectors.clone().unwrap_or_default();
                    crate::services::workspace::tool::call(&state, &allowed, &call.tool, &call.args)
                        .await
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // An Inbox chat's decision, confirmed by the user: the same service
        // call as the item's button (`inbox::tool`)
        _ if inbox::tool::is_decision_tool(&call.tool) => match app_state(deps) {
            Some(state) if ctx.agent_id == DEFAULT_AGENT => {
                // A know-me card may have edited the proposal before the
                // confirm: the approval's arguments are the confirmed ones
                let args =
                    inbox::tool::confirmed_args(&state, &ctx.run_id, &call.id, &call.args).await;
                inbox::tool::call(&state, &ctx.conversation_id, &call.tool, &args).await
            }
            _ => ToolOutcome {
                result: format!(
                    "Tool '{}' only works in an Inbox item's chat with Nandi",
                    call.tool
                ),
                is_error: true,
            },
        },
        // Nandi's work tools: on the host
        _ if ctx.agent_id == DEFAULT_AGENT && requests::tool::is_work_tool(&call.tool) => {
            match app_state(deps) {
                Some(state) => {
                    // In an intake thread: its source, and everything queues
                    let thread = intake::thread::is_thread(&ctx.conversation_id)
                        .then(|| ctx.conversation_id.clone());
                    let thread_source = match &thread {
                        Some(id) => {
                            let id = id.clone();
                            state
                                .db()
                                .call(move |conn| Ok(intake::thread::source(conn, &id)))
                                .await
                                .ok()
                                .flatten()
                        }
                        None => None,
                    };
                    let source =
                        thread_source.unwrap_or_else(|| requests::tool::source_of(data_run));
                    // Doing a step of a plan, or started by a trigger (the
                    // mail check reads mail too): what it starts waits for the user
                    let unattended = requests::self_step::is_conversation(&ctx.conversation_id)
                        || request_step(deps, &ctx.run_id).await.is_some()
                        || requests::tool::unattended(run_source(deps, &ctx.run_id).await);
                    requests::tool::call(&state, source, thread, unattended, &call.tool, &call.args)
                        .await
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // Nandi's to-do tools: on the host, no approval (like the notes)
        _ if ctx.agent_id == DEFAULT_AGENT && todos::tool::is_todo_tool(&call.tool) => {
            match app_state(deps) {
                // A run for someone else never reaches the user's list
                Some(_) if !todos::tool::allowed_in(run_source(deps, &ctx.run_id).await) => {
                    ToolOutcome {
                        result: todos::tool::REFUSED_FOR_OTHERS.to_string(),
                        is_error: true,
                    }
                }
                Some(state) => {
                    let done = todos::tool::call(&state, &ctx.agent_id, &call.tool, &call.args);
                    // Asked from a phone: the record names it
                    match crate::services::own_devices::device_of_run(state.db(), &ctx.run_id).await
                    {
                        Some(device) => {
                            crate::services::inbox::audit::on_device(device, done).await
                        }
                        None => done.await,
                    }
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // Nandi reads what is wrong on this computer: on the host, read-only
        _ if ctx.agent_id == DEFAULT_AGENT && problems::tool::is_problems_tool(&call.tool) => {
            if problems::tool::allowed_in(run_source(deps, &ctx.run_id).await) {
                problems::tool::call()
            } else {
                ToolOutcome {
                    result: problems::tool::REFUSED_FOR_OTHERS.to_string(),
                    is_error: true,
                }
            }
        }
        // Nandi reads the built-in help guide: on the host, read-only, and
        // only when its agent.md lists the tool
        _ if ctx.agent_id == DEFAULT_AGENT
            && crate::services::help::tool::is_help_tool(&call.tool)
            && !crate::services::help::tool::offered(&deps.store, &ctx.agent_id).is_empty() =>
        {
            crate::services::help::tool::call(&call.args)
        }
        // Settings from the chat: on the host, Nandi's own chat only
        _ if crate::services::settings_chat::is_settings_tool(&call.tool) => {
            let source = run_source(deps, &ctx.run_id).await;
            crate::services::settings_chat::call(
                &deps.store,
                app_state(deps).as_ref(),
                &ctx.agent_id,
                &ctx.conversation_id,
                source,
                &call.tool,
                &call.args,
            )
            .await
        }
        // The weekly retro's tools: on the host, in that run only
        _ if ctx.agent_id == DEFAULT_AGENT
            && crate::services::retro::tool::is_retro_tool(&call.tool) =>
        {
            match app_state(deps) {
                Some(state) if is_retro_run(deps, &ctx.run_id).await => {
                    let retro = crate::services::retro::Retro::of(&state);
                    let (run_id, tool, args) =
                        (ctx.run_id.clone(), call.tool.clone(), call.args.clone());
                    let outcome = tokio::task::spawn_blocking(move || {
                        crate::services::retro::tool::call(
                            &retro,
                            &run_id,
                            &tool,
                            &args,
                            crate::db::now_ms(),
                        )
                    })
                    .await
                    .unwrap_or_else(|e| ToolOutcome {
                        result: format!("The retro stopped: {e}"),
                        is_error: true,
                    });
                    if call.tool == crate::services::retro::tool::PROPOSE && !outcome.is_error {
                        events::emit(state.bus(), &crate::services::retro::RetroChanged {});
                    }
                    outcome
                }
                _ => ToolOutcome {
                    result: format!("Tool '{}' is not available in this run", call.tool),
                    is_error: true,
                },
            }
        }
        // The agent's own pages: on the host, read-only
        _ if ctx.agent_id != STUDIO_AGENT_ID
            && crate::services::agent_pages::is_show_page(&call.tool) =>
        {
            let browser = deps
                .store
                .skill(&ctx.agent_id)
                .is_ok_and(|skill| crate::services::agent_pages::has_browser(&skill.pilots));
            crate::services::agent_pages::call(&ctx.agent_id, &call.args, browser)
        }
        // Mail (read-only): on the host, for an agent the user let read it
        _ if ctx.agent_id != STUDIO_AGENT_ID && email::tool::is_mail_tool(&call.tool) => {
            match app_state(deps) {
                Some(state) => {
                    let allowed = allowed_connectors.unwrap_or_default();
                    email::tool::call(&state, &ctx.agent_id, &allowed, &call.tool, &call.args).await
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // Deferred loading: answered here, never in a container
        _ if call.tool == tool_search::TOOL_SEARCH_NAME => tool_search::call(bus, ctx, &call.args),
        // The run plan: on the host, for every agent
        _ if ctx.agent_id != STUDIO_AGENT_ID
            && crate::services::run_plan::tool::is_plan_tool(&call.tool) =>
        {
            crate::services::run_plan::tool::call(bus, ctx, &call.tool, &call.args).await
        }
        // A proposed playbook the user approved: written on the host
        _ if ctx.agent_id != STUDIO_AGENT_ID && playbooks::is_propose(&call.tool) => {
            playbooks::apply(&deps.store, &ctx.agent_id, &call.args)
        }
        // A pilot the person let the agent use: agent.md and the grants,
        // on the host (`pilots::request`)
        _ if ctx.agent_id != STUDIO_AGENT_ID
            && crate::services::pilots::request::is_request(&call.tool) =>
        {
            let state = app_state(deps);
            crate::services::pilots::request::apply(
                &deps.store,
                &deps.bus.db,
                state.as_ref(),
                &ctx.agent_id,
                &call.args,
            )
            .await
        }
        // Playbooks (read-only): on the host, from the agent's `skills/`
        _ if ctx.agent_id != STUDIO_AGENT_ID && playbooks::is_playbook_tool(&call.tool) => {
            playbooks::call(&deps.store, &ctx.agent_id, &call.tool, &call.args)
        }
        // Studio's read-only tools: answered on the host, whatever the engine
        // Nandi making agents and automations in the person's chats
        _ if (ctx.agent_id == STUDIO_AGENT_ID && studio::tools::is_studio_tool(&call.tool))
            || (ctx.agent_id == DEFAULT_AGENT
                && studio::tools::is_build_tool(&call.tool)
                && db::is_chat(&ctx.conversation_id, &ctx.agent_id)
                && !db::is_phone_chat(&ctx.conversation_id)) =>
        {
            match app_state(deps) {
                Some(state) => studio::tools::call(&state, &call.tool, &call.args).await,
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // A2A: runs on the delegator whatever the engine. Work for this
        // Nandi's own agents is a child chat the run waits for
        _ if call.tool == a2a::tool::NAME => {
            let parent = a2a::children::ParentCall {
                agent_id: ctx.agent_id.clone(),
                run_id: ctx.run_id.clone(),
                call_id: call.id.clone(),
                conversation_id: ctx.conversation_id.clone(),
            };
            match a2a::tool::start(delegation.get(), &deps.store, &bus.db, &parent, &call.args)
                .await
            {
                a2a::tool::Step::Done(outcome) => outcome,
                a2a::tool::Step::Waiting => return Ok(Called::OnChild),
            }
        }
        // People tools: read the network and the task log on the host
        _ if ctx.agent_id != STUDIO_AGENT_ID && a2a::people::is_people_tool(&call.tool) => {
            match app_state(deps) {
                Some(state) => {
                    a2a::people::call(&state, &deps.store, &ctx.agent_id, &call.tool, &call.args)
                        .await
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // Supervising child chats, and Nandi's runs list: on the host,
        // scoped to this chat's own child chats (`a2a::supervise`)
        _ if ctx.agent_id != STUDIO_AGENT_ID && a2a::supervise::is_supervise_tool(&call.tool) => {
            match app_state(deps) {
                Some(state) => {
                    a2a::supervise::call(
                        &state,
                        &ctx.agent_id,
                        &ctx.conversation_id,
                        &call.tool,
                        &call.args,
                    )
                    .await
                }
                None => ToolOutcome {
                    result: format!("Tool '{}' is not available right now", call.tool),
                    is_error: true,
                },
            }
        }
        // Clarification: blocks until the requester answers
        _ if call.tool == a2a::tool::ASK_REQUESTER => {
            a2a::tool::ask_requester(
                delegation.clarifier(),
                &ctx.run_id,
                &ctx.agent_id,
                &call.args,
            )
            .await
        }
        Engine::Canned(canned) => {
            tokio::time::sleep(canned.token_delay() * 4).await;
            // What the proxy refused the page, as `browser::call` notes it
            if let Some((pilot, _)) = pilots::sites::requested_page(&call.tool, &call.args) {
                let refused = canned.refused_hosts(call);
                if !refused.is_empty() {
                    let browser = pilots::browser::identity(&pilot, &ctx.agent_id);
                    pilots::sites::need(&browser, &refused);
                }
            }
            canned.execute(call)
        }
        Engine::Llm => run_in_container(deps, ctx, call).await,
    };
    // A page that didn't open because the proxy refused hosts it needed:
    // the card to allow them comes now, in this call, and the call runs
    // again once the person answers. Never a dead end.
    if page_needs_sites(ctx, call, &outcome) {
        if let Verdict::Wait = gate.decide(call).await? {
            return Ok(Called::OnPerson);
        }
    }
    // The agent's own web call reached for a site it may not open: the card
    // comes now, right here in the run
    let mut outcome = outcome;
    if let Some(called) = ask_web_sites(deps, ctx, call, &mut outcome).await? {
        return Ok(called);
    }
    bus.tool_result(ctx, call, &outcome).await?;
    if let (Some((_, file)), false) = (&screenshot, outcome.is_error) {
        crate::services::run_plan::tool::link_screenshot(bus, ctx, file).await;
    }
    Ok(Called::Done)
}

/// Failures that may pass on their own: a retry is always fine
fn is_transient(error: &str) -> bool {
    let text = error.to_lowercase();
    [
        "timed out",
        "timeout",
        "connection",
        "network",
        "rate limit",
        "too many requests",
        "429",
        "500",
        "502",
        "503",
        "504",
        "temporar",
        "unavailable",
        "try again",
        "overloaded",
    ]
    .iter()
    .any(|hint| text.contains(hint))
}

/// The refusal to send back when this exact call (tool and arguments) has
/// failed twice in a row in `run_id`: one retry is always allowed. Any
/// success in the run since (a fix, a write) resets the count, and a
/// transient error never counts, so fix-and-retest and flaky networks work.
fn repeated_failure(messages: &[MessageRow], run_id: &str, call: &PlannedCall) -> Option<String> {
    let mut failures = 0;
    let mut first_line = None;
    for meta in messages
        .iter()
        .filter(|m| m.role == role::TOOL_CALL && m.run_id.as_deref() == Some(run_id))
        .filter_map(|m| serde_json::from_value::<ToolCallMeta>(m.metadata.clone()).ok())
        .filter(|meta| meta.status == ToolCallStatus::Done)
    {
        let text = meta.result.as_deref().unwrap_or("");
        if !meta.is_error {
            failures = 0;
        } else if meta.tool == call.tool && meta.args == call.args {
            if is_transient(text) {
                failures = 0;
            } else {
                if failures == 0 {
                    first_line = text.lines().next().map(str::to_string);
                }
                failures += 1;
            }
        }
    }
    if failures < 2 {
        return None;
    }
    Some(format!(
        "This exact call already failed in this run: {}. Change the input or try another approach.",
        first_line.as_deref().unwrap_or("(no message)")
    ))
}

/// Answers a planned call with an error without running it (a step's
/// delegations past `a2a::children::MAX_FAN_OUT`)
pub(super) async fn refuse_call(
    bus: &EventBus,
    ctx: &RunContext,
    messages: &[MessageRow],
    call: &PlannedCall,
    reason: &str,
) -> Result<(), String> {
    let existing = messages.iter().find(|m| m.id == call.id);
    let done = existing
        .and_then(|m| serde_json::from_value::<ToolCallMeta>(m.metadata.clone()).ok())
        .is_some_and(|meta| meta.status == ToolCallStatus::Done);
    if done {
        return Ok(());
    }
    if existing.is_none() {
        bus.tool_call(ctx, call).await?;
    }
    let outcome = ToolOutcome {
        result: reason.to_string(),
        is_error: true,
    };
    bus.tool_result(ctx, call, &outcome).await
}

/// Whether `call` is Nandi's own page reader, which runs on the host and
/// changes nothing: when a site it was refused is allowed, it just runs again
fn reads_a_page(call: &PlannedCall) -> bool {
    call.tool.rsplit("__").next() == Some("read_page")
}

/// The card for hosts `call` (not a browser's) was refused: `read_page`
/// asks first and runs again once the person answers; any other tool
/// (its `/fetch`, a command's `curl` or `pip` through the proxy) has its
/// result delivered with a note, and the card follows, so the agent
/// tries again after the answer. `None`: nothing to ask.
async fn ask_web_sites(
    deps: &RunDeps,
    ctx: &RunContext,
    call: &PlannedCall,
    outcome: &mut ToolOutcome,
) -> Result<Option<Called>, String> {
    use crate::services::access::{self, Decision};
    if ctx.agent_id == STUDIO_AGENT_ID
        || pilots::tools::parse_tool_name(&call.tool).is_some()
        || !access::web_needs_sites(&ctx.agent_id)
    {
        return Ok(None);
    }
    let Some(state) = app_state(deps) else {
        return Ok(None);
    };
    // Nobody is watching a scheduled or automatic run: no card to answer.
    // The refusal is noted in the result, and what it needed is dropped.
    if crate::services::requests::tool::unattended(
        super::llm_step::run_source(deps, &ctx.run_id).await,
    ) {
        let hosts = pilots::sites::take_needed(&pilots::sites::web_identity(&ctx.agent_id));
        if !hosts.is_empty() {
            outcome.result.push_str(&format!(
                "

Nandi couldn't reach {} from this call: not one of this agent's allowed sites. Nobody is watching this run to ask, so carry on without it, or say in your answer what you needed it for.",
                hosts.join(", ")
            ));
        }
        return Ok(None);
    }
    let skill = deps.store.skill(&ctx.agent_id).ok();
    let Some(Decision::Ask(request)) = access::web_decision(
        &state,
        skill.as_ref(),
        &ctx.agent_id,
        &ctx.run_id,
        &call.tool,
        &call.args,
    )
    .await
    else {
        return Ok(None);
    };
    let again = reads_a_page(call);
    if !again {
        let hosts = request
            .site
            .iter()
            .flat_map(|site| std::iter::once(&site.host).chain(&site.also))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        outcome.result.push_str(&format!(
            "

Nandi couldn't reach {hosts} from this call: not one of this agent's allowed sites.              The person is being asked to allow it. Once they answer, try again; if they say no, carry on without it."
        ));
        deps.bus.tool_result(ctx, call, outcome).await?;
    }
    match ask_access_card(deps, ctx, call, &request).await? {
        AccessGate::Wait => Ok(Some(Called::OnPerson)),
        // Asked before and answered (it runs again, or not): as it stands
        _ if again => Ok(None),
        _ => Ok(Some(Called::Done)),
    }
}

/// Whether `call` opened no page and its browser needs hosts nobody was
/// asked about yet
fn page_needs_sites(ctx: &RunContext, call: &PlannedCall, outcome: &ToolOutcome) -> bool {
    outcome.is_error
        && pilots::sites::requested_page(&call.tool, &call.args).is_some_and(|(pilot, _)| {
            pilots::sites::has_needed(&pilots::browser::identity(&pilot, &ctx.agent_id))
        })
}

/// `call` (the browser's screenshot) saving to `browser/<run>/<step>-<n>.png`
/// in the agent's work folder, with that name
fn screenshot_call(
    ctx: &RunContext,
    call: &PlannedCall,
    plan: Option<&crate::services::run_plan::RunPlan>,
) -> Option<(PlannedCall, String)> {
    use crate::services::run_plan::screenshots;
    let workdir = crate::utils::nandi_config::work_dir()
        .ok()?
        .join(&ctx.agent_id);
    let step = plan.and_then(|p| p.current()).map_or(0, |(n, _)| n);
    let name = screenshots::next_name(&workdir, &ctx.run_id, step);
    let mut call = call.clone();
    if !call.args.is_object() {
        call.args = serde_json::json!({});
    }
    call.args["filename"] = serde_json::Value::from(name.clone());
    call.args["type"] = serde_json::Value::from("png");
    Some((call, name))
}

/// [`execute_tool`], with a failure to run it at all (the runtime didn't
/// start, the tool server broke or timed out, the agent can't be read) as
/// the call's error result. Never a run that stops with the call still
/// spinning: the model reads why and can work around it, and the tool card
/// shows the same reason.
pub(super) async fn run_in_container(
    deps: &RunDeps,
    ctx: &RunContext,
    call: &PlannedCall,
) -> ToolOutcome {
    execute_tool(deps, ctx, call)
        .await
        .unwrap_or_else(|reason| ToolOutcome {
            result: format!("Tool '{}' couldn't run: {reason}", call.tool),
            is_error: true,
        })
}

/// Executes a model-requested tool in the agent's container.
pub(super) async fn execute_tool(
    deps: &RunDeps,
    ctx: &RunContext,
    call: &PlannedCall,
) -> Result<ToolOutcome, String> {
    let unavailable = |reason: &str| ToolOutcome {
        result: format!("Tool '{}' is not available: {reason}", call.tool),
        is_error: true,
    };
    if ctx.agent_id == STUDIO_AGENT_ID {
        return Ok(unavailable("Studio has no tools"));
    }
    // Not offered, but a model may still name it (e.g. from history)
    let name = call.tool.clone();
    let disabled = deps
        .bus
        .db
        .call(move |conn| Ok(crate::services::tools::disabled_tool_names(conn)?.contains(&name)))
        .await
        .unwrap_or(false);
    if disabled {
        return Ok(unavailable("it's switched off in the tool catalog"));
    }
    // Its agent.md narrowed by its policies; a broken policy stops it here
    let skill = deps.store.skill(&ctx.agent_id)?;
    // Pilots: host-side, governed by agent.md `pilots:` + consent
    if let Some((pilot, _)) = pilots::tools::parse_tool_name(&call.tool) {
        if !skill.pilots.iter().any(|p| p == pilot) {
            crate::services::policies::record_refused(
                &deps.store,
                &ctx.agent_id,
                &call.id,
                &format!("pilot {pilot}"),
            );
            return Ok(unavailable("a policy doesn't allow this pilot"));
        }
        let agent = deps.store.agent(&ctx.agent_id)?;
        let outcome =
            pilots::tools::call(&deps.bus, &agent, &call.id, &call.tool, &call.args).await;
        // Trackers the browser refused without asking go on the run's record
        if pilots::browser::is_browser(pilot) {
            pilots::trackers::record_blocked(&deps.bus, &ctx.run_id, &ctx.agent_id, pilot).await;
        }
        return Ok(outcome);
    }
    if let Some(outcome) = connector_call(connector_registry(deps), deps, ctx, call).await {
        return Ok(outcome);
    }
    if !skill.allows_tool(&call.tool) {
        return Ok(unavailable(
            "not allowed by this agent's agent.md or its policies",
        ));
    }
    let runtime = deps
        .runtimes
        .get_or_start(&skill)
        .await
        .map_err(|e| format!("Couldn't start the agent's runtime: {e}"))?;
    if !runtime.tools.iter().any(|t| t.name == call.tool) {
        return Ok(unavailable("the runtime doesn't provide it"));
    }
    match runtime.mcp.call_tool(&call.tool, &call.args).await {
        Ok(outcome) => Ok(ToolOutcome {
            result: outcome.content,
            is_error: outcome.is_error,
        }),
        Err(e) => {
            // The session is broken; start fresh next time
            deps.runtimes.invalidate(&ctx.agent_id).await;
            Err(e.0)
        }
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::*;
    use serde_json::{json, Value};

    fn done(
        id: &str,
        run: &str,
        tool: &str,
        args: Value,
        result: &str,
        is_error: bool,
    ) -> MessageRow {
        MessageRow::new(
            id,
            "c",
            Some(run),
            role::TOOL_CALL,
            "",
            ToolCallMeta {
                tool: tool.into(),
                args,
                status: ToolCallStatus::Done,
                result: Some(result.into()),
                is_error,
            },
        )
    }

    fn planned(tool: &str, args: Value) -> PlannedCall {
        PlannedCall {
            id: "new".into(),
            tool: tool.into(),
            args,
            requires_approval: false,
        }
    }

    fn fail(id: &str, args: Value, text: &str) -> MessageRow {
        done(id, "r", "list_dir", args, text, true)
    }

    #[test]
    fn the_third_identical_consecutive_failure_is_refused() {
        let a = json!({"path": "/nope", "depth": 1});
        let again = planned("list_dir", json!({"depth": 1, "path": "/nope"}));
        let one = vec![fail("t1", a.clone(), "no such directory\nmore")];
        assert!(repeated_failure(&one, "r", &again).is_none());
        let two = vec![
            fail("t1", a.clone(), "no such directory\nmore"),
            fail("t2", a, "no such directory\nmore"),
        ];
        assert_eq!(
            repeated_failure(&two, "r", &again).as_deref(),
            Some("This exact call already failed in this run: no such directory. Change the input or try another approach.")
        );
    }

    #[test]
    fn a_success_in_between_allows_the_retry() {
        let a = json!({"path": "x"});
        let rows = vec![
            fail("t1", a.clone(), "missing"),
            fail("t2", a.clone(), "missing"),
            done(
                "t3",
                "r",
                "write_file",
                json!({"path": "x"}),
                "written",
                false,
            ),
        ];
        assert!(repeated_failure(&rows, "r", &planned("list_dir", a)).is_none());
    }

    #[test]
    fn other_inputs_tools_and_runs_are_never_refused() {
        let a = json!({"path": "/nope"});
        let rows = vec![fail("t1", a.clone(), "boom"), fail("t2", a, "boom")];
        let other_input = planned("list_dir", json!({"path": "/yes"}));
        assert!(repeated_failure(&rows, "r", &other_input).is_none());
        let other_tool = planned("shell", json!({"path": "/nope"}));
        assert!(repeated_failure(&rows, "r", &other_tool).is_none());
        let same = planned("list_dir", json!({"path": "/nope"}));
        assert!(repeated_failure(&rows, "other", &same).is_none());
    }

    #[test]
    fn transient_errors_are_never_refused() {
        let a = json!({"q": 1});
        for text in [
            "request timed out",
            "HTTP 429 too many requests",
            "connection reset",
            "503 Service Unavailable",
        ] {
            let rows = vec![
                fail("t1", a.clone(), text),
                fail("t2", a.clone(), text),
                fail("t3", a.clone(), text),
            ];
            assert!(
                repeated_failure(&rows, "r", &planned("list_dir", a.clone())).is_none(),
                "{text}"
            );
        }
    }

    #[test]
    fn a_repeat_that_needs_approval_is_refused_without_asking() {
        // The guard reads only stored results and runs before the approval
        // gate, so a call flagged requires_approval gets the same answer
        let a = json!({"cmd": "make"});
        let rows = vec![
            fail("t1", a.clone(), "exit 2"),
            fail("t2", a.clone(), "exit 2"),
        ];
        let mut call = planned("list_dir", a);
        call.requires_approval = true;
        assert!(repeated_failure(&rows, "r", &call).is_some());
    }
}
