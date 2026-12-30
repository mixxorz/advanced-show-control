# Backend Architecture

## Purpose and Scope

Advanced Show Control is a native Rust fader-fade overlay for LV1, built with GPUI Kit. LV1 remains authoritative for scene creation, scene recall, and normal console state. ASC owns fade metadata and moves only configured fader and pan-family controls. Because it controls live faders, ownership, generation guards, lockout, and exact-scene validation are safety boundaries.

The production crate is `app/`. Domain actors and services live under `app/src/`; the GPUI Kit host and views live under `app/src/native_ui/`. The separate, non-publishable `dev-tools/` crate contains the hardware-smoke and LV1 probe CLIs. The application has no JavaScript frontend or Tauri host.

The owner state machines and their audit coverage are documented in [Explicit state machines](state-machines.md). States own their phase-specific payloads; persisted files and public projection schemas stay unchanged.

## Runtime Ownership

| Component   | Lifetime and responsibility                                                                                                                     |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `lv1`       | Generation-scoped actor. Owns TCP transport/reconnect, OSC, and the LV1 live-state mirror.                                                      |
| `fade`      | Generation-scoped actor. Owns fade timing, interpolation, readiness, override, safety cancellation, overlap, and writes.                       |
| `scenes`    | One app-lifetime actor/document. Owns configs, selection, clipboard, scene-library reconciliation, capture/link/edit, recall policy, and queue. |
| `cue_lists` | Synchronous domain component inside the Scenes actor. Holds cue documents, active/cued entries, and the runtime current-cue identity; has no task, peers, or event subscription. |
| `show`      | App-lifetime actor. Owns show-file metadata/dirty state, lockout, discovery/connected-LV1 metadata, and persistence orchestration.              |
| `settings`  | App-lifetime actor. Owns app settings and private remembered LV1 identity in app-config `settings.json`.                                        |
| `updates`   | App-lifetime owner. Checks and downloads Velopack releases, owns available/downloaded intent, and supplies deferred installation plans.           |
| `lifecycle` | Owns connection-generation transitions and generation-scoped peer installation/removal.                                                         |
| `projector` | App-lifetime `AppViewState` cache and sole publisher to the native projection sink.                                                            |
| `runtime`   | Owns `AppEventBus`, lifecycle facts, generation guards, and UI-safe command errors.                                                             |
| `native_ui` | Owns the GPUI host, views, in-app session menu, macOS application menu, dialogs, Tokio bridge, and thin command dispatch.                       |

## Commands and Facts

In-app session-menu actions, the retained native macOS application-menu actions, and other visible GPUI controls use the same host-neutral command dispatch. Windows does not install a native application menu. Dialog behavior, mailbox dispatch, and error mapping remain adapter concerns under `native_ui/`.

`AppRoot` owns one presentation-only pending destructive session action. New, New from Template, Open, Close, Quit and update restart first query Show's authoritative dirty/path state through the existing serial command lane. A dirty session offers Save, Don’t Save and Cancel; successful Save is followed by a clean-state check. The same pending state spans prompts, file pickers and asynchronous completion, blocking new native document edits, SAFE changes and GO until completion or cancellation. Command/query IDs correlate replies; picker cancellation/errors, query/save failures and modal interference end the pending action without a destructive continuation. The platform close hook vetoes immediate close and exits through this workflow.

Recalling a scene and immediately starting New/Open, or toggling SAFE while a dialog is open, are explicitly unsupported workflows. There is no persisted-edit submission epoch, global persisted-session revision/admission lock, retry loop or duplicate guarded file command to support those overlaps. This UI boundary is not a global transaction over arbitrary direct API or external-console activity. Normal LV1 reconciliation/control remains active; actual runtime-generation checks and the timeout-safe atomic scene/cue replacement ticket remain separate responsibilities.

