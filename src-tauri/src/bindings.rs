use tauri_specta::{collect_commands, collect_events, Builder};

pub fn generate_bindings() -> Builder<tauri::Wry> {
    use crate::desktop;
    use crate::rpc::{
        access, agents, analysis, ask, attachments, audit, aws_auth, bedrock, capability,
        capability_definitions, chat, companion, config, connectors, containers, decisions,
        delegation, delegation_clarification, egress, email, gateway, groups, harness_sessions,
        harnesses, help, identity, images, knowme, live, llm_keys, lock_box, machine, manual_steps,
        marketplace, marketplace_search, mascot, memory, network, notes, own_devices, palette,
        pilots, policies, preferences, problems, queue, reassign, relay, relay_capabilities,
        remote, repo, requests, retro, runs, shared, snapshots, standing_trust, studio, tasks,
        tools, trackers, triggers, work, workflow_builder, workflows, workspace,
    };
    use crate::services::a2a::reassign::TaskReassigned;
    use crate::services::a2a::returns::RequestReturned;
    use crate::services::a2a::{
        DelegationTaskCompleted, DelegationTaskFailed, DelegationTaskStarted,
    };
    use crate::services::ask::{AskCompleted, AskStreamingDelta};
    use crate::services::config::repo_config::RepoLlmConfigStatus;
    use crate::services::connectors::{ConnectorChanged, ConnectorsChanged};
    use crate::services::email::EmailChanged;
    use crate::services::events::*;
    use crate::services::grants::GrantsChanged;
    use crate::services::groups::GroupsChanged;
    use crate::services::knowme::KnowMeChanged;
    use crate::services::live::LiveChange;
    use crate::services::marketplace::events::*;
    use crate::services::orchestrator::compaction::AgentRunCompacted;
    use crate::services::orchestrator::middleware::AgentTurnAborted;
    use crate::services::orchestrator::tool_search::AgentToolsLoaded;
    use crate::services::own_devices::OwnDevicesChanged;
    use crate::services::pilots::{PilotChanged, PilotConsentNeeded};
    use crate::services::relay::{
        MemberKeyChanged, RelayAgentOffline, RelayAgentOnline, RelaySealRefused, RelayStatus,
    };
    use crate::services::repo_service::{RepoRebuildCompleted, RepoRebuildStarted};
    use crate::services::requests::local::RequestUpdated;
    use crate::services::retro::RetroChanged;
    use crate::services::run_plan::RunPlanUpdated;
    use crate::services::studio::{StudioArtifactLoaded, StudioArtifactSaved, StudioEditPreviewed};
    use crate::services::triggers::{
        TriggerError, TriggerFired, TriggerRateLimited, TriggersChanged,
    };
    use crate::services::work::{WorkItemAdded, WorkItemRemoved, WorkItemUpdated};
    use crate::services::workflows::manual_steps::{ManualStepCompleted, PendingManualStep};
    use crate::services::workflows::{
        WorkflowDone, WorkflowFailed, WorkflowStepAwaitingApproval, WorkflowStepDone,
        WorkflowStepStarted, WorkflowsChanged,
    };
    use crate::services::workspace::WorkspaceChanged;

    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            preferences::load_preferences,
            preferences::save_preferences,
            desktop::notifications::send_native_notification,
            desktop::recovery::save_emergency_data,
            desktop::recovery::load_emergency_data,
            desktop::recovery::cleanup_old_recovery_files,
            agents::list_agents,
            agents::list_agent_overviews,
            agents::create_agent,
            agents::start_agent,
            agents::stop_agent,
            agents::get_agent_ports,
            agents::get_agent_pages_url,
            agents::restart_agent,
            agents::delete_agent,
            agents::reset_default_agent,
            agents::default_agent_updates,
            agents::take_default_agent_update,
            agents::keep_default_agent_file,
            repo::repo_rebuild,
            repo::repo_status,
            repo::repo_save_agent,
            repo::repo_save_agent_instructions,
            repo::repo_reset_agent_instructions,
            repo::repo_agent_playbooks,
            repo::repo_save_agent_playbook,
            repo::repo_delete_agent_playbook,
            repo::repo_load_entity,
            repo::repo_git_status,
            repo::repo_git_diff,
            repo::repo_git_commit,
            chat::send_message,
            chat::send_studio_message,
            chat::reply_to_run,
            chat::stop_run,
            chat::ask_people_in_chat,
            chat::answer_browser_question,
            chat::create_chat,
            chat::send_chat_message,
            chat::create_studio_conversation,
            chat::approve_action,
            chat::answer_hand_over,
            chat::stop_child_chat,
            chat::stop_child_chats,
            chat::message_child_chat,
            chat::answer_budget_wait,
            chat::get_budget_settings,
            chat::set_budget_settings,
            chat::list_pending_approvals,
            chat::cancel_turn,
            queue::get_agent_queue,
            queue::get_current_turn,
            queue::cancel_queued_run,
            queue::reprioritize_queued_run,
            desktop::attachments::pick_attachments,
            attachments::discard_attachment,
            snapshots::get_agent_snapshot,
            snapshots::get_dashboard_snapshot,
            snapshots::get_run_detail,
            snapshots::get_run_conversation,
            snapshots::resolve_run_file,
            snapshots::list_run_files,
            snapshots::run_file_page_url,
            snapshots::get_run_plan,
            snapshots::get_run_screenshot,
            desktop::run_files::open_run_file,
            desktop::profiles::list_profiles,
            desktop::profiles::create_profile,
            desktop::profiles::rename_profile,
            desktop::profiles::remove_profile,
            desktop::profiles::open_profile,
            desktop::machine::get_computer_ready,
            snapshots::get_workflows,
            snapshots::get_studio_conversations,
            snapshots::get_conversation,
            snapshots::list_chats,
            llm_keys::set_llm_api_key,
            llm_keys::get_llm_key_status,
            llm_keys::get_default_model,
            llm_keys::effective_model,
            llm_keys::set_default_model,
            llm_keys::set_free_trial,
            llm_keys::get_free_trial_account,
            llm_keys::try_free_trial,
            llm_keys::test_llm_key,
            llm_keys::list_provider_models,
            llm_keys::detect_ollama,
            llm_keys::prepare_claude_sdk,
            egress::get_egress_status,
            egress::set_aws_credentials,
            egress::set_aws_region,
            egress::reset_sandbox,
            egress::get_package_registries,
            egress::set_package_registries,
            egress::test_registry,
            egress::get_host_registries,
            egress::move_host_registry_to_lock_box,
            workflows::get_workflow,
            workflows::create_workflow,
            workflows::run_workflow,
            workflows::list_workflow_templates,
            workflows::create_workflow_from_template,
            workflows::approve_workflow_step,
            triggers::list_triggers,
            triggers::list_next_runs,
            triggers::get_trigger,
            triggers::create_trigger,
            triggers::update_trigger,
            triggers::delete_trigger,
            triggers::set_trigger_enabled,
            triggers::rotate_trigger_secret,
            triggers::test_fire_trigger,
            triggers::list_trigger_fires,
            triggers::get_web_origin,
            triggers::preview_cron,
            triggers::preview_calendar,
            marketplace::list_available_packs,
            marketplace::list_marketplace_packs,
            marketplace::list_available_agents,
            marketplace::get_agent_detail,
            marketplace::get_pack_detail,
            marketplace::install_pack,
            marketplace::inspect_local_pack,
            marketplace::install_local_pack,
            marketplace::install_agent,
            marketplace::list_installed,
            marketplace::uninstall_installed,
            marketplace::fork_installed_agent,
            marketplace::check_for_updates,
            marketplace::apply_update,
            marketplace::get_agent_consent,
            marketplace::grant_agent_consent,
            marketplace::list_registries,
            marketplace::add_registry,
            marketplace::remove_registry,
            marketplace::create_community_registry,
            marketplace::publish_agent,
            pilots::list_pilots,
            pilots::install_pilot,
            pilots::start_pilot,
            pilots::stop_pilot,
            pilots::pilot_status,
            pilots::grant_pilot_capability,
            pilots::revoke_pilot_capability,
            pilots::agent_pilot_permissions,
            pilots::agent_pilot_choices,
            pilots::set_agent_pilot,
            pilots::set_pilot_secret,
            pilots::add_pilot_secret,
            pilots::clear_browser_profile,
            pilots::nandi_browsers,
            pilots::open_nandi_browser,
            containers::list_containers,
            containers::stop_container,
            containers::stop_idle_containers,
            pilots::open_agent_page,
            pilots::sign_out_nandi_browser,
            pilots::set_agent_browser_profile,
            policies::agent_policies,
            policies::list_policies,
            runs::list_all_runs,
            runs::get_run_stats,
            runs::list_live_runs,
            runs::list_delegated_runs,
            runs::retry_run,
            runs::replay_run,
            runs::get_replay_links,
            audit::list_audit_log,
            audit::get_audit_health,
            audit::get_run_trail_health,
            decisions::list_decision_months,
            decisions::list_decisions,
            knowme::get_know_me,
            knowme::know_me_todo,
            knowme::confirm_know_me_proposal,
            retro::list_retro_items,
            retro::act_on_retro_proposal,
            connectors::list_connectors,
            connectors::install_connector,
            connectors::start_connector,
            connectors::stop_connector,
            connectors::connector_status,
            connectors::configure_connector,
            connectors::get_agent_connectors,
            connectors::set_agent_connectors,
            connectors::list_folder_users,
            connectors::set_connector_secret,
            connectors::list_registry_connectors,
            connectors::get_connector_consent,
            connectors::install_registry_connector,
            connectors::remove_connector,
            connectors::scaffold_connector,
            connectors::publish_connector,
            connectors::check_mcp_server,
            connectors::add_mcp_server,
            connectors::find_claude_mcp_servers,
            connectors::claude_mcp_servers_offered,
            connectors::start_mcp_sign_in,
            connectors::poll_mcp_sign_in,
            capability::find_agents_by_capability,
            capability::list_declared_capabilities,
            capability::get_agent_card,
            relay::get_relay_status,
            relay::set_relay_url,
            relay::join_relay,
            relay::get_relay_invite,
            relay::get_public_relay_offer,
            relay::join_public_relay,
            relay::get_public_relay_account,
            relay::list_online_agents,
            relay::test_relay_connection,
            relay::get_relay_instances,
            delegation::list_available_providers,
            delegation::list_request_returns,
            delegation::dismiss_request_return,
            delegation::delegate_task,
            delegation::list_delegation_history,
            delegation::get_agent_delegation,
            delegation::set_agent_delegation,
            delegation::list_automations,
            delegation::add_automation,
            delegation::remove_automation,
            delegation::delegation_grant_offer,
            delegation::always_allow_delegation,
            shared::list_agents_shared_with_me,
            shared::list_agents_shared_by_me,
            shared::list_capability_providers,
            shared::set_provider_pin,
            shared::list_trust_policies,
            shared::set_trust_policy,
            // Run analysis and agent memory
            analysis::analyze_run,
            analysis::summarize_run,
            workflow_builder::get_workflow_graph,
            workflow_builder::save_workflow_yaml,
            marketplace_search::search_marketplace,
            companion::get_companion_snapshot,
            desktop::companion::toggle_companion_window,
            desktop::companion::quit_nandi,
            desktop::companion::place_companion,
            desktop::companion::set_companion_bubble,
            companion::set_companion_start_bison_only,
            companion::save_companion_pinned,
            desktop::companion::set_companion_pinned,
            companion::send_companion_message,
            companion::set_companion_notify,
            companion::set_companion_notify_results,
            desktop::companion::companion_focus_request,
            palette::search_palette,
            palette::execute_palette_action,
            memory::load_agent_memory,
            memory::update_agent_memory,
            memory::delete_agent_memory,
            memory::refresh_agent_memory,
            notes::get_my_notes,
            notes::read_note,
            notes::save_note,
            notes::delete_note,
            notes::list_note_suggestions,
            notes::answer_note_suggestion,
            notes::set_notes_agents_can_write,
            live::list_recent_changes,
            live::refresh_from_disk,
            email::get_email_status,
            email::start_email_sign_in,
            email::set_email_reads,
            email::poll_email_sign_in,
            email::check_email_now,
            email::read_email_again,
            email::set_email_paused,
            email::disconnect_email,
            email::set_email_settings,
            email::set_email_backfill,
            email::estimate_email_backfill,
            workspace::get_workspace_status,
            workspace::check_calendar_now,
            workspace::set_calendar_interval,
            access::list_connector_grants,
            access::grant_connector_access,
            access::revoke_connector_access,
            access::set_grant_mailboxes,
            access::answer_access_request,
            memory::get_agent_memory_enabled,
            memory::set_agent_memory_enabled,
            // Identity and the optional git remote
            identity::get_identity_status,
            identity::get_verified_identity,
            identity::set_display_name,
            identity::set_user_slug,
            identity::set_onboarding_step,
            identity::get_github_sign_in,
            identity::start_github_sign_in,
            identity::poll_github_sign_in,
            identity::sign_out_github,
            identity::get_github_security_status,
            identity::check_github_security,
            remote::get_remote_status,
            remote::configure_remote,
            remote::clear_remote,
            remote::test_remote_connection,
            remote::push_to_remote,
            remote::pull_from_remote,
            remote::list_remote_branches,
            // Task lifecycle
            tasks::get_task,
            tasks::list_tasks,
            tasks::cancel_task,
            tasks::query_task_status,
            tasks::get_task_events,
            tasks::get_task_messages,
            tasks::get_eta_estimate,
            requests::get_request,
            requests::request_for_run,
            requests::retry_task,
            requests::start_request,
            requests::get_nandi_digest,
            requests::mark_nandi_digest_seen,
            requests::approve_queued_work,
            requests::dismiss_queued_work,
            requests::get_intake_thread,
            requests::send_intake_message,
            requests::open_inbox_thread,
            requests::send_inbox_message,
            requests::get_auto_approve_rules,
            requests::set_auto_approve_rules,
            requests::complete_request_step,
            requests::cancel_request,
            requests::rerun_request,
            requests::draft_workflow_from_request,
            // Mascot (the Nandi rename)
            mascot::mascot_get,
            mascot::mascot_set,
            mascot::mascot_phrase,
            // Clarification
            delegation_clarification::respond_to_clarification,
            delegation_clarification::escalate_clarification,
            delegation_clarification::get_pending_clarifications,
            // Gateway
            gateway::get_gateway_status,
            gateway::list_gateway_holds,
            gateway::decide_gateway_hold,
            gateway::list_gateway_assignments,
            gateway::close_gateway_assignment,
            gateway::list_todos,
            gateway::add_todo,
            gateway::reopen_todo,
            gateway::hand_todo_to_agent,
            gateway::make_gateway_reachable,
            gateway::get_gateway_config,
            gateway::set_gateway_config,
            gateway::list_gateway_callers,
            gateway::set_caller_policy,
            gateway::remove_caller_policy,
            gateway::get_gateway_usage,
            gateway::get_gateway_manifest,
            gateway::set_gateway_manifest,
            gateway::gateway_chat,
            delegation_clarification::get_clarification_policy,
            delegation_clarification::set_clarification_policy,
            // Network, rosters, trust
            network::get_network_snapshot,
            network::refresh_network,
            network::get_member_by_instance,
            network::accept_peer_key,
            groups::list_groups,
            groups::get_group,
            groups::create_group,
            groups::update_group,
            groups::set_group_policy,
            groups::invite_to_group,
            groups::revoke_group_invite,
            groups::join_group,
            groups::leave_group,
            groups::remove_group_member,
            groups::set_group_role,
            groups::get_group_access,
            groups::set_group_access,
            lock_box::get_lock_box,
            lock_box::add_lock_box_entry,
            lock_box::update_lock_box_entry,
            desktop::lock_box::reveal_lock_box_entry,
            lock_box::delete_lock_box_entry,
            lock_box::unlock_lock_box_key,
            lock_box::lock_lock_box_key,
            lock_box::start_lock_box_setup,
            lock_box::finish_lock_box_setup,
            lock_box::unlock_lock_box,
            lock_box::lock_lock_box,
            lock_box::recover_lock_box,
            lock_box::reset_lock_box,
            lock_box::set_lock_box_unlock_minutes,
            lock_box::preview_password_import,
            lock_box::import_passwords,
            lock_box::delete_imported_password_file,
            lock_box::allow_lock_box_sign_in,
            lock_box::remove_lock_box_sign_in,
            standing_trust::get_standing_trust,
            trackers::allow_blocked_tracker,
            trackers::remove_tracker_grant,
            own_devices::list_own_devices,
            own_devices::start_device_pairing,
            own_devices::confirm_own_device,
            own_devices::revoke_own_device,
            own_devices::revoke_all_own_devices,
            own_devices::unlock_own_device,
            own_devices::set_own_device_ask_level,
            own_devices::set_own_device_trust,
            own_devices::own_device_trust_offer,
            network::set_trust_relationship,
            network::get_relay_trust,
            network::set_relay_trust,
            network::check_local_port,
            network::block_agent_from_member,
            network::unblock_agent_from_member,
            network::pause_delegations_from_member,
            network::list_trust_requests,
            network::respond_trust_request,
            capability_definitions::list_capabilities,
            capability_definitions::get_capability,
            capability_definitions::save_capability,
            capability_definitions::delete_capability,
            capability_definitions::transfer_capability_ownership,
            capability_definitions::list_providers_for_capability,
            capability_definitions::get_capability_evidence,
            capability_definitions::get_capability_provider_breakdown,
            capability_definitions::list_capability_ambiguities,
            capability_definitions::promote_ambiguity_to_schema,
            tools::list_tools,
            tools::get_tool,
            tools::set_tool_enabled,
            tools::get_tool_usage_stats,
            relay_capabilities::query_capability_presence,
            harnesses::list_harnesses,
            images::get_image_status,
            images::build_image,
            images::pull_image,
            images::get_tools_status,
            images::install_tools,
            images::list_local_images,
            images::check_agent_image,
            machine::check_machine,
            problems::list_problems,
            problems::dismiss_problem,
            problems::retry_problem,
            help::help_topics,
            help::help_answer,
            machine::start_docker,
            machine::computer_ready_status,
            machine::machine_settings,
            machine::set_start_docker_on_open,
            harnesses::detect_harnesses,
            harnesses::get_harness_health,
            harnesses::test_harness,
            harnesses::install_harness,
            harnesses::set_harness_default,
            harnesses::clear_harness_default,
            harnesses::get_harness_default,
            harness_sessions::list_harness_sessions,
            harness_sessions::get_harness_session,
            harness_sessions::get_harness_events,
            harness_sessions::kill_harness_session,
            aws_auth::detect_aws_cli,
            aws_auth::list_aws_profiles,
            aws_auth::get_aws_profile,
            aws_auth::start_aws_sso_login,
            aws_auth::poll_aws_sso_login,
            aws_auth::save_aws_key_profile,
            aws_auth::start_aws_sso_setup,
            aws_auth::poll_aws_sso_setup,
            aws_auth::finish_aws_sso_setup,
            aws_auth::cancel_aws_sso_setup,
            aws_auth::check_aws_credentials,
            aws_auth::get_aws_bedrock_api_key_status,
            desktop::aws_login_helper::get_aws_login_helper,
            desktop::aws_login_helper::save_aws_login_helper,
            desktop::aws_login_helper::renew_aws_login_helper,
            bedrock::list_bedrock_models,
            bedrock::refresh_bedrock_models,
            bedrock::start_litellm_gateway,
            bedrock::stop_litellm_gateway,
            bedrock::get_litellm_gateway_status,
            ask::ask,
            ask::ask_streaming,
            ask::list_ask_history,
            studio::set_studio_open_artifact,
            studio::preview_save,
            studio::load_artifact,
            studio::save_artifact,
            studio::preview_edit,
            studio::list_push_targets,
            studio::validate_artifact,
            work::list_work,
            work::get_work_item,
            work::pause_work,
            work::resume_work,
            work::cancel_work,
            work::rate_work,
            work::dismiss_work,
            work::list_dismissed_work,
            reassign::reassign_task,
            reassign::list_reassign_candidates,
            manual_steps::complete_manual_step,
            manual_steps::list_pending_manual_steps,
            config::get_repo_llm_config,
            config::reload_repo_llm_config,
        ])
        .events(collect_events![
            AgentRunUpdated,
            AgentMessageAdded,
            AgentToken,
            AgentToolCall,
            AgentToolResult,
            AgentApprovalRequest,
            AgentApprovalResolved,
            AgentTurnDone,
            AgentsChanged,
            AgentWarning,
            AgentQueueChanged,
            DashboardAttention,
            DashboardActivity,
            WorkflowStepStarted,
            WorkflowStepAwaitingApproval,
            WorkflowStepDone,
            WorkflowDone,
            WorkflowFailed,
            WorkflowsChanged,
            TriggerFired,
            TriggerRateLimited,
            TriggerError,
            TriggersChanged,
            RepoValidationFailed,
            RepoFileChanged,
            RepoRebuildStarted,
            RepoRebuildCompleted,
            MarketplaceInstalled,
            MarketplaceUninstalled,
            MarketplaceForked,
            MarketplaceUpdateAvailable,
            MarketplaceUpdateApplied,
            MarketplaceError,
            MarketplaceProgress,
            PilotChanged,
            PilotConsentNeeded,
            ConnectorChanged,
            ConnectorsChanged,
            EmailChanged,
            GrantsChanged,
            WorkspaceChanged,
            RelayStatus,
            RelayAgentOnline,
            RelayAgentOffline,
            RelaySealRefused,
            MemberKeyChanged,
            GroupsChanged,
            OwnDevicesChanged,
            KnowMeChanged,
            RetroChanged,
            DelegationTaskStarted,
            DelegationTaskCompleted,
            DelegationTaskFailed,
            RequestReturned,
            AgentTurnAborted,
            AgentRunCompacted,
            AgentToolsLoaded,
            AskStreamingDelta,
            AskCompleted,
            StudioArtifactLoaded,
            StudioArtifactSaved,
            StudioEditPreviewed,
            WorkItemUpdated,
            WorkItemAdded,
            WorkItemRemoved,
            TaskReassigned,
            PendingManualStep,
            ManualStepCompleted,
            RepoLlmConfigStatus,
            // Task 14
            RequestUpdated,
            // Live UI
            LiveChange,
            // Run plans
            RunPlanUpdated,
        ])
        // The default agent's ID (`services::builtin_agents`), so the app
        // never spells it
        .constant(
            "DEFAULT_AGENT",
            crate::services::builtin_agents::DEFAULT_AGENT,
        )
        // The code a person-to-person command's error starts with when no
        // relay is connected (`services::relay::unavailable`)
        .constant(
            "RELAY_UNAVAILABLE",
            crate::services::relay::RELAY_UNAVAILABLE,
        )
        // The code a person-to-person command's error starts with when the
        // connected relay is too old for it (`services::relay::features`)
        .constant(
            "RELAY_NEEDS_UPDATE",
            crate::services::relay::RELAY_NEEDS_UPDATE,
        )
        // The code a refusal starts with when a groups relay keeps you
        // from someone you share no group with
        .constant("NO_SHARED_GROUP", nandi_protocol::NO_SHARED_GROUP)
        // The code a refusal starts with past a public relay's messages a
        // day: `daily_limit@<reset ms>: ...` (`services::relay::limits`)
        .constant("DAILY_LIMIT", crate::services::relay::limits::DAILY_LIMIT)
        // The codes a request's refusal starts with when a group both
        // people are in refuses it at the relay: past the group's daily
        // limit (`group_daily_limit@<reset ms>: ...`), while the first
        // request waits for approval, or for a capability the group
        // doesn't allow (`services::relay::client::told`)
        .constant("GROUP_DAILY_LIMIT", nandi_protocol::GROUP_DAILY_LIMIT)
        .constant(
            "GROUP_CAPABILITY_NOT_ALLOWED",
            nandi_protocol::GROUP_CAPABILITY_NOT_ALLOWED,
        )
        .constant(
            "NEEDS_FIRST_TIME_APPROVAL",
            nandi_protocol::NEEDS_FIRST_TIME_APPROVAL,
        )
        // The code a send's error starts with when the member's key changed
        // and the user hasn't accepted it (`services::network::peer_keys`)
        .constant(
            "PEER_KEY_CHANGED",
            crate::services::network::peer_keys::PEER_KEY_CHANGED,
        )
        // The codes of the sealing refusals (`services::relay::sealing`):
        // a member with no keys, something that didn't open, content over
        // the envelope cap
        .constant(
            "PEER_KEY_MISSING",
            crate::services::relay::sealing::PEER_KEY_MISSING,
        )
        .constant(
            "SEAL_REFUSED",
            crate::services::relay::sealing::SEAL_REFUSED,
        )
        .constant(
            "ENVELOPE_TOO_LARGE",
            crate::services::relay::sealing::ENVELOPE_TOO_LARGE,
        )
}

