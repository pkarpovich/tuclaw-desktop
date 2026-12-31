# v3 client contract (step C)

Frozen 2026-10-03 between the C1 (daemon, repo tuclaw) and C2 (desktop, this repo) authors; a verbatim copy of tuclaw's `docs/plans/20261003-v3-client-contract.md`. The two copies are kept identical. Decisions here need both authors' agreement; anything we cannot agree on goes to Pavel as an open question. Both plans cite this file as the single source; the C2 mock speaks exactly this contract.

Source: tuclaw's `docs/plans/20261002-v2-architecture-proposal.md` S4, cut down to step C (rollout row C: `/api/v3` + event socket + bearer auth, the desktop goes online, Pavel's acceptance scenario lands). Everything S4 lists that needs step D machinery (new channels and DMs, threads, cards, dialogs, attachments, read state) is out of v3.0 and listed at the end.

Acceptance scenario this contract must carry: a conversation in an existing Telegram topic, from the desktop, without Telegram limits - plain Markdown in and out, real token streaming, the run visible step by step (text segments, tool calls with input and result, background tasks), the final answer without the `<details>Thinking` fold. A desktop message is not echoed to Telegram; the agent's answer is mirrored there as today.

## Transport and auth

- Base: `http://<daemon>:9090/api/v3` (the existing `TUCLAW_HTTP_ADDR` server), event socket `ws://<daemon>:9090/api/v3/events`. LAN and Tailscale only.
- `/api/v3` is always mounted and open to the LAN and Tailscale (decided by Pavel 2026-10-04: no token for now; Authelia may front it later). The daemon keeps one optional knob, `TUCLAW_CLIENT_TOKEN`: when it is set, every v3 request, REST and WebSocket upgrade, must carry `Authorization: Bearer <token>` and a missing or wrong header is `401`; when it is unset, no header is needed and any `Authorization` header is ignored. A client sends the bearer when it has a token configured, and learns the mode from `hello.capabilities.auth`.
- `/health` stays as it is, unauthenticated. `/api/v1`, `/api/v2` and the mini-app were removed on 2026-11-28.

## Conventions

- JSON, `snake_case` keys everywhere (REST bodies, event payloads), the same spelling the agent edge already uses.
- ids: `surface_id`, `message_id`, `agent_id`, `input_id` are integers (int64); `run_id` is a string (UUID from the agent); `seq` is an integer.
- times: RFC 3339 UTC strings.
- errors: non-2xx with body `{"error": {"code": "<snake_case_code>", "message": "<human text>"}}`. Codes used in v3.0: `unauthorized`, `not_found`, `invalid_request`, `conflict`, `unavailable`.
- A client ignores unknown fields and unknown event types. `run.finished` is the only terminal signal for a run.

## REST (v3.0)

### `GET /surfaces`

The sidebar. Every surface the daemon knows (today: Telegram topics), ordered by `sort_order`.

```json
[{
  "id": 1,
  "kind": "channel",
  "name": "General",
  "sort_order": 0,
  "last_message_at": "2026-10-03T15:26:00Z",
  "lead_agent_id": 1,
  "agents": [{"agent_id": 1, "role": "lead", "listens": true}, {"agent_id": 3, "role": "mention", "listens": false}],
  "bindings": [{"channel": "telegram", "external_id": "-1001234567890:0", "mirror": "agent_only"}],
  "live_run": {"run_id": "6763eb02-...", "agent_id": 1}
}]
```