Actors receive explicit mailbox command enums. Show, Scenes, Cue Lists, Settings, and Fade handles are typed Tokio senders, not forwarding wrapper objects. The app-lifetime Scenes handle is always available from lifecycle; only its connection-dependent operations can be unavailable. Shared adapter helpers own request/reply plumbing while call sites still construct explicit command variants. A caller attaches a `oneshot` reply only when it needs a result. Business logic and validation belong to the owning actor, not a handle or native UI adapter.

`AppEventBus` broadcasts ephemeral facts, never requests. Alongside the broadcast channel it retains the latest full Show, Scenes, Cue Lists, and Settings projections in one watch snapshot. Publishing replaces the corresponding projection before broadcasting; unchanged projections do not notify watch subscribers. This is in-memory state, not event replay or durable storage. Its fact families are:

```text
Runtime(ActiveGenerationChanged)
Lv1 { generation, event }
Fade { generation, event }
Scenes { generation, event }
CueLists(state)
SessionReplaced { generation, scenes, cue_lists }
Show(state)
Settings(event)
Updates(state)
```

LV1 and Fade facts are generation-bound and consumers ignore stale generations. Scenes facts carry a generation for runtime context, but their document is app-lifetime; projector and Show do not discard valid document facts solely because of that tag. Cue Lists, Show, Settings, and Updates facts are app-lifetime. The production event bus retains 4,096 facts so normal LV1 parameter bursts do not immediately overrun a temporarily occupied subscriber.

`Lv1Event::PingReceived { sequence }` is an operational keepalive fact: it drives post-recall Fade readiness and is not presented UI state. `SceneObservation { sequence, scene }` is a connection-local sequence. It identifies an observation occurring _after_ an ASC recall dispatch; it is not a durable scene ID or general ordering guarantee. Fade continues processing relevant LV1 and generation facts while a fresh LV1 snapshot request is pending, so snapshot latency does not suspend readiness, manual override, or disconnect handling.

## Lifecycle, Connections, and Peers

`AppLifecycle` advances `RuntimeGeneration` for every explicit connect, disconnect, and teardown transaction. Its installed runtime is one optional `InstalledRuntime` containing a generation and both LV1/Fade endpoints; partial endpoint pairs cannot be installed. The same complete value travels with setup/finalization, which cannot independently retag its generation. Installation does not imply transport connectivity or scene readiness.

A connect transaction:

1. advances and publishes the active generation;
2. constructs LV1 and Fade for that generation and installs their handles only if still current;
3. starts LV1/Fade, waits up to ten seconds for the generation's `Connected` fact when the first responsive snapshot is still `Connecting`, confirms connectivity with a fresh snapshot, and updates connected-LV1 metadata;
4. installs Scenes' accepted generation peers; then
5. sends `ScenesCommand::RuntimePeersReady` with the initial snapshot's optional authoritative scene list.

`Scenes` is created once at app startup with an event subscription and `ShowLockoutReader`. The lockout reader is a latest-value dependency, avoiding a reverse Show mailbox dependency. Scene recall reads the event bus's retained Settings projection synchronously at settled-observation and lag-recovery boundaries, so it has no Settings mailbox dependency or Settings-unavailability failure mode.

Direct peers are intentional:

- `FadeEngine` binds its LV1 handle and generation authority once at construction in an `Lv1Connection`. The client fences mailbox admission after capacity waits and rechecks replies before returning them. It never retargets itself; there is no optional peer slot, installation step, or peer mutex.
- `Scenes` receives the active generation's LV1 and Fade endpoints after lifecycle acceptance. Its existing peer installer binds LV1 to an `Lv1Connection`; connection-specific operations derive their generation from that client.
- `Show` holds the app-lifetime document-owner endpoint and a current `Lv1Connection` bound by its existing peer installer; it has no Cue Lists peer. Snapshot reads retain separate send/reply timeouts and revalidate generation after either wait.
- Scenes and Cue Lists have separate bounded command endpoints, processed by the same app-lifetime owner. Neither sends mailbox requests to the other.

`Lv1Connection::request_checked` combines fenced admission and reply freshness. Scenes supplies its lockout validation to run after mailbox capacity is available, inside the generation fence. Readiness completion remains app-lifetime queue policy and is processed even when peers have been removed; only dispatching the next recall requires a peer.

