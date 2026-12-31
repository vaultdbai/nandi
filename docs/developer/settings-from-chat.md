# Settings From the Chat

Nandi reads the person's settings and, with a card they approve, changes a few of them, so "make it dark" needs no trip to Settings. It serves **trust** (the person approves, the card is Nandi's own words) and **state** (a change is a commit of `settings.yaml`).

Code: `src-tauri/src/services/settings_chat/` (`mod.rs`, `read.rs`, `change.rs`).

## The Tools

- `settings_read {section?}`: the values and a link `nandi://settings/<section>` for `appearance`, `models`, `budget` and `packages`. Never a key or a secret reference: a provider shows only `hasKey`.
- `settings_change {section, changes, reason}`: for `appearance` (`theme`, `palette`, `language`), `models` (`defaultModel`) and `budget` (`runTokens`, `treeTokens`). Always an approval card.

The budget lives on the Models page, so its link opens `models`.

## The Flow

```text
settings_change {section, changes, reason}
  ─▶ check (call_gate proposal_refusal): change::plan validates the values
       with the domain's Settings, and a model with the managed policies
       (Effective::allows_model); the model reads why it was refused
  ─▶ gate (executor): requires_approval = true; before and after are
       Nandi's own, whatever the model sent
  approve ─▶ apply (tool_calls): refused with "changed since you asked" if
             the settings no longer equal `before`, else the same service
             the Settings rpc calls
  deny    ─▶ nothing changes
```

The services `apply` calls:

- appearance: `preferences::save_preferences`
- models: `llm_keys::set_default_model`
- budget: `orchestrator::budget::save_settings`

Validation lives in one place (`domain::Settings` and these services). `plan` runs the change on a copy of `Settings`, so the domain's own checks decide.

## Where It Is Offered

Only to Nandi (the built-in agent), only when its `agent.md` lists the tool in `allowed-tools`, and only in the person's own desktop chat (`pilots::request::offered_in`): not a phone, a trigger, a check or Studio. `own_devices::controls` lists `settings_change` in `never_from_a_phone` and `settings_read` in `only_reads`.

No auto-approve path can match it. Auto-approve rules (`intake::rules`) match mail, not tool calls. A phone's trust (`TrustKind`) is a fixed list that does not include it. `always_allow` covers only `delegate_to_agent`. Tests in `own_devices/controls.rs` and `a2a/grants.rs` keep it so.

## Audit

No new audit code. The approval row keeps the card's arguments (`before`, `after`, `reason`), the decision is in the run trail (`approval_decided`) and `settings.yaml`'s commit is the change record.

## On the Screen

- The card: `SettingsChangeDiff.tsx` shows each field before and after, from `settings-change-model.ts`. It is mounted in `ApprovalRequestCard.tsx`.
- The link: `MarkdownContent.tsx` opens `nandi://settings/<section>` through `settingsLinkSection` (`lib/settings-nav.ts`). Only known sections open. The companion opens it in the main window.
- Live: a save emits `repo://settings-updated`. `agent-sync.ts` refreshes the preferences, the default model and the budget, and `ThemeProvider` follows the saved theme and palette.

## Adding a Section

Add its fields to `change::Section`, give `normalize` its checks, call its existing service in `try_apply`, add a card summary in `approval-model.ts` and `locales/*.json`, and test: read never shows a secret, the gate overwrites a model-sent `before`, a stale `before` is refused.
