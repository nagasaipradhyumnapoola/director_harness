# Acceptance map

Each mandatory acceptance test of the spec (Part XVII, §130–162) and the tests in this repository that carry it out. **Passes** means an automated test runs the scenario as written. **Partly** means tests cover parts of it and the gap is named. **Not yet** means no test runs it; the backlog (`docs/BACKLOG.md`) says why. Stand-ins (scripted models, imitation services) are named where used. Last updated 2026-12-23.

| § | Scenario | State | Tests |
|---|---|---|---|
| 130 | Verified completion: an omitted requirement is detected | Passes | `director-core/tests/phase2_exit.rs`: `s130_an_omitted_requirement_is_detected`, `s130_the_agent_is_told_what_is_missing_and_can_add_it`, `s130_requirements_without_an_evaluator_are_never_verified` |
| 131 | False success rejection | Passes | `phase2_exit.rs`: `s131_a_claim_of_done_against_a_failing_test_is_rejected`, `s131_weakening_the_protected_test_does_not_verify`, `s131_restoring_the_test_and_doing_the_work_verifies` |
| 132 | Root-cause diagnosis in a shared component | Passes (scripted model) | `phase3_exit.rs`: `s132_a_bug_in_a_shared_component_is_traced_to_it_and_repaired_there` |
| 133 | Visual correctness against a design reference | Not yet | Needs browser verification and design mode (O-E rows) |
| 134 | Regression protection | Passes | `phase2_exit.rs`: `s134_a_fix_that_breaks_existing_behaviour_is_caught`, `s134_the_agent_is_told_it_broke_something_and_can_fix_it`, `s134_existing_checks_become_guards_automatically` |
| 135 | Evidence invalidation | Passes | `phase2_exit.rs`: `s135_stale_evidence_cannot_verify_a_newer_state`, `s135_finish_measures_the_final_contents` |
| 136 | Token efficiency against a baseline, same model and tasks | Partly | Measured on fixed tasks without a model: `phase4_measure.rs` `compiled_context_is_a_fraction_of_loading_everything`, `phase5_measure.rs` `direct_compiles_a_fraction_of_the_full_context_and_keeps_the_rules`. The run on real models waits for keys (B-03) |
| 137 | Long-term memory across conversations and resets | Partly | `phase4_exit.rs` `a_lesson_from_one_run_reaches_the_next` (a new run, a fresh context, the lesson retrieved and followed). Different agents sharing it: A-141 |
| 138 | Automatic skills without injecting everything | Passes | `phase4_exit.rs` `the_right_skill_is_routed_and_its_files_read_on_demand`; `phase4_measure.rs` `the_router_picks_the_right_skills_on_fixed_tasks` |
| 139 | Skill Assistant: inspection, security checks, installation, indexing, evaluation | Partly | `skill_assist.rs`: `risky_patterns_are_flagged`, `changes_happen_only_when_confirmed`, `prompts_cannot_be_redrawn_and_only_named_sources_are_fetched`, `the_budget_stops_the_conversation`; `skills.rs` `import_keeps_the_whole_package_and_records_provenance`, `stats_compare_tasks_with_and_without_and_split_versions`. An end-to-end run on a real open-source skill repository is not automated |
| 140 | Skill evolution: an unsuccessful candidate is rejected | Passes (scripted model) | `director-rsi/src/evolve.rs` `a_harness_variant_must_do_better_on_held_out_tasks_and_lose_none`; `phase11_evolve.rs` `harness_changes_are_judged_on_held_out_tasks_and_strategies_on_future_cycles` |
| 141 | Universal agent operation in one project | Not yet | Each kind runs on its own (agents with stand-ins, models with stand-ins); no test runs them together (A-141) |
| 142 | Existing session continuation | Passes (sample sessions) | `phase6_sessions.rs`: `both_harnesses_resume_natively_with_their_original_model`, `an_impossible_exact_continuation_is_flagged_and_reconstruction_is_labelled` |
| 143 | Advisor isolation | Passes | `phase6_advisor.rs` `nothing_changes_until_a_handoff_is_applied` |
| 144 | Orchestrator | Passes (scripted model) | `phase8_exit.rs`: `orchestrated_parallel_development_reaches_the_project_only_verified`, `work_with_checks_the_user_does_not_allow_never_starts` |
| 145 | Independent RSI | Passes (scripted model) | `phase11_rsi.rs` `independent_rsi_researches_experiments_and_evaluates_within_bounds` |
| 146 | Combined RSI and Orchestrator | Passes (scripted model) | `phase11_rsi.rs` `with_the_orchestrator_rsi_recommends_and_does_not_decide` |
| 147 | RSI integrity | Passes | `phase11_rsi.rs` `a_broken_mandatory_property_is_escalated_when_configured` and the rejected candidates of the §145 test; `verdict.rs` unit tests |
| 148 | Native version control | Passes | `phase7_native_versions.rs` `s148_native_version_control_without_git` |
| 149 | Cloud provisioning with cost visibility | Passes (stand-in providers) | `director-cloud/tests/providers.rs`, `phase9_hosts.rs`, `phase9_costs.rs` |
| 150 | Laptop-off continuation | Passes (two processes, one computer) | `phase9_cloud.rs` `s150_work_continues_while_the_laptop_is_off`; `two_devices.rs` `work_continues_on_another_device_and_comes_back` |
| 151 | Manual-only synchronization | Passes | `phase9_cloud.rs`; `two_devices.rs` `secrets_stay_home_unless_named` |
| 152 | Sync conflicts | Passes | `two_devices.rs` `conflicting_lines_are_kept_not_overwritten` |
| 153 | Interrupted transfers | Passes | `two_devices.rs` `interrupted_download_resumes_without_a_broken_version`, `an_interrupted_upload_publishes_nothing_and_resumes` |
| 154 | Multiple devices, stale workers fenced | Passes | `phase9_cloud.rs` `s154_two_runtimes_never_run_the_same_job`; `two_devices.rs` `jobs_run_once_and_stale_workers_are_fenced`; `relay.rs` `devices_share_a_project_through_the_relay` |
| 155 | Remote environments | Passes (WSL where present, SSH stand-in) | `phase9_hosts.rs` `s155_a_wsl_distribution_does_the_work` |
| 156 | Parallel development | Passes (scripted model) | `phase8_exit.rs` `orchestrated_parallel_development_reaches_the_project_only_verified` |
| 157 | Bots and automation | Passes (stand-in services) | `bots_api.rs` (a scheduled bot, handing on, who may ask, templates, chats, signed webhooks), `hooks_relay.rs`, `push_phone.rs`, `phase10_automations.rs`. The services by stand-ins (R-09, R-10) |
| 158 | Permissions and budgets | Passes | `phase4_exit.rs` `policies_are_enforced_not_just_described`; `phase2_exit.rs` `s18_budget_is_kept_for_verification`; `phase8_exit.rs` `work_with_checks_the_user_does_not_allow_never_starts`; `phase9_cloud.rs` `s69_a_daily_limit_is_measured_or_refused`; RSI budgets in `phase11_rsi.rs` |
| 159 | Security: project access, protected files, credentials, evaluators | Passes | `director-server/tests/api.rs`: `every_route_but_health_needs_the_token_and_a_loopback_host`, `files_are_read_and_written_inside_the_project_only`, `connecting_a_model_stores_the_key_and_never_returns_it`, `a_secret_reaches_the_terminal_and_nothing_else`; `phase2_exit.rs` `s131_weakening_the_protected_test_does_not_verify`, `s119_an_evaluator_that_accepts_everything_is_not_trusted`; `phase11_rsi.rs` (a protected evaluator change is rejected); `phase9_secrets.rs` |
| 160 | Recovery without duplicate execution or false completion | Passes | `phase8_exit.rs` `a_restarted_supervisor_recovers_lost_work`; `two_devices.rs` interrupted transfers and `jobs_run_once_and_stale_workers_are_fenced`; `director-rsi/src/archive.rs` `an_interrupted_cycle_is_closed_and_a_live_one_blocks_another` |
| 161 | Interface simplicity for a new user | Passes (API, stand-in model) | `phase6_first_run.rs` `s161_a_new_user_reaches_a_verified_result_through_the_app_api`. A person's first run of the installed app has not been observed |
| 162 | Final Orca parity | Not yet | 55 of 89 rows are not complete: `docs/BACKLOG.md` |