Connection completion, failure, and disconnect use one `SetLv1ConnectionIfCurrent` command with an optional identity. Show checks its own shared generation authority during the synchronous metadata update; callers cannot supply a different generation guard.

Lifecycle runs multicast discovery on a blocking I/O worker, then sends only the resulting system list to Show. A discovery-only mutex serializes refreshes so older results cannot overwrite newer ones; it is independent of connection transitions and Show's mailbox. Lockout commands and generation changes remain responsive while discovery waits on the network. Startup and native UI discovery share this path. The chooser owns a continuous UDP subscription while visible. The worker joins the LV1 multicast group separately on each active multicast-capable IPv4 interface, including link-local networks, and reconciles memberships between one-second reads. The socket stays bound between reads. Duplicate announcements for the same console use the existing IPv4 ranking across complete endpoints. Each rank expires independently after six seconds without a matching announcement. Closing the chooser stops publication and releases the socket after any in-flight read. Explicit startup and CLI searches retain their bounded collection windows.

After writing registration, the transport stays `Connecting` until a positive handshake and a valid scene list arrive on the same socket, in either order. During this phase it answers pings, mirrors early notifications locally, and rejects control writes. Pings do not extend the ten-second initialization deadline. The UI shows `Connected` once the current generation's runtime peers are also ready.

`Lv1Actor` owns transport reconnect within its assigned generation. A transport failure clears connection-dependent live state, publishes `Disconnected`, and retries after its reconnect delay. Every timed reconnect delay continues servicing mailbox commands with disconnected outcomes, so state reads and acknowledged commands do not wait for the retry timer. The native UI requests explicit connect/disconnect only; it owns neither transport reconnect nor connection generations.

### Remaining actor responsiveness audit

The production actor loops outside Fade, Scenes, Show, and Projector were audited with these outcomes:

- **LV1:** Connected processing selects between socket reads, writer failures, ping timeout, and mailbox commands, while socket writes run in a dedicated serial writer task. TCP connect and registration attempts are time-bounded and continue returning disconnected mailbox outcomes while pending; registration still must complete before `Connected` is published. Every reconnect delay drains commands with the same disconnected outcomes.
- **Settings:** Settings replacements and remembered-identity updates remain serial mailbox transactions, so later commands stay queued until persistence, in-memory commit, reply, and any projection complete. Expensive JSON serialization and `StagedFile::prepare` work (temporary-file creation, writing, and `sync_all`) runs on a blocking worker while the actor awaits it. For remembered identity, only the final atomic rename and in-memory commit run inside the existing generation fence; preparation completes before that narrow boundary. Actor construction loads settings before the task starts, so startup loading cannot starve actor inputs.
- **Lifecycle:** No actor-loop change is warranted because `AppLifecycle` is an orchestration service, not a mailbox or event actor. Its independently callable futures coordinate through narrow transition and discovery locks. Blocking discovery already runs on a blocking worker without holding the transition lock or a domain mailbox, and connection finalization is awaited directly within generation-fenced orchestration; native UI requests remain task-dispatched.

## Scenes Library and Recall

This section summarizes runtime ownership and safety boundaries. [Scene Recall Coordination](scene-recall.md) is the detailed source of truth for recall paths, correlation, Fade readiness, overlapping fades, and the ASC recall interval.

Scenes preserves its document—durable config UUIDs, selection, and settings clipboard—across disconnects and generations. Its LV1-derived runtime library is explicitly:

1. `AwaitingPeers`: no accepted LV1/Fade peers for the active generation.
2. `AwaitingSceneList`: peers exist but no authoritative scene list exists.
3. `Ready`: accepted peers and the active generation's scene list exist.

Reconnect clears the runtime library and recall tracking but not the document, selection, or clipboard. Recall, capture/store-from-current-LV1, and link-to-current-LV1-scene require `Ready`; document-only edits remain available. The LV1 snapshot represents scene-list readiness explicitly: `None` means the current transport session has not supplied the list, while `Some(Vec::new())` is an authoritative empty library. Peer handoff and lag recovery leave Scenes in `AwaitingSceneList` for `None` and reconcile only from `Some` or a same-generation `SceneListChanged` fact.