/// The generated commands call `invoke` from `src/lib/client/invoke.ts`
/// instead of Tauri's: IPC on desktop, `POST /api/rpc/{name}` in a browser.
const TAURI_INVOKE_IMPORT: &str = "\tinvoke as TAURI_INVOKE,\n";
const CLIENT_INVOKE_IMPORT: &str = "import { invoke as TAURI_INVOKE } from \"./client/invoke\";\n";

/// The lines around the generated constants (`export const NAME = …;`)
#[cfg(debug_assertions)]
const CONSTANTS_START: &str = "/** user-defined constants **/\n\n";
#[cfg(debug_assertions)]
const CONSTANTS_END: &str = "\n\n/** user-defined types **/";

/// `bindings` with its constants sorted by name. tauri-specta keeps the
/// constants in a `HashMap`, so each export would list them in a new order
/// and `bindings.ts` would churn.
#[cfg(debug_assertions)]
fn sort_constants(bindings: &str) -> String {
    let Some(start) = bindings
        .find(CONSTANTS_START)
        .map(|at| at + CONSTANTS_START.len())
    else {
        return bindings.to_string();
    };
    let Some(length) = bindings[start..].find(CONSTANTS_END) else {
        return bindings.to_string();
    };
    let end = start + length;
    // One constant per line, each `export const NAME = …`: sorting the
    // lines sorts the names
    let mut constants: Vec<&str> = bindings[start..end].lines().collect();
    constants.sort_unstable();
    format!(
        "{}{}{}",
        &bindings[..start],
        constants.join("\n"),
        &bindings[end..]
    )
}

