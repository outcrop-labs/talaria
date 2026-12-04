// The api's integration tests, as ONE test binary.
//
// Each file used to be its own crate under api/tests/, and each of those
// binaries statically linked the whole api: 36 links of 560 to 720 MiB each,
// about 20 GiB written by every `cargo test -p talaria-api`, which is what
// pinned dev boxes and the workbench VMs. As modules of one binary the api
// links once. Run one file's tests with a module filter:
//
//     cargo test -p talaria-api --test it runs_run::
//     cargo test -p talaria-api --test it plan_row_live:: -- --ignored
//
// CI's live suite (ci.yml's api job, its live-DB steps) still runs module by
// module, so tests from different files never share the scratch database
// concurrently, exactly as when they were separate binaries.

mod support;

mod absent_path_ids;
mod agent_hire_retry;
mod agent_managers;
mod agent_open_live;
mod agent_reply_notify;
mod app_mcp_sync_live;
mod artifacts_pull_google_live;
mod artifacts_read;
mod attribution;
mod blueprints_live;
mod board_agent_access;
mod board_notify_live;
mod board_sync_live;
mod boards_store;
mod brief_append_live;
mod brief_item_live;
mod brief_verdict_carry_live;
mod browser_toolsets_live;
mod channel_thread_reads;
mod chips_landing_live;
mod code_probe_child;
mod comms_rail_live;
mod conversation_audience_live;
mod conversation_layout_live;
mod conversation_reactions_live;
mod conversation_reads;
mod conversation_schedules_live;
mod decide_hosts_live;
mod decide_metering_live;
mod decide_shadow_live;
mod developer_agent_live;
mod doc_save_base_live;
mod fitness_arming;
mod fitness_transcripts_live;
mod fleet_endpoint_key_live;
mod gateway_hot_caches;
mod github_jwt;
mod github_pem_repair;
mod google_mcp_holds_live;
mod group_dm_live;
mod hermes_channel_live;
mod internal_routes;
mod llm_models;
mod malformed_path_ids;
mod mcp_upkeep_live;
mod me_threads_sent_live;
mod notifications_reads;
mod notify_contract_live;
mod notify_engine_live;
mod notify_hub_live;
mod notify_producers_live;
mod office_export_live;
mod pane_tabs_live;
mod pending_dedupe_live;
mod plan_row_live;
mod plugin_tickets_live;
mod price_rig_live;
mod profile_drawer_live;
mod profile_live;
mod push_live;
mod realtime;
mod realtime_fan;
mod research_dials_live;
mod research_live;
mod run_control_live;
mod runs_checkpoints_live;
mod runs_decide;
mod runs_reclaim;
mod runs_run;
mod runs_store;
mod seal_configs_live;
mod secret_delete_live;
mod secretbox;
mod sender_identity_live;
mod session_overview_live;
mod streamed_at_liveness;
mod subagent_events_live;
mod task_due_live;
mod task_move_live;
mod task_refs_live;
mod task_review_exit_live;
mod teams_move_live;
mod ticket_threads_live;
mod tool_snapshots_live;
mod turn_stop_live;
mod typed_binds;
mod typing_live;
mod unreads;
mod update_live;
mod uploads_live;
mod users_link;
mod work_session_null_checkpoint_live;
mod work_sessions_history_live;
mod work_wait_behind_live;
mod workbench_approval_race_live;
mod workbench_provision_live;
mod workbench_queue;
mod workchains_live;
mod write_load_stamps_live;
mod yaml_stringify;