When reconciling an existing session against an authoritative LV1 list, Scenes first matches scene identities conservatively. It then removes only unlinked defaults without a saved duration, channel data, scope, cue in any list, or Vocals lead. Live reconciliation reads the co-owned cue lists directly. Open and New from Template use the imported references and revalidate the list before committing. The normal dirty-state and save paths handle cleanup. Disconnect and unavailable lists leave the document intact.

Scenes owns an eight-request FIFO for ASC-originated explicit recalls through its private `RecallCoordinator`; this is a deep synchronous module inside the sole app-lifetime Scenes actor, not another actor. The coordinator owns FIFO and in-flight phases, pending observations, late-canceled suppression, the Fade readiness receiver, and configured post-readiness interval state. Each caller reply remains held until that request actually dispatches, rather than merely entering the FIFO.

Store-from-current-LV1 uses the Scenes actor's single pending snapshot slot. The actor keeps consuming AppEventBus facts, lockout changes, and recall deadlines while that fresh LV1 state request is outstanding; scene and cue command mailboxes remain serialized until it completes. Disconnect or generation change drops the request and rejects the store before a late reply can mutate the document. Lag recovery synchronously fails closed, refreshes policy from retained Settings, and polls an optional fresh LV1 snapshot as an actor-owned pending operation. Generation change, disconnect, or a newer lag cancels stale recovery; a scene-list revision fence prevents completion from overwriting newer facts.

Explicit admission, FIFO dispatch, settled-observation snapshot acquisition, and Fade handoff share one typed actor-owned pending recall transaction. Each phase carries its coordinator token and generation through the same cancellation boundary and select branch. The actor remains responsive to runtime facts, LV1 facts, Settings facts, lockout, and recall deadlines while an external wait is pending. Synchronous observation prechecks use the latest retained Settings projection before starting the exact fresh-snapshot phase. Fade mailbox reservation, generation-fenced publication and send, acknowledgement, and queued readiness-receiver transfer form the final phase. Dropping the transaction cancels its external wait before stale completion can dispatch LV1, publish, admit Fade work, or report current success.

After an LV1 recall dispatch, the coordinator first awaits an exact matching scene observation with a later `SceneObservation.sequence`, then Fade admission/readiness, and finally the configured post-readiness interval. One fixed five-second safety deadline spans only observation and two-ping readiness. The interval starts only after successful readiness and never gives Fade additional readiness time. A zero interval makes the next FIFO item immediately dispatchable. A nonzero interval remains active even with an empty FIFO, so a request arriving during it waits until the exact boundary before its LV1 dispatch.

The in-flight recall owns its Fade readiness receiver directly. The Scenes event loop polls readiness and interval deadlines alongside commands, lockout, and LV1 facts; canceling the coordinator drops the receiver and cooldown. No detached completion-forwarding task or intermediate completion queue survives cancellation. Timeout, disconnect, lockout, generation or session replacement, and unsafe recovery cancel queued intent and cooldown. Skipped and blocked observations share the same readiness handoff while retaining distinct diagnostic outcomes. The eight most recent canceled exact recall identities suppress matching late observations for up to five seconds; capacity pressure discards the oldest identity and never suppresses unrelated observations.

A recall is validated with fresh LV1 state, generation, lockout, exact scene index/name, linked config, live topology, scopes, and stored targets before Fade is admitted. A genuinely blocked, skipped, or disabled pre-admission recall does not alter an active fade. Once a recall is validated and admitted—including no-target, disabled-scope, or zero-duration cases—it enters the readiness protocol; a readiness timeout removes paused fades and cancels queued recall intent.