/// Export TypeScript bindings to the frontend.
/// Run with: cargo test export_bindings -- --ignored
#[cfg(debug_assertions)]
pub fn export_ts_bindings() {
    let header = format!(
        "// @ts-nocheck\n// Auto-generated by tauri-specta. DO NOT EDIT.\n\n{CLIENT_INVOKE_IMPORT}"
    );
    let bindings = generate_bindings()
        .export_str(specta_typescript::Typescript::default().header(header))
        .expect("Failed to export TypeScript bindings");
    assert!(
        bindings.contains(TAURI_INVOKE_IMPORT),
        "tauri-specta changed its invoke import; update bindings.rs"
    );
    std::fs::write(
        "../src/lib/bindings.ts",
        sort_constants(&bindings.replacen(TAURI_INVOKE_IMPORT, "", 1)),
    )
    .expect("Failed to write TypeScript bindings");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generate TypeScript bindings file.
    /// This test is ignored by default so it doesn't run in CI.
    /// Run manually with: cargo test export_bindings -- --ignored
    #[test]
    #[ignore]
    #[cfg(debug_assertions)]
    fn export_bindings() {
        export_ts_bindings();
        println!("✓ TypeScript bindings exported to ../src/lib/bindings.ts");
    }

    #[test]
    #[cfg(debug_assertions)]
    fn constants_are_sorted_by_name_and_nothing_else_moves() {
        let generated = "commands\n\n/** user-defined constants **/\n\n\
            export const SEAL_REFUSED = \"seal_refused\" as const;\n\
            export const PEER_KEY_MISSING = \"peer_key_missing\" as const;\n\
            export const PEER_KEY = \"peer_key\" as const;\n\
            export const RELAY_UNAVAILABLE = \"relay_unavailable\" as const;\n\n\
            /** user-defined types **/\n\nexport type Z = 1;\nexport type A = 2;\n";
        let sorted = "commands\n\n/** user-defined constants **/\n\n\
            export const PEER_KEY = \"peer_key\" as const;\n\
            export const PEER_KEY_MISSING = \"peer_key_missing\" as const;\n\
            export const RELAY_UNAVAILABLE = \"relay_unavailable\" as const;\n\
            export const SEAL_REFUSED = \"seal_refused\" as const;\n\n\
            /** user-defined types **/\n\nexport type Z = 1;\nexport type A = 2;\n";
        assert_eq!(sort_constants(generated), sorted);
        assert_eq!(sort_constants(sorted), sorted);
        // No constants section: unchanged
        assert_eq!(
            sort_constants("export type A = 1;\n"),
            "export type A = 1;\n"
        );
    }
}