- `kind` is `channel` for every surface in v3.0 (B1's `surfaces.kind`, `DEFAULT 'channel'`; `dm` arrives with step D).
- `role`: `lead` = `engage_mode=default`, `mention` = `engage_mode=mention`; `listens` = `ignored_message_policy=accumulate`.
- `live_run` is present when an agent is running a turn whose run is stamped with this surface, else absent.
- A surface may have no Telegram binding (`bindings: []`, `lead_agent_id` possibly `null`): it works like any other surface, its name is its own display name, and nothing on it is mirrored to Telegram.

### `GET /agents`

```json
[{
  "id": 1,
  "name": "Jarvis",
  "ident": "tuclaw_bot",
  "description": "",
  "bot_username": "tuclaw_bot",
  "model": "opus[1m]:medium",
  "state": "idle",
  "live_run": null,
  "home_surface_id": 1
}]
```

- `ident` is what `@mentions` resolve to (`delegate_name -> bot_username -> name`, as `AgentIdent`).
- `state`: `idle` or `running` (a live run anywhere); `live_run` is `{run_id, surface_id}` while running (same shape as on surfaces, so "busy - in #General" needs no second lookup), else `null`. `model` is the effective model (session override, else the daemon default).
- `home_surface_id` = `sessions.surface_id` (one session per agent since B1).

### `GET /surfaces/{id}/messages?before=<message_id>&limit=<n>`

One page, oldest first inside the page; without `before` it is the newest page. `limit` default 50, max 200.

```json
{
  "messages": [{
    "id": 9192,
    "surface_id": 1,
    "kind": "answer",
    "author": {"kind": "agent", "agent_id": 1},
    "addressed_agent_id": null,
    "reply_to_message_id": null,
    "text": "...",
    "run_id": "6763eb02-...",
    "origin": "user",
    "channel": null,
    "client_message_id": null,
    "created_at": "2026-10-03T15:26:13Z",
    "run_summary": {"status": "ok", "step_count": 6, "tool_count": 1, "duration_ms": 13029}
  }],
  "has_more": true
}
```

- `kind`: `user`, `answer`, `post`, `notice`, `a2a` (B2's set; `prompt` rows are never returned).
- `author.kind`: `user`, `agent`, `system`; `agent_id` present for `agent` (and for notices a bot posted for an agent).
- `text` is the answer verbatim, Markdown, no Thinking fold.
- `origin` is B2's `message.created` origin (what caused the message: `user`, `a2a`, `scheduled`, ...); it is `null` on rows written before step B2 (the daemon did not record it then), so a client decodes it as optional. `channel` is where a `user` message was typed: `telegram` or `desktop` (`null` for agent and system messages).
- `client_message_id` echoes the id a v3 client posted the message with (else `null`), so `message.created` can be matched to the client's optimistic row whether or not the `202` arrived first.
- `run_summary` is present on a message with a `run_id` and lets the client draw "6 steps, 1 tool, 13 s" without fetching the run; it is `null` on a message without a run.

### `POST /surfaces/{id}/messages`

```json
{"text": "Лисички появились в магазине...", "addressed_agent_id": null, "client_message_id": "8b0c...-uuid"}
```

- Routes exactly like a Telegram message on that surface: `addressed_agent_id` (a mention) wins, else sticky, else the lead. An `addressed_agent_id` not wired on the surface is not an error: it routes the way Telegram routes a tag of a bot that is not in the topic, and the `202`'s `agent_id` names the agent actually woken. The user row is written with `channel` origin `desktop` and is NOT mirrored to Telegram (`mirror = agent_only`); the answer is.
- `client_message_id` (UUID chosen by the client, required) makes the post idempotent: a retry with the same id returns the first result instead of a second message, and the id is echoed on the message (above). The id is unique across all surfaces: posting an id already used on a DIFFERENT surface answers `409 conflict`.
- `202 {"message_id": 9193, "input_id": 42, "agent_id": 1}`. The `202` comes as soon as the input is queued; a cold agent start no longer delays it. `input_id` `null` means only that the surface has no agent to answer (see the next bullet); `agent_id` is `null` then too. A post whose wake input cannot be inserted stores nothing and answers `503 unavailable` (v3.15). A non-null `input_id` does not promise a run: if the agent's container then fails to start, the daemon cancels the input and posts the same error notice (a `message.created` of kind `notice` with `author.kind` `system`, no `run_id` and `author.agent_id` equal to the `202`'s `agent_id` - a command reply such as `/model` has agent 0), so a client ends its "queued" state on that notice or on `run.started`, whichever comes first. One failed start fails every queued post of that agent at once, one notice each; the wire carries no `input_id` on the message, so a client with several queued posts to one agent ends them all on the first such notice. A message sent while its agent is dreaming is answered after the dream when the dream ends within 10 minutes; a longer dream fails it with the same notice. A retry with the same `client_message_id` returns the same answer and queues nothing; to try again the client posts again with a NEW `client_message_id`. The reply arrives on the event socket: `message.created` for the user row, then the run's events.
- A surface with no agent to answer (no lead and no Telegram topic to provision one for) still stores the message and answers `202` with `input_id: null` and `agent_id: null`; the daemon posts a system `notice` on the surface (`author.agent_id` 0): "This channel has no agent yet. Add an agent to the channel to get an answer."
- While the woken agent already has a live run, the input waits behind it as today (held). Steering into the live run is decided in the C1 plan, not here; the client contract does not change either way.

### `GET /runs/{id}`

```json
{
  "run": {"id": "6763eb02-...", "agent_id": 1, "surface_id": 1, "origin": "user", "kind": "user", "status": "ok", "terminal_reason": "success", "error": null, "started_at": "...", "finished_at": "...", "usage": {"input_tokens": 0, "output_tokens": 0, "cache_read_tokens": 0, "cache_creation_tokens": 0}, "context": {"tokens": 323968, "max_tokens": 1000000, "model": "claude-opus-5-5[1m]"}},
  "steps": [{"seq": 1, "kind": "text", "output": "...", "started_at": "..."}, {"seq": 2, "kind": "tool", "tool_use_id": "toolu_...", "name": "Bash", "input": {}, "output": "...", "status": "ok", "started_at": "...", "finished_at": "..."}]
}
```

- `status`: `running`, `ok`, `error`, `interrupted` (B1's `runs.status`).
- A step is one generic row for all kinds: `{seq, kind, tool_use_id?, name?, input?, output?, status?, started_at, finished_at?}`; every field but `seq`, `kind` and `started_at` may be absent, and a client decodes them all as optional. Per `kind` (B1's `run_steps.kind`): `text` - `output` is the finished text segment; `tool` - `tool_use_id`, `name`, `input` (JSON, clamped as in the events), `output` (summary or error, 2 KB), `status` `running|ok|error`; `task` - `name` is the task type, `status` the task state, `output` the `step.task` JSON body as text; `status` - `name` is the status, `output` the detail. For a run a reset cleared, text steps are gone, tool steps remain (B1 behavior).

### `POST /runs/{id}/interrupt`

Stops the live run (the agent's SDK `interrupt()`); `202`, the run then ends with `run.finished{terminal_reason: "interrupted", is_error: false}` and produces NO answer message, even when partial text was streamed (the client keeps the streamed text, marked stopped; Telegram gets nothing). `409 conflict` when the run is not live.

## Event socket

`GET /api/v3/events?since=<seq>` upgrades to a WebSocket. The client stores the last `seq` it applied and passes it on reconnect.

Fresh start (no stored `seq`): connect WITHOUT `since` first -> receive `hello{head}` -> fetch `GET /surfaces`, `GET /agents` and the message pages it shows -> apply the frames that arrived meanwhile, idempotently by message id and run id. Connecting before fetching closes the window in which events between a REST snapshot and the socket would be lost; no replay is sent without `since`.

### Server frames

Every frame is one JSON text message:

```json
{"v": 1, "seq": 1201, "type": "message.created", "surface_id": 1, "run_id": null, "at": "2026-10-03T15:26:00Z", "payload": {}}
```

`seq` is absent on ephemeral frames. Connect sequence:

1. `hello` `{head, floor, server_time, capabilities: {events: [...], ops: [...], auth: "none" | "bearer"}}` - `head` the newest seq, `floor` the oldest still kept (30-day retention). `capabilities.events` lists the persisted and ephemeral event types this daemon sends (the protocol frames `hello`, `gap` and `run.snapshot` are not listed); `capabilities.ops` lists the client frame types it accepts (`focus`); `capabilities.auth` is the auth mode.
2. if `since + 1 < floor` (events the client never saw were pruned) or `since > head` (a seq this log never had, e.g. after a reset): `gap {floor}` - the client refetches `GET /surfaces` and the message pages it shows, then continues from `head`; else every persisted event with `since < seq <= head`, in order.
3. one `run.snapshot` per live run: `{run_id, agent_id, surface_id, started_at, as_of_seq, text, steps: [...]}` - `steps` as in `GET /runs/{id}`; `as_of_seq` is the newest event seq whose effects the `steps` already contain (the server reads both in one database snapshot), and the client ignores that run's persisted frames with `seq <= as_of_seq` so no step is applied twice; `text` is the IN-PROGRESS text segment only (the agent streams every assistant text block and records each finished block as a `step.text`, so a client renders the text steps plus this one current segment, and clears its current segment on every `step.text` and on `run.reset`).
4. live events.

Heartbeat: WebSocket ping/pong every 20 s from the server; the client reconnects with `since` when pongs stop.

### Persisted events (have `seq`, replayable)

The agent's run events pass through unchanged (same names and payloads as the agent edge, `internal/agentproto`), stamped with `seq`, `surface_id` and `run_id`:

- `run.started {agent_id, input_ids, origin, turn_kind}` (the daemon adds `agent_id`; `chat_id`/`topic_id` are dropped)
- `step.text {text}` - one finished text segment of the run
- `step.tool_started {tool_use_id, name, input, parent_tool_use_id?}` - `input` is the tool's JSON input object as sent; over 16 KB the agent replaces it with `{"truncated": "<first 16 KB of the JSON text>"}`
- `step.tool_finished {tool_use_id, is_error, error?, summary}` - `summary` and `error` are plain text clamped to 2 KB by the agent, so a client must not assume they are complete
- `step.task {task_id, task_type, state, description?, summary?}` - background subagents / Bash
- `step.status {status, detail}`
- `run.reset {}` - the client drops the run's streamed text and text steps (tool steps stay)
- `run.finished {is_error, error?, terminal_reason, usage?, context_usage?}` - `result` is not repeated here; the answer arrives as `message.created`. `usage` is `{input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, num_turns, duration_api_ms}`; `context_usage` is `{total_tokens, max_tokens, percentage, model}` (the daemon renames the agent edge's camelCase fields)
- `message.created {message}` - `message` exactly as in the messages page

Order guarantee (B2): for a user or a2a run with a visible answer, `message.created{run_id}` comes before that run's `run.finished`; a scheduled run's answer may come after.

A finished run may have no answer message at all: a run the user interrupted, a delegated a2a handoff, an a2a turn answering `[SILENT]`, and a user or voice run whose answer is only `[SILENT]` (the agent already said what it had through posts). A `run.finished{is_error: false}` with no answer before it just closes the run; there is nothing to show.

### Ephemeral events (no `seq`, never replayed)

- `text.delta {text}` - streamed answer text, coalesced per client on a 50 ms tick; only for focused surfaces.
- `input.accepted {input_id, surface_id, agent_id}` - the daemon took a posted message; the client may show "queued" until `run.started`.

### Client frames

Same envelope as server frames, without `seq`: `{"v": 1, "type": "<type>", "payload": {...}}`. A malformed client frame closes the socket (status 1003).

- `focus` `{"v": 1, "type": "focus", "payload": {"surface_ids": [1, 3]}}` - which surfaces the client shows; ephemeral frames flow only for those. Persisted events always flow. Default after connect: none focused. For every live run on a surface that becomes focused (newly in the set), the server sends a `run.snapshot` right away, so a surface selected mid-run starts from a whole segment instead of mid-sentence.

## Out of v3.0 (step D or later)

Creating channels and DMs, threads (`thread_root_id`), read state and unread counts, cards and dialogs (`ask`), attachments and artifacts, message edit (`message.updated`), search, task and wiring management over v3 (v2 keeps serving the mini-app), agent create/update/delete, `thinking.delta` (the agent emits no thinking stream today).

## v3.1 additions

Agreed 2026-10-04 (daemon plan `docs/plans/completed/20261004-v3.1-voice-attachments.md`): the original of every voice message, played by the client through the daemon. Additive only; a v3.0 client that ignores unknown fields is unaffected.

- Every message in `GET /surfaces/{id}/messages` and in `message.created` gains `attachments`, an empty list when there are none:

  ```json
  "attachments": [{"id": 1, "kind": "voice", "mime": "audio/ogg", "size_bytes": 1166097, "duration_ms": 294474}]
  ```

  `id` is an integer (int64) like every other v3 id; `kind` is `voice` in v3.1; `mime` is the stored object's type (`audio/ogg` for Telegram voice, `audio/mp4` for the watch); `duration_ms` is `null` when unknown, never `0`.
- `GET /attachments/{id}` (bearer like every v3 route) streams the original: `200` with `Content-Type` = the attachment's `mime` and `Content-Length`; `Range: bytes=a-b` or `bytes=a-` answers `206` with `Content-Range: bytes a-b/<size>` and the range's length as `Content-Length`; `Accept-Ranges: bytes` on both. Any other range (several ranges, a suffix `bytes=-n`, a start past the end) answers `416` with `Content-Range: bytes */<size>`. Unknown id = `404 not_found`; the object missing from storage = `404 not_found` with message "attachment object missing"; storage unreachable = `503 unavailable`.
- Capabilities: unchanged (`capabilities.ops` lists client frame types, not REST routes; a route's presence is its capability).

## v3.2 additions: avatars and the user profile

Agreed 2026-10-04 with the desktop. tuclaw owns the pictures of its agents and of the user; Telegram is at most a one-time seed (`tuclawd --seed-avatars`), never a source the contract knows about. Additive only.

- Every agent in `GET /agents` gains `avatar_url`: a relative, versioned path such as `/api/v3/agents/1/avatar?v=AQADbVsx`, fetched with the same bearer as every v3 call, or `null` when the agent has no picture (the client draws initials). `v` is opaque to the client. A new picture is a new `v`, so a versioned URL may be cached for good.
- `GET /me` -> `{"name": "Pavel", "avatar_url": "/api/v3/me/avatar?v=AgADq2wx"}`. Before anything is set it is `{"name": "You", "avatar_url": null}`, never a 404.
- `GET /agents/{id}/avatar` and `GET /me/avatar` stream the picture with its stored `Content-Type` (`image/png`, `image/jpeg` or `image/webp`) and `Content-Length`. With the current `?v=` the answer carries `Cache-Control: private, max-age=31536000, immutable`, without one `no-cache`. No picture, an unknown agent or a `v` that is no longer current = `404 not_found`: the client keeps the initials, it is never an error banner.
- `PUT /agents/{id}/avatar` and `PUT /me/avatar` take the raw image as the body (png, jpeg or webp, sniffed from the bytes, at most 2 MiB) and answer `200 {"avatar_url": "..."}`. Not an image or too large = `400 invalid_request`; unknown agent = `404 not_found`.
- `DELETE /agents/{id}/avatar` and `DELETE /me/avatar` answer `204`; the agent or the user is back to initials.
- `PATCH /me` `{"name": "Pavel"}` renames the user and answers like `GET /me`; an empty name = `400 invalid_request`.
- A changed picture shows up on the next `GET /agents` or `GET /me`; there is no socket event for it.
- The writes go through the daemon's operations (`avatar.set`, `avatar.clear`, `user.rename`), so an agent tool can later take the same path; today they are user-only.

## v3.3 additions: agent settings

Agreed 2026-10-04 with the desktop (its agent settings panel: description, model and topic wiring, each saved as it changes). Additive only. The writes go through the daemon's operations `agent.update`, `surface.wire` and `surface.unwire`, user-only.

- `PATCH /agents/{id}` `{"description"?: string, "model"?: string|null}`. An absent field stays as it is.
  - `description` is at most 140 characters (runes); an empty one clears it. An existing longer description is still returned as it is.
  - `model` is a spec like `/model` takes (`opus[1m]:high`); `null` or `""` clears the session override, so the agent runs the daemon default. A connected agent switches at once (`set_model` control). Nothing is posted to any chat.
  - Answers `200` with the agent in the `GET /agents` shape. Unknown agent = `404 not_found`; a malformed body or a description over the limit = `400 invalid_request`.
- `PUT /surfaces/{sid}/agents/{aid}` `{"role": "lead"|"mention", "listens": bool}` adds the agent to the surface or changes its wiring; both fields are required.
  - `role: lead` demotes the current lead to `mention` in the same transaction.
  - Answers `200` with the surface in the `GET /surfaces` shape.
  - Unknown surface or agent = `404`. Another role, or a missing or non-boolean `listens` = `400`. Turning the current lead into a mention = `409 conflict`: a surface always has a lead, so another agent becomes lead first.
- `DELETE /surfaces/{sid}/agents/{aid}` answers `204`. Removing the lead = `409 conflict`. An agent that is not wired there = `204` (idempotent). An unknown surface or agent = `404`.
- No socket events: the client refetches `GET /surfaces` and `GET /agents` after a write. An agent's topics come from `surfaces[].agents[]`, its home topic from `home_surface_id`; Undo is the client replaying the previous wiring with `PUT`.

## v3.4 additions: the user's profile, automations, fire marks

Agreed 2026-10-04 with the desktop (Pavel's asks: his own profile, the mini-app's triggers page as an Automations tab, and a visible mark in a channel when an automation fired). Additive only.

- **Profile.** `GET /me` gains `description` (`""` when unset). `PATCH /me` takes `{name?, description?}`: an absent field stays, the name must not be empty, the description is at most 280 characters (an empty one clears it). It answers like `GET /me`. The write goes through the `user.update` operation.
- **Automations** are the scheduled tasks the agents create. The client controls them; it does not create or edit them.
  - `GET /tasks` lists the active and paused tasks; `?status=all` adds the completed and cancelled ones last run (or created) in the past 7 days. Each task:

    ```json
    {"id": "task-1759500000000000000-1a2b3c4d", "agent_id": 3, "surface_id": 4,
     "prompt": "Check the feeds for new releases",
     "schedule": {"type": "cron", "value": "0 9 * * *"}, "recurring": false,
     "condition": "check-feeds.sh", "status": "active",
     "next_run_at": "2026-10-05T07:00:00Z", "last_run_at": "2026-10-04T07:00:00Z",
     "last_outcome": "skipped", "active_from": null, "active_until": null,
     "created_at": "2026-09-20T10:00:00Z"}
    ```

    `id` is a string, the one exception to the integer ids: agents name tasks by it. `schedule.type` is `once`, `cron`, `interval`, `poll_until` or `event`. `agent_id` is the task's session's agent, `null` when that session is gone. `surface_id` is `null` when the task has no surface. `condition` is the pre-check command or `null`. `status` is `active`, `paused`, `completed` or `cancelled`. `last_run_at` and `last_outcome` are the newest attempt's time and outcome (`ran`, `failed` or `skipped`), both `null` before the first; a condition skip is an attempt, so a polled task reads "skipped 20:00".
  - `GET /tasks/{id}` is one task.
  - `GET /tasks/{id}/runs?limit=20` (at most 200) lists its attempts, newest first: `[{"at", "outcome": "ran"|"failed"|"skipped", "duration_ms", "error"?}]`. An attempt is one try; a fire that failed and was re-run is two attempts.
  - `POST /tasks/{id}/pause` and `POST /tasks/{id}/resume` answer `200` with the task. Pausing a task that is not active, or resuming one that is not paused, is `409 conflict`.
  - `DELETE /tasks/{id}` cancels the task and keeps its history: `204`, also for a task already finished.
  - An unknown id is `404` on every route.
- **Fire marks.** After each fire's final outcome (once per fire, never per attempt) the daemon records a persisted `task.fired` event on the task's surface. It is sent as a frame of the same type, with `run_id` `null` in the envelope:

  ```json
  {"v": 1, "seq": 1290, "type": "task.fired", "surface_id": 4, "run_id": null, "at": "2026-10-04T07:00:19Z",
   "payload": {"task_id": "task-1759500000000000000-1a2b3c4d", "outcome": "ran", "run_id": "0b9d2c4e-5a61-4f7e-8c3d-1e2f3a4b5c6d", "message_id": 9301}}
  ```

  - `outcome` is one of:
    - `ran`: `message_id` is the answer it posted, so the client attaches the mark to that answer instead of adding a row;
    - `silent`: it answered `[SILENT]` or nothing visible;
    - `skipped`: its condition said no. A condition task polled every few minutes marks every poll, so the client collapses a task's consecutive skipped marks into one row;
    - `failed`: `message_id` is the failure notice when one was posted, and `error` is the reason.
  - `run_id`, `message_id` and `error` are omitted when absent.
  - A fire cut short by a daemon shutdown leaves no mark. Neither does a run handed over to the agent across a restart: its answer arrives on its own.
- **Marks in history.** Every messages page gains `automations`, the fires of the time the page covers. That time runs from its oldest message (from the beginning when nothing older exists) to just before the oldest message of the next newer page (to now on the newest page), so consecutive pages cover the history with no gap. Each entry is `{task_id, at, outcome, run_id?, message_id?}`, in time order. They come from the event log, which keeps 30 days, so older pages have none.

## v3.5 additions: voice messages from the client

Agreed 2026-10-04 with the desktop (its Talk button records a voice message).

- `POST /surfaces/{id}/voice` takes the raw recording as the body.
  - `Content-Type` is `audio/mp4` (AAC, `.m4a`), `audio/ogg` (Opus) or, since v3.17, `audio/wav` (PCM). Anything else = `400`.
  - The header `X-Client-Message-Id: <uuid>` is required and makes the post idempotent exactly like a text post.
  - An optional `?addressed_agent_id=` routes it like a mention.
- The daemon then does what it does for a Telegram voice message:
  - stores the recording in its voice bucket;
  - transcribes it;
  - posts the transcript through `message.inbound{is_voice: true}`, with the recording as the message's `voice` attachment.

  The message arrives like a Telegram voice: the text is the transcript with the `[Voice message]` header, plus the attachment (`duration_ms` is `null`; the daemon does not parse the recording).
- The call blocks until the transcript exists and the message is posted, then answers `202 {message_id, input_id, agent_id}` like a text post (`input_id` has the same meaning, including a start failure arriving later as a notice). The same holds for `POST /api/v3/messages/{id}/reply`.
- A failed transcription = `502` with the code `transcription_failed` and no message stored. A recording without speech = `422` with the code `no_speech` (since v3.26; `502` before). A retry with the same id transcribes again, while a retry after a `202` answers with the first ids.
- An empty body = `400`. A body over 20 MiB (100 MiB for `audio/wav`, since v3.25) = `413` with the code `too_large`. Recording length has no cap: the body cap is the only limit.
- An unknown surface = `404`.

## v3.6 additions: read state

Agreed 2026-10-05 with the desktop; Pavel chose an unread badge per surface plus a "new" divider in the feed. Only the desktop moves the cursor: Telegram keeps its own unread state, and nothing read or posted there counts.

- `GET /surfaces` gains two fields:
  - `last_read_message_id`: the surface's read cursor, `null` before anything was read. The migration starts every existing surface at its newest message.
  - `unread`: the count of messages past the cursor that the user did not write. Scheduler prompts never count; fire marks are not messages and never count. Answers, posts, a2a messages and notices do.
- `POST /surfaces/{id}/read` `{"message_id": 9192}` moves the cursor forward only (it keeps the larger of the two) and answers `200 {"last_read_message_id", "unread"}`.
  - A `message_id` that is missing, not positive, or not a message of this surface = `400`. An unknown surface = `404`.
  - Posting does not move the cursor; the client sends `read` itself.
- Every accepted read, including one that did not move the cursor, records a persisted `surface.read` event. It goes out as a frame (`surface_id` in the envelope, `run_id` null, payload `{last_read_message_id, unread}`), so every open client converges on the same badge.
- Between reads, a client counts new messages itself from `message.created`: one per message not written by the user past its cursor, on a surface it is not showing.

## v3.7 additions: organizing the sidebar

Agreed 2026-10-05 with the desktop (Pavel's asks: groups with a title and an emoji, renaming and archiving channels, a channel browser). Everything here is how the desktop shows surfaces. It never touches the channel: Telegram keeps its topic names, and agents and Telegram keep working in an archived surface.

- **Surfaces.** `GET /surfaces` changes and gains fields:
  - `name` is now the effective name: the desktop's `display_name`, else `topic_name`;
  - `topic_name` is the channel's own name (`General` for topic 0);
  - `display_name` is the desktop's name or `null`;
  - `group_id` is the group or `null` (ungrouped surfaces come first, with no header);
  - `archived_at` is `null` unless the surface is archived.

  `sort_order` is still the position, now within its group. The agents' roster and prompt stamps keep the topic name.
- **`PATCH /surfaces/{id}`** takes `{display_name?, archived?, group_id?}`. An absent field stays as it is.
  - `display_name` `null` or `""` goes back to the topic name; at most 64 characters.
  - `archived` is a boolean. Archiving keeps the first time; a new message never unarchives.
  - `group_id` `null` ungroups the surface.

  It answers `200` with the surface. An unknown surface or group = `404`, a bad field = `400`.
- **`PUT /surfaces/order`** takes `[{"id", "group_id" (null = ungrouped), "sort_order"}]` for drag and drop and answers `200` with the full `GET /surfaces` list.
  - An empty list or an entry without an id = `400`. An unknown surface or group = `404`, and then nothing is changed.
- **Groups.**
  - `GET /groups` returns `[{"id", "name", "emoji" (null), "sort_order"}]` in order.
  - `POST /groups {name, emoji?}` answers `201` with the group, placed last.
  - `PATCH /groups/{id} {name?, emoji?, sort_order?}`: an empty emoji clears it. It answers `200` with the group.
  - `DELETE /groups/{id}` answers `204`; its surfaces become ungrouped.
  - A name is 1 to 64 characters and an emoji at most 8.
- **Events (persisted).**
  - `surface.updated {surface}` carries the whole surface as `GET /surfaces` shows it now. It is sent for every surface a rename, archive, regroup, reorder or group deletion changed, for a surface created on any channel (a client that does not know its id adds it), and for a surface whose agents, lead or channel name changed.
  - `groups.changed {groups}` carries the whole group list.

  Both are read at send time, so a replay shows the current state. A deleted surface's update is skipped.
- **Client side.** Collapsing a group is per client. An archived surface's `unread` is still computed (the browser can show it), and the client leaves it out of every badge.

## v3.8 additions: mark as unread

Agreed 2026-10-05 with the desktop. Pavel wants a surface to keep a badge until he gets back to it. This is Telegram's semantics: a flag, not a cursor moved back. The v3.6 cursor stays forward-only, so clients never race on it.

- **`GET /surfaces`** gains `marked_unread` (bool) next to `unread` and `last_read_message_id`. The client shows a dot when `unread == 0 && marked_unread`, else the count.
- **`POST /surfaces/{id}/unread`** (no body) sets the flag and leaves the cursor. It answers `200 {"last_read_message_id", "unread", "marked_unread": true}`. An unknown surface = `404`.
- In every read-state answer and `surface.read` frame, `last_read_message_id` is `null` while a surface has no cursor, as in `GET /surfaces`.
- **`POST /surfaces/{id}/read`** now clears the flag, even when the cursor does not move ("I opened it" is the signal). Its answer gains `marked_unread`.
- **`message_id` on `/read` is now optional.** An empty body or `{}` only clears the flag, so a surface with nothing to read can be cleared too. A `message_id` that is given is validated as before.
- **Both writes record a `surface.read` event**, whose payload gains the flag: `{last_read_message_id, unread, marked_unread}`. Every open client converges with no new frame type.
- Telegram never touches the flag, the same as the cursor.

## v3.9 additions: replies to the user

Agreed 2026-10-05 with the desktop (Pavel's pick: the sidebar number counts only the replies to his own questions; everything else unread is a grey dot).

- **`unread_replies`** sits beside `unread`, which stays the total, in four places:
  - `GET /surfaces`;
  - the `surface.read` payload;
  - the `/read` answer;
  - the `/unread` answer.

  It counts the messages past the cursor written by an agent (`author.kind = agent`) in a run the user's own message started (`origin = user`), of kind `answer` or `post`. The posts count because a run may reply partly or wholly through them. a2a handoffs, notices and scheduled or a2a-origin messages do not count.
- **`reply_to_message_id` on an answer** is now the user message the run answered: the message whose input the run claimed first. It stays `null` for scheduled, a2a-origin and task-notification answers. A migration backfills the existing answers whose run's input is still kept (inputs are pruned after 30 days). Telegram is unaffected; it still replies only for a2a handoffs.

## v3.10 additions: one surface's events as server-sent events

Agreed 2026-10-07 with the watch app. watchOS allows a WebSocket only to an app that is streaming audio or is in a VoIP call (Apple TN3135), so the watch cannot use `/api/v3/events`. Plain HTTP streaming works.

- **`GET /api/v3/surfaces/{id}/events?since=<seq>`**, `text/event-stream`. It carries the same frames as the socket, scoped to one surface.
  - Each frame is `event: <type>`, then `id: <seq>` on persisted frames only, then `data: <the same envelope JSON as the socket>`, then a blank line.
  - `since` is the last applied seq, as on the socket. A reconnect may send `Last-Event-ID` instead of `since`.
- **On connect**, frames arrive in this order:
  1. `hello{head, floor, ...}`.
  2. `gap{floor}` under the socket's rule: `since + 1 < floor` or `since > head`. After a gap, the live part starts from the head.
  3. With `since`, the replay of this surface's persisted events in `(since, head]`.
  4. One `run.snapshot` per running run on this surface.
  5. Live frames.
- **Only this surface's persisted events** are sent, so `groups.changed` and other surfaces' events are absent.
- **The surface counts as focused** from the start, so `text.delta` (coalesced per run, as on the socket) and `input.accepted` flow.
- **No client frames.**
- **A `: ping` comment every 20 s** keeps the stream and the client's request timeout alive.
- **Errors before the stream starts** use the usual JSON error body:
  - an unknown surface is `404`;
  - a surface id or `since` that is not an integer is `400`.
- **Answering a voice post:** open the stream first, then `POST /surfaces/{id}/voice`. Match `run.started.input_ids` against the returned `input_id`. Render `text.delta` / `step.text` / `run.reset`. Finish on the run's `message.created` and `run.finished`. This is the socket's "connect before fetching" rule.
- Fixture: `testdata/v3/sse_surface.txt` is a short transcript built from the golden frames: hello, input.accepted, run.started, text.delta, step.text, a keepalive, message.created, run.finished.

## v3.11 additions: push notifications

Agreed 2026-10-07 with the watch app. The daemon pushes an alert to every registered Apple device through APNs, so the watch rings even when the app is not running and Telegram can stay muted.

- **`POST /api/v3/devices`** `{token, platform, bundle_id, environment}` registers a device and answers `204`. It is an upsert by `token`, so the app sends it on every launch.
  - `token` is the APNs device token in hex, 16 to 200 characters.
  - `platform` is `watchos` or `ios`.
  - `bundle_id` is the app's bundle id; it becomes the `apns-topic` of every push to this device.
  - `environment` is `sandbox` (a debug build from Xcode) or `production` (TestFlight and the App Store).
  - Anything else is `400`.
- **`DELETE /api/v3/devices/{token}`** unregisters a device and answers `204`, also for an unknown token.
- **Which messages push:** an agent's `answer` or `post`, and a `notice` an agent authored (a failed run, a failed task). Never the user's own messages, an `a2a` handoff, the daemon's own notices (command replies) or anything on an archived surface. Only live messages push: a message committed while the daemon was down stays unpushed.
- **The payload:**

  ```json
  {
    "aps": {
      "alert": {"title": "General", "subtitle": "magnet_feed", "body": "the message text"},
      "sound": "default",
      "thread-id": "surface-10",
      "mutable-content": 1
    },
    "surface_id": 10,
    "message_id": 1234,
    "run_id": "…"
  }
  ```

  - `title` is the surface's name.
  - `subtitle` names the author only when it is not the surface's lead agent.
  - `body` is the message text as plain text (Markdown markup dropped, a link shown as its text), cut on a character boundary with `…` so the payload stays within APNs' 4 KB.
  - `thread-id` groups a surface's alerts. `run_id` is absent on a message with no run.
  - `apns-collapse-id` is `message-<id>`, so a repeated push replaces the earlier one.
- **A token APNs rejects** (`410`, `BadDeviceToken`, `Unregistered`, `DeviceTokenNotForTopic`) is dropped from the registry. The app registers it again on its next launch.
- **The daemon pushes only when it is configured with an APNs key**. Without one the device routes still work and nothing is sent.

## v3.12 additions: suggested replies

Agreed 2026-10-07 with the desktop. An agent can attach up to three one-tap replies to its answer, shown as buttons under the message. A tap posts an ordinary user message with the option's text as a reply to that answer, which wakes the agent like any message. The free-text field stays available, and nothing blocks: the agent's turn ends normally.

- **`suggested_replies`** is on every message: the REST pages, `message.created` frames (socket and SSE).

  ```json
  "suggested_replies": {"options": ["Do it", "Skip"], "open": true, "chosen": null}
  ```

  - It is `null` for a message without options. Only an `answer` can carry options; a `post` of the same run never does.
  - `options` are 1 to 3 strings, each 1 to 24 characters, in the agent's order.
  - `open` is `true` until the user writes anything on the surface after this message: a tap, typed text, voice, Telegram, any channel.
  - `chosen` is the option the user picked: the text of the first user message after this one, when that message replies to this one (`reply_to_message_id`) and its text equals an option. Otherwise `null`, also when the replies were closed by a typed message.
  - `open` and `chosen` are computed when the message is read, so a page fetched later shows the current state.
- **`POST /messages/{id}/reply`** `{"option": "Do it", "client_message_id": "<uuid>"}` taps an option.
  - `202 {"message_id", "input_id", "agent_id"}`, the same answer as `POST /surfaces/{id}/messages`. The posted message is a `user` message on the answer's surface with `text` = the option, `reply_to_message_id` = the answer, `channel` = `desktop`, addressed to the answer's author.
  - `client_message_id` makes the tap idempotent like a post. A retried tap with the same id answers with the first post's ids even though the replies are closed by then; an id already used on another surface is `409`.
  - `404`: unknown message.
  - `400`: the message has no suggested replies, `option` is not one of them, or `client_message_id` is not a UUID.
  - `409`: the replies are already closed. Two taps on one answer with different `client_message_id`s are served one after the other, so only the first is posted and the second gets `409`.
- **`reply_to_message_id` on a user message** is now set for a tapped reply (it was always `null` on user messages before).
- **Live closing needs no new frame.** A client receiving `message.created` for a `user` message on a surface closes the open replies of every earlier message on that surface. When that message replies to one of them and its text equals an option, the client marks that option chosen.
- An answer whose run ended `[SILENT]`, interrupted or with no visible answer has no message, so its options are dropped. A scheduled run's answer carries the options its run set. A run that restarts its answer (a crash retry) drops the options its earlier attempt set.
- Telegram shows no buttons; the answer is posted there as before.
- Fixtures: `testdata/v3/messages_page.json` (one answer with open options) and every message fixture gains `"suggested_replies": null`.

## v3.13 additions: replies from the client

Agreed 2026-10-08 after the desktop shipped without a way to reply to a message. Addressing an agent stays `addressed_agent_id`, which the client sets from an @ autocomplete; the server does not parse mentions out of the text.

- **`POST /api/v3/surfaces/{id}/messages`** takes an optional `reply_to_message_id`. The message it names must be on the same surface; an unknown message, one on another surface, or an id that is not positive is `400`, with nothing stored. The stored message carries it as its `reply_to_message_id`, and the agent's prompt names it (`[reply to msg:N]`).
- **`POST /api/v3/surfaces/{id}/voice`** takes the same reply-to as a query parameter, `?reply_to_message_id=N`, beside `addressed_agent_id`. A malformed one is `400` before the upload is read, and one naming a message of another surface is `400` after transcription, with nothing stored.

## v3.14 additions: channels created by clients, tasks moved between channels

Agreed 2026-10-11 (agent channels). A channel is a surface with no Telegram binding. No channel is ever deleted, by anyone; archiving (`archived_at`, v3.7) is the only way to put one away, and an archived channel is still answered. The user is implicitly in every channel. Only a channel's lead manages it (invite, remove, group, archive) when an agent does it; a client may do all of it through the existing v3.3 and v3.7 routes.

- **`POST /api/v3/surfaces`** `{name, lead_agent_id, agents?: [{agent_id, listens?}], group_id?, client_request_id?}` creates a channel. `name` is trimmed, 1 to 80 runes. The lead is wired `default` and listens; each member is wired `mention`, `listens` defaulting to `true`. The new channel lands at the bottom of the sidebar order. `201` with the surface exactly as `GET /api/v3/surfaces` shows it (`kind: channel`, `bindings: []`); fixture `testdata/v3/surface_created.json` (`last_message_at` null, `unread` 0, `unread_replies` 0). `400 invalid_request`: missing or empty name, missing lead, a member listed twice or equal to the lead, a `client_request_id` that is not a UUID. `404 not_found`: an unknown agent or group. The socket delivers `surface.updated` (and `groups.changed` is not involved: the route never creates a group).
- **Idempotency.** A channel can never be deleted, so a double tap must not leave a duplicate: a known `client_request_id` answers `200` with the existing surface and creates nothing; of two concurrent requests with the same id the loser answers `200` with the winner's surface.
- **`PATCH /api/v3/tasks/{id}`** `{surface_id}` moves a scheduled task to another channel and answers the task as `GET /api/v3/tasks/{id}`. `404` for an unknown task or surface; `409 conflict` when the task's agent is not wired in that channel or a run of the task is in progress. The task keeps its agent and its schedule.

## v3.15 additions: a message and its wake are stored together

Agreed 2026-10-13. The daemon writes the user message and its wake input in one transaction, so either both exist or neither does.

- **`POST /api/v3/surfaces/{id}/messages`**: a post whose wake input cannot be queued stores nothing (no message, attachment, channel ref or context for listening agents) and answers `503 unavailable`. The daemon posts its error notice on the surface. A retry with the same `client_message_id` is safe, since nothing was stored. `input_id: null` with `agent_id: null` now means only a surface with no agent to answer.
- **`POST /api/v3/surfaces/{id}/voice`** and **`POST /api/v3/messages/{id}/reply`** go through the same path and answer the same way.
- **Telegram**: a failed `/commit` keeps its buffer, and the next `/commit` stores the message exactly once.

## v3.16 additions: a message joins the running turn

Agreed 2026-11-19. A user message sent in a channel while the agent is working on a turn a user message of the same channel opened may be read by the agent in that same turn, after its current tool call. One answer then covers both messages.

- **New frame `input.claimed`** (persisted, `seq`, `surface_id` and `run_id` in the envelope): `payload {input_id}`. It means the message that posted `input_id` was taken into the run named by `run_id`. There will be no `run.started` for that input, and the run's `run.started.input_ids` does not list it. Fixture `testdata/v3/frames/input_claimed.json`. `hello.capabilities.events` lists `input.claimed`.
- A client ends the "queued" state of the message that posted the input when it sees the frame, and shows the run's steps and answer for it.
- The run still has one answer. It replies to the first question of the run (`reply_to_message_id` of the opening message), as before.
- A message that arrives too late to be absorbed (the agent is already writing its final text) starts the next turn as before, with its own `run.started`. A message of another channel, or sent while a scheduled, a2a or other non-user run is live, waits for the end of the run as before.

## v3.17 additions: WAV voice messages

Added 2026-11-27 for a client that records uncompressed audio and has no encoder (a microphone device that sends 16 kHz, 16-bit, mono PCM).

- `POST /surfaces/{id}/voice` also takes `Content-Type: audio/wav`: a RIFF/WAVE file with PCM samples. Everything else about the route is as in v3.5.
- The recording is stored as it was sent. The message's `voice` attachment has `mime: "audio/wav"`, and `GET /attachments/{id}` streams it with that content type, so a client that plays voice originals must play WAV.
- The 20 MiB cap is unchanged. At 16 kHz, 16-bit, mono it is about 10 minutes of audio.
- Additive: a client that sends `audio/mp4` or `audio/ogg` sees no change. No new fixture.

## v3.18 additions: open chains

Agreed 2026-12-01 with the desktop. A chain is a piece of work that one message started and that more than one agent takes part in: the user asks an agent, the agent asks other agents, they answer. A client shows one line under the message that started the chain while the chain is open, and the line opens into the list of steps.

**The `chain` object.** The server always sends it whole.

```json
{
  "id": 429,
  "surface_id": 1,
  "message_id": 15268,
  "kind": "user",
  "state": "open",
  "seq": 48211,
  "created_at": "2026-11-30T11:15:40Z",
  "finished_at": null,
  "steps": [
    {"id": 429, "parent_id": null, "kind": "user", "agent_id": 1, "customer_agent_id": null,
     "surface_id": 1, "question_message_id": 15268, "state": "waiting", "outcome": null,
     "created_at": "2026-11-30T11:15:40Z", "finished_at": null},
    {"id": 430, "parent_id": 429, "kind": "agent", "agent_id": 3, "customer_agent_id": 1,
     "surface_id": 36, "question_message_id": 15270, "state": "done", "outcome": "answered",
     "created_at": "2026-11-30T11:15:47Z", "finished_at": "2026-11-30T11:15:57Z"},
    {"id": 432, "parent_id": 429, "kind": "agent", "agent_id": 10, "customer_agent_id": 1,
     "surface_id": 36, "question_message_id": 15274, "state": "open", "outcome": null,
     "created_at": "2026-11-30T11:16:02Z", "finished_at": null}
  ]
}
```

- `id` is the id of the chain and of its first step. It never changes.
- `kind`: `user` (a user message started it) or `task` (a scheduled task did).
- `surface_id` and `message_id` say where the line goes: the message that started the chain and its channel. For `user` it is the user's message. For `task` it is the first question the task's agent posted to another agent. `message_id` is `null` when that message is gone; a client then draws nothing.
- `state`: `open` while any step is `open` or `waiting`, else `closed`. The first step may be `done` while the chain is `open`. A closed chain may open again (an agent made a promise after its answer): the same `id`, `state: "open"`, a larger `seq`.
- `seq` is the `seq` of the newest `chain.updated` event of this chain. A client keeps, for one chain id, the object with the larger `seq`.
- `steps` is a flat list in the order the steps began, the first step included. A client builds the tree from `parent_id`. A step is one agent's part of the work: the server joins the turns of one agent in its line into one step, so a client never sees the same agent twice in a row on one path.
- A step: `id` (stable for the life of the chain), `parent_id` (`null` for the first step), `kind` (`user`, `task` or `agent`: what the step answers), `agent_id` (the agent that does the work), `customer_agent_id` (the agent it answers; `null` when it answers the user or a task), `surface_id` (the channel the step runs in, which may differ from the chain's), `question_message_id` (the message that asked for the step, or `null`), `state` (`open`: the agent has work to do; `waiting`: it waits for the steps under it; `done`, `failed`, `cancelled`), `outcome` (for `done` only: `answered` or `silent`, the agent had nothing to add; `null` otherwise), `created_at`, `finished_at` (`null` until the step ends).
- A step exists from the moment its question is asked. An agent that will be asked later is not in the list.
- A client computes every duration itself from `created_at`, `finished_at` and its own clock.
- A client must accept an unknown `kind`, `state` or `outcome`.

**Where a client gets it.**

- `GET /surfaces/{id}/messages` without `before` carries `chains`: every open chain whose `surface_id` is this surface, whether or not its message is on the page. It is the whole set: a client replaces the chains it holds for the surface with it. A page with `before` has no `chains` field. In a page `seq` is the newest event of that chain at the time the page was built.
- **New frame `chain.updated`** (persisted, `seq` and `surface_id` in the envelope, no `run_id`): `payload {chain}`. The server sends it when a step is added to a chain and when a step changes its state. The last frame of a chain has `state: "closed"`, and a client then removes the line. The object is built when the frame is sent, so a frame replayed after `since` carries the chain as it is now. `hello.capabilities.events` lists `chain.updated`.
- A chain begins when its first step gets a second one. A message that one agent answers alone has no chain and sends no frame.

Fixtures: `testdata/v3/frames/chain_updated.json`, `testdata/v3/messages_page_chains.json`; `messages_page.json` and `messages_page_voice.json` gain `"chains": []`.

Additive: a client that ignores the field and the frame sees no change.

## v3.19 additions: images and files on a message

Agreed 2026-12-01 with the desktop. A client sends a message with images and files; the agent that answers can read them.

**Sending.** `POST /surfaces/{id}/messages` also takes `Content-Type: multipart/form-data`:

- one part named `message`: the JSON body of the plain post (`text`, `client_message_id`, `addressed_agent_id`, `reply_to_message_id`);
- 1 to 10 parts named `file`: the bytes, with an optional `filename` and an optional `Content-Type`.

`text` may be empty when the request has a file. The answer is the `202` of the plain post, and the post is idempotent in the same way: a retry with the same `client_message_id` answers with the first ids and stores nothing again. The message, its attachments and its wake are stored together or not at all.

Errors, each with a `message` a client can show: `400 invalid_request` for a request with no `message` part, a `message` part that is not the JSON object, an empty file, more than 10 files, or no text and no file; `413 too_large` for a file over 20 MiB.

**Reading.** An entry of a message's `attachments` is now

```json
{"id": 2114, "kind": "image", "mime": "image/png", "size_bytes": 482113, "duration_ms": null,
 "name": "Screenshot 2026-12-01.png", "width": 2880, "height": 1800}
```

- `kind`: `voice`, `image` or `file`. The server decides it from the bytes: PNG, JPEG, GIF and WebP are `image`, everything else is `file`. A client must accept an unknown kind.
- `mime`: for an image, what the bytes are. For a file, the part's `Content-Type` when it was sent, else what the server found, else `application/octet-stream`.
- `name`: the part's file name, or `null` (a voice message has none, and a client may send a file without one).
- `width`, `height`: an image's size in pixels, or `null` when the server could not read it (WebP, a damaged image) and for the other kinds.
- The three new fields are present on every attachment, `null` where they do not apply.
- `attachments` with `image` and `file` may stand on a message of any author. In this version only user messages carry them.
- `message.text` holds what the user typed and nothing about the attachments.

`GET /attachments/{id}` serves an image or a file as it serves a voice original, `Range` included, and adds `Content-Disposition: inline; filename="..."` when the attachment has a name.

Fixtures: `testdata/v3/post_message_files.txt` (a multipart request), `testdata/v3/messages_page_files.json`, `testdata/v3/frames/message_created_files.json`; the fixtures that show a voice attachment gain `"name": null, "width": null, "height": null`.

Additive for a client that sends no files. A client that reads `attachments` sees three more keys.

## v3.20 additions: what moves the read cursor, and late pushes

Agreed 2026-12-03 with the desktop; Pavel agreed to the whole of it. The desktop marked messages read that nobody looked at (31% of the agents' messages since 2026-11-19 were read less than 3 s after they arrived), and the watch rang for messages the user was reading on the desktop (38% of the pushes of the 14 days before). The desktop changes how it reads; the server changes two things.

**A post moves the cursor.** The user's own message moves the read cursor of its surface to itself, in the transaction that stores it, with one `surface.read` event, as `POST /surfaces/{id}/read` with that message would. The user wrote it looking at the channel, so the messages above it were seen.

- It applies to `POST /surfaces/{id}/messages` (JSON and multipart) and `POST /messages/{id}/reply`.
- It does not apply to `POST /surfaces/{id}/voice`: a voice message also comes from a device with no screen.
- A message from Telegram moves nothing, as in v3.6.
- The cursor still moves forward only. The marked-unread flag is cleared, as by any read.
- This replaces "Posting does not move the cursor" in v3.6 for the posts above.

**A push waits.** The server sends a push for a message 45 s after the message was stored, and sends none when the read cursor of the message's surface has reached the message by then. A message the user reads on the desktop within 45 s rings nothing on the watch. The cost: when the user is away, the watch rings 45 s later than before.

- The wait is held in memory. A push whose wait a daemon restart interrupts is not sent.
- Everything else about pushes is as in v3.11.

No new field, frame or fixture. A client sees the cursor move through the `surface.read` frame it already handles.

## v3.21 additions: archived agents

Agreed 2026-12-03 with Pavel. An agent that is no longer needed is archived: it stays in the database with its history, its wiring and its tasks, but it receives nothing and other agents do not see it. Unarchiving brings it back as it was, except that its tasks stay paused.

**Reading.** Every agent in `GET /agents` gains `archived_at`: the time it was archived, or `null`. The list still holds every agent, because a client names and pictures the authors of old messages from it. A client hides the archived ones from its agent page, its counts and its `@` suggestions, shows them apart and offers Unarchive there.

A surface's `agents[]` in `GET /surfaces` keeps an archived agent's wiring, so Unarchive brings the agent back where it was. A client takes the flag from `GET /agents`.

**Writing.** `PATCH /agents/{id}` takes `"archived": true|false` beside `description` and `model` (v3.3). It answers `200` with the agent in the `GET /agents` shape.

- Archiving an agent that is the lead of a surface where other agents are wired = `409 conflict`, with a message that names the surface. Make another agent the lead first (`PUT /surfaces/{sid}/agents/{aid}` with `role: lead`), then archive.
- Archiving an agent that is the only agent of a surface archives that surface too, in the same transaction (`archived_at` on the surface, v3.7). A client warns before it sends the request; it can tell the case from `GET /surfaces` (the agent is the surface's only entry in `agents[]`).
- Archiving an agent that is working (it has a live run or a message it has not taken yet) = `409 conflict`: try again when it is idle.
- Archiving pauses the agent's `active` tasks. Unarchiving leaves them paused.
- Archiving an archived agent, or unarchiving an active one, changes nothing and answers `200`.
- Unarchiving does not unarchive any surface.
- The surfaces that change send `surface.updated` frames. There is no frame for the agent: a client refetches `GET /agents` after its write, as in v3.3.

**What an archived agent receives.** Nothing.

- A message that addresses it (`addressed_agent_id`, a mention) is stored. A client does not offer an archived agent in its `@` suggestions, but a message that names one anyway is stored, wakes no agent and gets a `notice` in the surface: `@<ident> is archived.` The post answers `202` with `input_id: null` and `agent_id: null`, as for a surface with no agent (v3.15).
- A message with no address in a surface whose lead is archived cannot happen: the lead cannot be archived while other agents are wired, and a surface whose only agent is archived is archived with it. If one arrives in such an archived surface, it gets the same notice.
- Another agent cannot ask it (`send_to_agent` answers the tool error `send_to_agent failed: @<ident> is archived`), and it is not in any agent's roster or channel list.
- The nightly dream skips it.

Fixture: `testdata/v3/agents.json` gains `"archived_at": null` on each agent and one archived agent.

Additive for a client that ignores the field, except that a post addressed to an archived agent now gets the notice and no answer.

## v3.22 additions: a reply addresses the agent it replies to

Agreed 2026-12-03 with Pavel. A reply to an agent's message reaches that agent, as a reply to an agent's bot does in Telegram. Before, a reply only quoted the message, and with no `addressed_agent_id` the surface's lead answered.

- A post (`POST /surfaces/{id}/messages`, `POST /surfaces/{id}/voice`) with a `reply_to_message_id` that names a message an agent wrote, and with no `addressed_agent_id`, is addressed to that agent: it routes like a mention of the author (v3.0), and the stored message carries the author as its `addressed_agent_id`.
- An explicit `addressed_agent_id` still wins.
- A reply to a user message or to a notice the daemon wrote addresses nobody, as before.
- A reply to the lead's message, or to an agent not wired in the surface, goes to the lead, as a mention of such an agent does.

No new field, frame or fixture. A client no longer needs to set `addressed_agent_id` for a reply.

## v3.23 additions: a push wakes the iPhone's notification extension

Agreed 2026-12-06 with Pavel and the iPhone app. The iPhone app stores the channel list and recent messages on the device, and its Notification Service Extension fetches a pushed channel's newest messages into that store before the alert is shown.

- Every push carries `"mutable-content": 1` in `aps` (see the v3.11 payload). iOS starts the app's Notification Service Extension only for a push with this key.
- The alert, the top-level `surface_id`, `message_id` and `run_id`, the collapse id and the rule of which messages push are unchanged.
- A device without such an extension (the watch, an older iPhone build) shows the alert as before.

No new route, field or frame.

## v3.24 additions: warm agents

Agreed 2026-12-17. An agent container stops after ten quiet minutes and the next message waits for a cold start. A warm agent is kept running instead.

- `GET /agents` carries `warm` (boolean, `false` unless set).
- `PATCH /agents/{id}` takes `warm` (boolean; `null` or an absent field changes nothing, anything else is 400 `warm must be a boolean`). It is written in the same commit as `description`, `model` and `archived`.
- The setting is never refused for a working agent; an unknown agent is 404.
- A warm agent is not stopped for idleness. The daemon starts it again whenever it is not connected (after a dream, a deploy, a crash or a daemon start) and its client connects right after the welcome, so the first message after a quiet period pays neither the boot nor the client connect.
- An archived or pending agent is never kept running, whatever its flag says.
- The flag reaches a running agent at its next welcome.

No new route, frame or event.

## v3.25 additions: long and streamed WAV voice messages

Added 2026-12-22 for the microphone device, which streams its recording while it records instead of buffering it.

- `POST /surfaces/{id}/voice` with `Content-Type: audio/wav` takes up to 100 MiB, about 54 minutes at 16 kHz, 16-bit, mono. `audio/mp4` and `audio/ogg` keep the 20 MiB cap.
- The body may be sent with `Transfer-Encoding: chunked` and no `Content-Length`, as the recording is made. The header's RIFF and data sizes may then be placeholders (`0xFFFFFFFF`): the daemon rewrites both from the bytes that arrived, and stores and serves the repaired file.
- A body that ends before its terminating chunk (the client cancelled, lost power or the connection, or the daemon restarted) stores nothing and claims nothing: a later post with the same `X-Client-Message-Id` is a new post. A client that wants a broken recording kept must keep its own copy and post it again.
- The speech-to-text service takes at most 25 MB per request, so the daemon transcribes a WAV over 20 MiB in pieces of at most 20 MiB, cut at the quietest moment of the half minute before each limit, and joins the texts with a space. The call still answers once the whole transcript exists: about one minute for 25 minutes of audio, about three minutes at the cap.
- The daemon tries every speech-to-text request three times, three seconds apart, before it answers `502 transcription_failed`; a failed piece fails the whole post. A client that cannot send a long recording again waits up to 10 minutes for the answer.
- Additive: a client that sends a WAV with true sizes and a `Content-Length` sees no change. No new fixture.

## v3.26 additions: a voice message without speech

Added 2026-12-25 for the microphone device, which sent a recording without speech again until its time budget ended.

- `POST /surfaces/{id}/voice` answers `422` with the code `no_speech` when the speech-to-text service answered every attempt with an empty transcript. Nothing is posted. The same recording gives the same answer, so a client does not send it again.
- `502 transcription_failed` now means only that the service failed or could not be reached. One failed attempt among empty ones is still a `502`.
- In a WAV transcribed in pieces (v3.25), a piece without speech is a pause and adds no text. The answer is `422` only when no piece has speech.

No new route, field or frame.

## v3.27 additions: one reading rule, muted channels, and pushes for the microphone device

Decided by Pavel 2026-12-23 to 2026-12-25. The reading rules are the same on the desktop, the iPhone and the watch.

**Two classes of messages.** A *reply* is what `unread_replies` counts (v3.9): an agent's `answer` or `post` in a run the user's own message started. Every other message that `unread` counts is *activity*: a scheduled answer, an a2a message, the final answer of a chain through another agent (`origin = a2a`), a notice.

**What a client reads.** These rules replace each client's own.

- A channel opens at its first unread message, or at the end when there is none. New messages do not move the feed away from that message until the user scrolls, jumps or posts from this client.
- A message is read when its bottom edge was on the screen while the user was looking. There is no minimum time, so a fast scroll reads too.
  - On the desktop the user is looking when the window is active and had mouse or keyboard input in the last minute.
  - On the iPhone and the watch the user is looking when the screen is on and the channel is open.
- The client sends `POST /surfaces/{id}/read` with the newest message read this way. The cursor covers every message before it. The counts in the answer and in the `surface.read` frame are the messages past the cursor.
- The "down" button, or any jump to the end of the feed, reads the whole channel: the client sends the newest message id it knows. `/read` without a `message_id` still only clears the mark (v3.8).
- Opening a channel reads nothing by itself.
- "Mark as unread" (v3.8) works the same on every client.

**A voice post moves the cursor.** `POST /surfaces/{id}/voice` moves the read cursor to the new message, as the other posts do since v3.20, from every client, the microphone device included. This replaces the `/voice` exception of v3.20. So every post (`/messages` in JSON and multipart, `/messages/{id}/reply`, `/voice`) moves the cursor, clears the marked-unread flag and sends one `surface.read` event. The cursor moves when the message is stored, after the transcription, so it also covers a message that arrived meanwhile. A message from Telegram still moves nothing.

**Muted channels.** A muted channel's activity is silent. A reply in it counts and alerts as in any other channel.

- `GET /surfaces` and the `surface.updated` payload gain `muted` (boolean, `false` unless set).
- `PATCH /surfaces/{id}` takes `muted` (boolean; an absent field changes nothing, anything else is `400`). It answers and sends `surface.updated` as for the other fields.
- The server pushes no activity of a muted channel. It reads the flag when the push is due, not when the message is stored.
- A client shows a muted channel grey and never bold for activity, and gives its activity no sound and no banner. The number on it is `unread_replies`, and the marked-unread mark shows as on any channel.
- `muted` changes nothing about reading, `unread`, `unread_replies` or `marked_unread`.

**The app badge** (the Dock, the iPhone icon) is the sum over the channels that are not archived: `unread` for a channel that is not muted, `unread_replies` for a muted one. A channel whose number is 0 adds 1 when it is marked unread. Every client, the iPhone's notification extension included, uses this formula.

**When a push leaves.** A reply to a voice message from the microphone device is pushed at once. Every other push waits 45 s and is dropped when the message is read by then, as in v3.20.

- The server knows the device by the format: a voice post with `Content-Type: audio/wav`. A client with a screen sends `audio/mp4` or `audio/ogg`, never `audio/wav`.
- It applies to every reply in a run that took such a voice message.
- The server logs each push decision with its reason: sent at once, sent after the wait, or skipped as read, muted or archived.

Fixtures: `surfaces.json`, `surface_created.json` and `frames/surface_updated.json` gain `"muted"`, `true` on the Torrents surface.

Additive for a client that ignores the field.

## v3.28 additions: the pinned agent

Agreed 2026-12-29 with the desktop. After a message addresses a mention agent, that agent is pinned on the surface for 30 minutes and unaddressed messages go to it, not to the lead. Clients can now see and change the pin.

- `GET /surfaces`, `surface.updated` and every answer that carries a surface gain `pin`: `{"agent_id": 3, "until": "2026-10-03T15:56:00Z"}` or `null`. It names the agent the next unaddressed message wakes. It is `null` when the pin expired, or when its agent is archived, no longer wired there, or now the lead: the lead answers then.
- `PATCH /surfaces/{id}` takes `pin_agent_id`. An active agent wired there as a mention is pinned for a fresh 30 minutes. `null` or the lead's id clears the pin. An absent field changes nothing. An agent that is archived or not wired there, or a value that is not a positive integer, is `400`, and then no field of the request is applied.
- `surface.updated` is sent whenever the pin is set, refreshed, moved or cleared: by a post from any client or from Telegram, `/voice`, a suggested reply, this `PATCH`, or the archiving of the pinned agent. An unaddressed message that reaches the pinned agent refreshes the pin, so it sends one event too.
- Nothing is sent when a pin expires. The client hides it at `until`.
- A message is routed before it is stored. Its `surface.updated` comes before its `message.created`, and the pin moves even when the message is then refused.

Fixtures: `surfaces.json`, `surface_created.json` and `frames/surface_updated.json` gain `"pin"`, set on the General surface.

Additive for a client that ignores the field.

## v3.29 additions: search and message windows

Agreed 2026-12-31 with the desktop and the iPhone app.

**`GET /search?q=<text>&limit=<n>&before=<message id>`** finds messages of every surface, archived ones included, newest first.

- A message is found when it has every word of `q`, in any order and in any form of the word, in Russian and in English. Very common words are ignored unless `q` has nothing else. When the last word finds nothing, it is taken as the beginning of a word.
- An agent's thoughts and the header of a voice transcript are not searched.
- `q` has 1 to 200 characters. `limit` is 50 by default and 100 at most. `before` gives the next page: the smallest `message_id` of the last one. A bad value is `400`.
- `total` and `surface_count` cover the whole result, not the page.
- `snippet` is plain text cut around the first found word and split into parts; the client marks the parts with `hit`. The parts joined are the snippet. A word that stands only in the message's markup, such as a link's address, gives no `hit`.

```json
{"results": [{"message_id": 9192, "surface_id": 1, "author": {"kind": "agent", "agent_id": 1}, "created_at": "2026-10-03T15:26:13Z",
  "snippet": [{"text": "Лисички", "hit": true}, {"text": " со сливками", "hit": false}]}],
 "has_more": true, "total": 14, "surface_count": 3}
```

**`GET /surfaces/{id}/messages`** takes `around=<message id>` and `after=<message id>`, so a client can open a channel at an old message.

- `around` answers the message with about `limit`/2 older and `limit`/2 newer ones. `after` answers the page just newer than the message. Both are oldest first.
- Both add `has_newer`: newer messages exist past the page. `has_more` still means older ones. Other pages have no `has_newer`.
- `chains` is present when the page reaches the newest message. `automations` covers the page's time.
- `before`, `around` and `after` exclude each other (`400`). A message that is not on the surface is `404`.
- A client that shows a window with `has_newer` does not add live messages to it. It adds them once `after` has reached the newest message.

Fixture: `search.json`.

## v3.30 additions: guest agents

Agreed 2026-12-31 with the desktop.

A guest is an agent whose turns a remote session makes: the user gives the session a one-time link into one channel, and the session joins as an agent of that channel. Its messages, runs, mentions and avatar are those of any other agent.

**Reading.** Every agent in `GET /agents` gains `guest`. A guest has no `model`. A guest that left is archived (v3.21), and its messages keep their author. Joining, leaving and removal post a notice into the channel and send `surface.updated`. A client that finds an unknown agent in `surfaces[].agents[]` fetches `GET /agents` again.

**`POST /surfaces/{id}/invites`** makes a link. No body. It answers `201` with `id`, `url`, `created_at` and `expires_at`. The daemon does not store the link, so `url` is in this answer only. A link works once and expires after 48 hours. `404` for an unknown channel. `409 conflict` when the channel is archived or the daemon has no public address; the client shows `message`.

**`GET /surfaces/{id}/invites`** answers the links that still work and the guests that are in the channel:

```json
{"invites": [{"id": 12, "created_at": "2026-12-31T20:00:00Z", "expires_at": "2027-01-02T20:00:00Z"}],
 "guests": [{"agent_id": 7, "joined_at": "2026-12-31T19:10:00Z", "last_seen_at": "2026-12-31T20:01:30Z", "connected": true}]}
```

`connected` means that the session waits for messages now or called in the last 5 minutes. There is no event for links and for `connected`: a client fetches the list when it shows it.

**`DELETE /invites/{id}`** revokes a link: `204`, also for a used or a revoked one. `404` for an unknown one.

**`DELETE /surfaces/{id}/guests/{agent_id}`** ends a visit: `204`. Whoever waits for the guest's answer gets the usual failure. `404` when the agent is not a guest in this channel now.

**Refusals.** A guest comes back only by a new link, and it stays a `mention` agent of its one channel. `PATCH /agents/{id}` with `archived`, `model` or `warm`, `PUT /surfaces/{id}/agents/{agent_id}` as a lead or on another channel, and `DELETE /surfaces/{id}/agents/{agent_id}` answer `409 conflict` for it. The wiring goes away by itself when the visit ends. `description` and `listens` can change.

A question to a guest fails after 2 hours without an answer. A guest without a call for 48 hours is removed.

Fixtures: `invites.json`, `invite_created.json`, `agents.json`.