Each Fade engine belongs to exactly one connection generation. Commands and targets carry no independent generation, so a tick produces one checked write batch rather than grouping targets by generation. The actor owns at most one pending write proposal while LV1 mailbox capacity is unavailable; it continues processing feedback, pings, disconnects, generation changes, and readiness deadlines, and commits expected values or completion only after admission. Feedback-canceled targets are filtered from the proposal before admission. Rejected writes cancel all its targets without reporting successful completion. Successful start/completion publication is also generation-fenced after awaited requests or writes.

A repeated exact-scene recall is identified by the exact LV1 index/name retained with active targets. With same-scene finishing enabled, matching active targets finish after readiness. With it disabled, matching targets restart from their current interpolated or live values for the configured full duration. Both modes use the same generation-wide two-ping readiness barrier.

Fade feedback remains active during readiness. A manual fader override beyond the fader-law position threshold cancels that fader target; pan requires confirmed consecutive deviations, while balance and width feedback do not cancel targets. A final manual cancellation produces a terminal fade completion. Disconnect, generation change, actor shutdown, write failure, and readiness timeout cancel affected active or paused work automatically.

## Show, Cue Lists, and Persistence

`Show` does not own scene configs, selection, clipboard, or cue-list documents. It owns show-file path/name, dirty state, save timestamp, lockout, discovery, and connected-LV1 metadata. Scenes distinguishes persisted edits from projection-only updates; every Cue Lists change is a persisted edit. Show subscribes during construction, so edits cannot fall into a gap before its task starts. It observes these app-lifetime facts without generation filtering, marks dirty, and publishes its full projection without redundant reason tags. While one new, save, or load operation is pending, Show continues consuming facts, generation-fenced connection-metadata commands, and read-only state/path commands so lifecycle connection transitions are not blocked by persistence. Before replying to the narrow session-state query, Show non-blockingly consumes the event-bus facts that were already queued, so already-published persisted edits are reflected in its dirty result without delaying later lifecycle work. At the first other command, Show holds that single command and stops polling the mailbox until the operation completes; later safe commands cannot bypass the conflicting command. Persisted edits observed during the operation remain dirty after completion. On Show event-bus lag it conservatively marks the file dirty.

The Scenes document also owns the session's optional vocal setup. A lead maps a durable scene UUID to a numbered input in group 0. Vocals displays names from the current LV1 channel projection. The saved `singers` map retains its original keys and any legacy labels for compatibility. Only the keys select inputs. The Vocals view previews eligible stored targets from the projection. On explicit confirmation the owner checks the reviewed setup, linked scene identities and old target values again before editing any stored faders. This is a single persisted edit with no LV1 or Fade request. Store, scope, alignment and recall remain independent. Older files default to an empty setup.

Persistence shares the scene domain's channel targets, channel references, and scope toggles directly; there is no duplicate file-only model or conversion for those values. The file scene wrapper remains distinct because legacy files may omit the durable scene UUID. Scene selection stays `Option<Uuid>` in the owner document, command results, and projections; scene-document deserialization rejects malformed selected IDs. Selection is not stored in `ShowFile`, so this boundary does not change saved-show compatibility.

New and load require a currently connected LV1 snapshot with an authoritative scene list to initialize or align scenes. New from Template uses the same `.ascs` import, validation, replacement, and LV1 reconciliation path as Open, but clears the source path and saved timestamp after commit so the derived session remains untitled and normal Save prompts for a destination. Save does not require LV1: it obtains one `SessionDocument` containing scenes and cues from their shared owner before writing. File replacement is not inherently dirty; an ordinary load marks dirty for import normalization, generated IDs, scene alignment, or cue reconciliation.

Replacement commits both documents and returns the reconciled result in one owner turn. Generation validation surrounds only this synchronous commit, never mailbox waits or file I/O. A `SessionReplacement` ticket serializes timeout cancellation with commit: a canceled request cannot apply later, and a committed request remains successful even if its acknowledgement arrives late. There are no old-document snapshots, compensating replacements, or rollback protocol. Replacement cancels queued recall intent and pending cue advancement without altering an active fade.

Scenes reconciles configs and directly reconciles cue references when the owned scene identities change. Cue entries survive missing scenes; invalid active/cued references are cleared. Projected scene facts cannot mutate the cue document, and there is no cue subscriber, generation cache, or lag-recovery query. A replacement emits one `SessionReplaced` fact, so the projector applies both documents together rather than presenting a mixed replacement.

Native cue editing uses one presentation-only inline search panel in the scrollable cue list. Editing retains the cue entry UUID; insertion carries the intended active list and observed entry order so the owner can reject stale positions. Old-editor submissions after replacing a session are not supported; the existing modal and session-action gates retain their established behavior. The owner validates scene references against its document, and changed edits use the existing persisted Cue Lists publication path. The UI's temporary insertion marker is never a persisted cue. Scene search ranks literal displayed scene numbers before fuzzy name matches for number-led queries and does not depend on an LV1 connection.

Cue recall enters the existing recall queue locally. The owner polls its dispatch reply without a forwarding task, advances only after successful LV1 dispatch, and keeps subsequent cue commands bounded in their mailbox until completion. Scene commands and runtime safety events continue to be processed while a cue awaits queued dispatch.

Settings and session saves share `StagedFile`: it reserves and syncs a temporary file beside the destination, publishes through the platform-specific atomic replacement, and cleans unpublished files on drop. Settings performs serialization and staging on a blocking worker while retaining serial mailbox ordering. Remembered-identity publication keeps only the atomic replacement and in-memory commit inside the generation fence; session backup naming and retention remain separate policy.

Settings loads normalized defaults or persisted values from `settings.json`, saves changed full-object replacements immediately, and publishes `SettingsEvent::StateChanged`. Remembered LV1 identity is private metadata in the same file and is accessed by lifecycle through dedicated commands, not projected as public settings.

## GPUI and Tokio Boundary

`ProjectionCache` owns only bounded logs and snapshot/log counters. The existing retained watch snapshot holds app-lifetime projections and generation-tagged LV1/Fade display fields (connection, current scene, scene list, channel names/topology and aggregate fade status). Synchronous retention filters stale generations and ignores non-display parameter/keepalive facts and unchanged values. The projector combines the latest retained snapshot with its logs and emits changed views at most every 100 ms; it neither subscribes to operational events nor queries actors for display state. Show and Settings seed retained state during construction; session replacement updates scenes and cues in one watch update. Serialized document reads for saving still use the owner mailbox, not this display snapshot.

GPUI owns the native event loop, windows, focus, input, rendering, and transient navigation intent. A dedicated Tokio runtime owns actors, LV1 networking, timers, and asynchronous file work. GPUI context types do not enter actors, and Tokio runtime types do not enter component rendering. Handlers submit explicit commands without blocking the GPUI thread; the native bridge schedules accepted projection updates on the GPUI thread.

The custom connection modal is centered over a dim, interaction-blocking backdrop and owns a named focus trap until Escape or its close control restores the prior action focus. It automatically measures discovered identities except the connected console, with at most one detached probe per identity in flight within a presentation session. GPUI keeps displayed latency and in-flight ownership in one explicit per-identity probe state, and assigns each dispatch a unique attempt ID. Disappearance prunes displayed state but retains the in-flight slot, so reappearance before completion restores the same pending attempt without overlapping another probe. A completion received while absent clears that slot without restoring display state, allowing a fresh attempt if the identity later reappears. Closing clears the probe states, and exact session, identity, and attempt matching rejects duplicate, superseded, or stale completions. Each measurement runs through the detached TCP-connect probe on Tokio; it does not use lifecycle connection transitions, generations, runtime peers, LV1 registration, or fader commands.

Active-generation changes reset retained LV1/Fade display fields without clearing app-lifetime documents or projector logs. The projector receives UI log input from the tracing UI sink; `INFO`, `WARN`, and `ERROR` become bounded native log entries, while runtime modules use `tracing` rather than facts solely for logging.

Every emitted `AppViewState` has a monotonically increasing `state_version`. The GPUI bridge applies a snapshot only when its version is newer than the latest accepted version; command completion and projection delivery may arrive out of order and must not overwrite newer UI state.

Presentation is latest-state-only: slow or late subscribers receive the latest complete display without replaying intermediate transitions. Operational broadcast overflow does not require projector recovery, a snapshot RPC, or another event queue. Scenes/Fade still use the operational bus and their existing control-side safety/recovery behavior is unchanged. Display snapshots are not control authority; serialized owner mailbox reads and live-show generation, readiness and freshness checks remain. UI-log input stays separately bounded and can lose unavailable entries on lag while keeping cached logs.

## Software Updates

Velopack owns the installed application layout and update replacement on Windows and macOS. Its
lifecycle hooks run before GPUI starts, with startup auto-apply explicitly disabled. Development
executables and old non-Velopack distributions do not check the network for updates.

The app-lifetime Updates owner reads retained Settings policy. Automatic checks run at startup and
every six hours when enabled; checks and downloads execute on blocking workers without holding an
LV1 mailbox or GPUI thread. Checks never download, and downloads never install. A channel change
clears available/downloaded intent and rejects stale worker completions. Update state enters GPUI
through the same complete, versioned projector snapshots as the other app-lifetime domains and
does not dirty the saved session.

Stable checks use the latest GitHub release's download endpoint. Nightly checks use Velopack's
GitHub source and the platform-specific nightly channel. Disabling nightlies waits for a newer
stable build rather than automatically downgrading the installed app.

The session and macOS menus, Settings and the orange dot open one GPUI dialog. The dot appears
for Available and Ready and opens the dialog directly. Background checks never open it or push
notifications. The worker reports Velopack percentages through the owner and projector. The dialog
shows indeterminate progress when no percentage is available. Dismissal leaves the owner running.

**Install & Restart** requires explicit confirmation and enters the dirty-session Save/Discard/Cancel guard.
After the guard continues, the host requests lifecycle disconnect off the GPUI thread. Only an
accepted disconnect (`changed: true`) permits arming the bounded in-memory plan and quitting.
A superseded disconnect cancels the restart. The guard stays busy through this handoff. Only
this explicit continuation arms installation; ordinary Quit never installs a downloaded update.
The native quit hook starts Velopack's helper, which waits for the current process to exit before
applying and restarting. This handoff must happen before AppKit termination, not in code after the
native application loop. Existing native shutdown cleanup remains in place.

Velopack may terminate remaining package processes on Windows during replacement. This workflow
assumes one ASC instance per computer and explicit consent to quit when updating. Settings and logs
use the existing app-data directory. Users must keep show files outside the replaceable installation
directory.

## Debug Smoke Boundary

The non-GUI Rust smoke CLI lives in the separate `dev-tools/` crate. It uses production runtime commands for discovery, connection, show creation, scene configuration, scope/duration, recall, lockout, settings, and cue-list workflows; it validates projected snapshots and live LV1 fader values. It uses the isolated `com.advancedshowcontrol.debug` data directory and never reads or writes production configuration. Debug-only APIs are limited to deterministic setup or observation unavailable through production commands, such as raw LV1 recall and test-channel gain access. Development-tool code is not linked into the production binary.

`make smoke` requires LV1-compatible hardware. Its terminal output is not authoritative: always inspect `logs/debug-smoke-report.txt` for the suite result.

## Safety Requirements

- Never send fader commands when LV1 state is unavailable, disconnected, stale, or unsafe.
- Never bypass generation guards, lockout, fresh-state validation, or exact scene identity.
- Validate before Fade admission; a rejected pre-admission recall must not alter active fades.
- Preserve manual override, overlap, exact same-scene, readiness-timeout, and disconnect behavior.
- Make blocked or unsafe outcomes visible through facts, projected state, or complete `tracing` messages.

## Module Layout

Public facades live in each `mod.rs`; submodules remain private unless externally required. Import public items from the owner module root. Typical actor modules use `actor.rs`, `commands.rs`, `handle.rs`, `events.rs`, `state.rs`, and `types.rs`, plus focused helpers such as `scene_alignment.rs` and `tcp.rs`.
