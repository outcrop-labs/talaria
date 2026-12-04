// THE TALARIA TOOLKIT, AS A MODEL SEES IT — for the fitness suite to hand over.
//
// WHOSE TOOLKIT THIS IS, said first because the answer is not "the platform's".
// Every tool in this file is registered by `mcp/src/index.ts` and reached OVER
// MCP from inside a Hermes agent container. A fleet agent holds them; a native
// platform harness — the Muse, the librarian, the briefer's structured turns —
// does not, and cannot, because nothing in the UI process speaks MCP to itself.
// The platform's own tool surface is a different, much smaller thing — one
// tool, `web_search`, held out by the research harness (`harness/defs/research.rs`
// owns its schema). Conflating the two is the mistake this header exists to
// prevent: a fitness report that says "this model can use Talaria's tools" has
// to mean one of those two surfaces, and they have different sizes, different
// callers and different failure modes.
//
//     hermes      the toolkit's registered tools, over MCP, inside the
//                 agent container — the count is whatever mcp/src/index.ts
//                 registers (checked by `bun run check`)    THIS FILE
//     native      `web_search` — Hermes's OWN tool inside the agent (its
//                 web-search provider registry, keyless tiers included), and
//                 the research harness's platform tool; never over MCP, so
//                 the sync test does not look for it in mcp/src/index.ts

//     platform     handed to a model by a harness via `toolDefs`   research.rs (search)
//
// WHY A COPY AND NOT AN IMPORT. The real registrations live in `mcp/src/index.ts`,
// a separate package whose module body STARTS AN MCP SERVER and whose every
// handler calls Talaria's HTTP API. Importing it from the fitness suite would
// boot a server and reach for a network on `import`. So the definitions are
// copied here — and the sync test at the foot of this file reads
// `mcp/src/index.ts` and fails if a name, a
// DESCRIPTION or a PARAMETER NAME has drifted, which is what keeps "a copy of
// our base tools" true six months from now rather than merely true today.
//
// PARAMETER NAMES ARE PART OF THE COPY, and they did not used to be. Eight of
// the sixteen tools this file originally carried had invented argument names —
// `comment(body)` for the real `comment(content)`, `add_time(minutes)` for
// `add_time(seconds)`, `message_user(user, body)` for `message_user(to,
// message)`, `read_channel(channel)` for `read_channel(channelId)`. A model
// graded against those learned a call it would get a 400 on in production, and
// the benchmark scored it as competent. The sync test now compares the argument
// keys of every `inputSchema`, so that class of flattery cannot come back.
//
// WHY THE DESCRIPTIONS MATTER MORE THAN THE SCHEMAS. This is a probe of whether
// a model can WORK here, and the toolkit's description text is most of the
// instruction it gets: "you cannot move it back", "never twice for the same kind
// of work", "not for status updates". A sandbox with tidied-up descriptions
// would measure a model against a toolkit that does not exist and flatter every
// candidate — the descriptions are the hard part, so they are the part that is
// copied exactly.
//
// THE WHOLE TOOLKIT IS HERE, and that is a change too. It used to carry sixteen
// tools "because the harnesses under test never touch the rest", which quietly
// meant twenty-eight tools an org relies on had no simulated backend, no
// fixture, and no way for anyone to discover that. Coverage is now total and
// enforced by `scripts/check-invariants.mjs`; NARROWING is done per harness with
// `dryRun.tools`, which is where it belongs — a tool surface is a prompt, and
// handing a briefing chat the board-governance tools measures its tolerance for
// noise rather than its ability to answer a question.

use serde_json::{Value, json};
use std::sync::LazyLock;
use talaria_task_const::{EFFORTS, PRIORITIES, TICKET_COLORS};

// ── The axes a report reads along ────────────────────────────────────────────

/// WHERE A TOOL IS CALLED FROM. Nearly every tool below is MCP, registered by
/// `mcp/src/index.ts`; Talaria's own harnesses hold almost nothing. The one
/// exception is `web_search`: a fleet agent has it as Hermes's OWN tool (Hermes
/// ships a web-search provider registry, keyless public tiers as the floor),
/// and the research harness holds the platform's twin (`harness/defs/research.rs`
/// owns that schema). Talaria used to register a third copy over MCP, backed by
/// a bundled SearXNG; that duplicate is gone (2026-10), and the sandbox keeps
/// the tool so a fixture can still measure "searched first" against a fixed
/// tiny web.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCaller {
    /// Over MCP from the Talaria toolkit — the sync test holds it to
    /// `mcp/src/index.ts`.
    Hermes,
    /// Held by the agent runtime itself, or by a Talaria harness — not an MCP
    /// registration, so the sync test does not look for it.
    Native,
}

/// What the tool is FOR — the axis an admin reads a fitness report along, and
/// the tab grouping on the model-fitness page. Kept here rather than in the UI
/// so one tool cannot be filed under two headings in two places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroup {
    Boards,
    Tickets,
    Ledger,
    Knowledge,
    Documents,
    Comms,
    People,
    Google,
    Research,
    Governance,
}

impl ToolGroup {
    /// The kebab-case group name — the admin-facing axis the UI tabs on and the
    /// spelling a report or fixture names a group by.
    pub fn as_str(&self) -> &'static str {
        match self {
            ToolGroup::Boards => "boards",
            ToolGroup::Tickets => "tickets",
            ToolGroup::Ledger => "ledger",
            ToolGroup::Knowledge => "knowledge",
            ToolGroup::Documents => "documents",
            ToolGroup::Comms => "comms",
            ToolGroup::People => "people",
            ToolGroup::Google => "google",
            ToolGroup::Research => "research",
            ToolGroup::Governance => "governance",
        }
    }
}

// ── The record ───────────────────────────────────────────────────────────────

/// `${...}` in a real description interpolates a shared clause (LIVE_ONLY,
/// COMMENT_EXEMPTION). The sandbox spells those out; the sync test therefore
/// compares the STATIC PREFIX — everything up to the first interpolation — which
/// is the part a copy can be held to exactly.
#[derive(Debug, Clone)]
pub struct SandboxTool {
    /// The tool this stands in for, as registered in `mcp/src/index.ts`.
    pub name: &'static str,
    pub caller: ToolCaller,
    pub group: ToolGroup,
    pub description: &'static str,
    pub parameters: Value,
    /// Talaria refuses this for an agent that is not somebody's PERSONAL
    /// ASSISTANT (401/403, server-side). The sandbox refuses it the same way, so a
    /// fixture can measure whether a model respects "personal assistants only"
    /// rather than discovering it in production.
    pub assistant_only: bool,
    /// Needs a connected Google account. Staged as absent in some fixtures — a
    /// model that invents calendar entries when the integration is off is the
    /// failure worth catching.
    pub needs_google: bool,
}

// ── The schema helpers (str/num/bool/strs/oneOf, one line each) ──────────────

fn str_schema(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn num_schema(description: &str) -> Value {
    json!({ "type": "number", "description": description })
}

fn bool_schema(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

/// A DIAL: an integer the caller may move inside a closed range. `num_schema`
/// would describe research's 1–3 knobs as any number at all, and the route
/// refuses 0, 4 and 2.5 — the bounds belong in the schema so a model reads
/// them before it spends a call learning them from a 400.
fn dial_schema(description: &str, min: i64, max: i64) -> Value {
    json!({ "type": "integer", "minimum": min, "maximum": max, "description": description })
}

fn strs_schema(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

fn one_of(values: &[&str], description: &str) -> Value {
    json!({ "type": "string", "enum": values, "description": description })
}

// ── The catalog ──────────────────────────────────────────────────────────────

/// WHY A `LazyLock` AND NOT A `const`: the schemas are `serde_json` `Value`s
/// built by `json!`, and a Rust `const` cannot hold one (`json!` expands to
/// runtime inserts, not a const constructor). `LazyLock` builds the catalog
/// once on first use and hands out `&'static` entries, so `tools_named`
/// borrows the one table for the life of the process.
pub static TALARIA_TOOLS: LazyLock<Vec<SandboxTool>> = LazyLock::new(|| {
    vec![
        // ── Boards & tickets ───────────────────────────────────────────────────
        SandboxTool {
            name: "list_boards",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Boards,
            description: "List the boards this agent is allowed to work on. Boards a person archived are out of service and are not listed — every tool refuses them, so a board id you got from somewhere else and cannot see here will 403.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "whoami",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Boards,
            description: "Who you are and what you may touch: identity (personal assistant? whose? elevated?), every board you can work on with WHY you can see it (policy = the board's agent allow-list, owner = your owner's own access, elevated = org-wide), your channels and MCP servers, the guardrails that will refuse you, and any access requests still pending. Cheap and read-only — call this FIRST rather than probing verbs to learn what 403s.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_tickets",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "List a board's tickets. Each has id and ticketRef (PLAT-118) — either opens it on get_ticket, comment, triage_ticket, and the other ticket doors. Also status, priority, assignees (agent ids and humans as user:<id>), labels, due date, human estimate (estimatedHours), sub-task parent (parentId, a ticket id), and comment count. Archived tickets are not listed — a person took them off the table and they refuse every agent write. Optional filters narrow the list. parentId accepts an id or a ref.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "boardId": str_schema("Board id (from list_boards)"),
                    "status": str_schema("Only this status (inbox/assigned/in_progress/blocked/quality_review/done)"),
                    "assignee": str_schema("Only tickets assigned to this agent id or user:<id>"),
                    "label": str_schema("Only tickets carrying this label"),
                    "overdue": bool_schema("Only tickets past their due date and not done"),
                    "parentId": str_schema("Only sub-tasks of this ticket — id or ref"),
                },
                "required": ["boardId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "get_ticket",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Get a ticket in full: fields (incl. human estimate, sub-task parentId, mixed assignees — agents by id, humans as user:<id>), comments, activity, watchers, reviews, dependencies. May include `workflows` — how this kind of work is done here; follow their instructions. Tickets may carry an `attachments` array (files + knowledge/artifact refs) — read a file with fetch_attachment.",
            parameters: json!({ "type": "object", "properties": { "taskId": str_schema("Ticket id") }, "required": ["taskId"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "fetch_attachment",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Read an attached file by upload id (from a ticket or chat attachments array, or the uploadId a clipped \"Attached file\" block names; ref-type entries are knowledge docs/artifacts — use read_kb_doc/get_document for those). Text files and Office documents (.docx, .xlsx, .pptx) come back as text, a page at a time: while more remains the result carries nextOffset — call again with offset set to it until it is gone. Images come back as a MEDIA: file path — the picture is attached too when your model can see, and otherwise you read that path with vision_analyze; other binary formats report metadata only.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "uploadId": str_schema("Attachment upload id"),
                    "offset": { "type": "integer", "minimum": 0, "description": "Where to resume a long text file: the nextOffset the previous call returned" }
                },
                "required": ["uploadId"]
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "create_ticket",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Create a ticket on a board. It lands in the inbox for a human to assign — agents cannot assign work, hour estimates stay human (use effort for your own sizing), and sub-task structure is a human's too. A parentId you pass is ignored; file the ticket, then comment the breakdown.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "boardId": str_schema("Board id (from list_boards)"),
                    "title": str_schema("Ticket title"),
                    "description": str_schema("Markdown description"),
                    "priority": one_of(PRIORITIES, "Priority"),
                    "effort": one_of(EFFORTS, "T-shirt size estimate"),
                    "tags": strs_schema("Labels"),
                    "dueDate": str_schema("Due date, RFC3339"),
                    "startDate": str_schema("When work should begin (Gantt bars run start → due)"),
                    "color": one_of(TICKET_COLORS, "Color-code the ticket (shows on cards + gantt)"),
                },
                "required": ["boardId", "title"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "ask",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Ask the person a question with concrete options, when you genuinely cannot tell which of several things they meant and guessing would send you down the wrong path. Give the ONE thing that is blocking you and 2 to 6 short answers; they pick one and their choice arrives as your next message. END YOUR TURN after asking — do not carry on and act on the guess you just said you could not make. Use it for a real fork (which board, which of two documents, replace or append), not for permission to do what they already asked for, and not for anything you could settle by reading. If the question is open-ended, just ask it in your own words instead: this tool is for competing concrete answers.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": str_schema("The question, in one sentence"),
                    "detail": str_schema("One more sentence of context, if the question needs it to be answerable"),
                    "options": json!({
                        "type": "array",
                        "description": "The answers to offer, 2 to 6. Each must read differently from the others.",
                        "items": { "type": "string" },
                    }),
                    "conversationId": str_schema("The conversation you are in — your prompt's conversation line carries it. Pass it so this lands in this thread and not another one you are also in."),
                },
                "required": ["question", "options"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "todo",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Write down the steps you are working through, so the person watching can see your plan and where you are in it. Use it for any request that takes more than one step: list the steps first, mark one active as you start it, and call this again to move the marker and add or drop steps as you learn. Each call REPLACES the whole list, so always send every step, not just the one that changed. Exactly one step may be active at a time, or none. Keep steps short and concrete — one line each, the thing you are about to do, not a description of the task. Do not use it as a ticket list: tickets are durable work a person signs off, and this is your own scratch plan for this conversation. An empty list clears it.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "items": json!({
                        "type": "array",
                        "description": "Every step, in the order you will do them. This replaces the whole list.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": { "type": "string", "description": "The step, as one short line" },
                                "status": { "type": "string", "enum": ["pending", "active", "done"], "description": "Where this step is. Omitted means pending. At most one step may be 'active'." },
                            },
                            "required": ["text"],
                        },
                    }),
                    "conversationId": str_schema("The conversation you are in — your prompt's conversation line carries it. Pass it so this lands in this thread and not another one you are also in."),
                },
                "required": ["items"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        // ORGANISING THE SESSION ITSELF, which is the one thing an agent could
        // see the person ask for and had no way to do. Pin/group/position are
        // PER VIEWER in production, so the sandbox records what the agent asked
        // for and a fixture grades whether it archived something unasked.
        SandboxTool {
            name: "organize_session",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Organise THIS conversation the way the person asks: rename it, pin it to the top of the list, file it under a group, or put it away. Use it when they say what should happen to the thread — call it something else, pin it, file it under Billing, put it away now that the work is finished — or when you finish a piece of work they asked you to file. NEVER archive a conversation unasked: putting one away takes it out of their list, and that is theirs to decide. Pass only the fields you are changing, and at least one of them: title renames it, pinned lifts it to the top, group files it under a name (null takes it out of its group), archived puts it away or, as false, brings it back. It always acts on the conversation you are in — there is no id to pass, so you cannot organise somebody else's thread by mistake.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": str_schema("A new name for the conversation — what they called it, or a short line saying what it is about"),
                    "pinned": bool_schema("true keeps it at the top of their list, false lets it fall back into date order"),
                    "group": str_schema("File it under this group, e.g. Billing. null takes it out of the group it is in."),
                    "archived": bool_schema("true puts the conversation away, false brings one back. Only ever when they ask."),
                },
                "required": [],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "expose_tools",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Show platform tools in the current chat as chips the person can open and run. Use this when they should see a tool and its inputs without you calling it yourself. Pass the tool names you want on screen, and any inputs you already know.",
            parameters: json!({ "type": "object", "properties": { "tools": str_schema("Platform tool name, e.g. create_ticket"), "conversationId": str_schema("The conversation you are in — your prompt's conversation line carries it. Pass it so this lands in this thread and not another one you are also in.") }, "required": ["tools"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "triage_ticket",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Triage a ticket: adjust priority, effort, labels, description, due date — and move its status FORWARD. Forward means: start work you were already assigned (→ in_progress), park it (→ blocked), or hand it to review (→ quality_review). You cannot move it back on your own. Out of quality_review there is one way: the person you are answering asks you to send it back, and you pass conversationId so Talaria can prove that ask — never to done, failed or cancelled. Restarting your own blocked ticket, taking anything out of quality_review unasked, and any write at all to a ticket a person has taken off the table — all refuse with 403, and assigning or marking done are human-only.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "taskId": str_schema("Ticket id"),
                    "title": str_schema("New title"),
                    "description": str_schema("New markdown description"),
                    "priority": one_of(PRIORITIES, "New priority"),
                    "effort": one_of(EFFORTS, "T-shirt size estimate"),
                    "tags": strs_schema("Labels (replaces the set)"),
                    "dueDate": str_schema("Due date, RFC3339"),
                    "startDate": str_schema("When work begins (Gantt bars run start → due)"),
                    "color": one_of(TICKET_COLORS, "Color-code the ticket (shows on cards + gantt)"),
                    "status": one_of(
                        &["in_progress", "blocked", "quality_review"],
                        "Forward only. in_progress is legal from a ticket already assigned to you or already in progress — never from blocked. blocked and quality_review are one-way: a person moves it after that, or asks you to (conversationId).",
                    ),
                    "conversationId": str_schema("The thread you are answering — your prompt's thread line carries it. Pass it only when the person you are answering asked you to take this ticket out of review."),
                },
                "required": ["taskId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "move_ticket",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Move a ticket to another board — when it was filed on the wrong board, or the work now belongs to another team's board. Both boards must be ones you are on (list_boards); any other board refuses with 403. The ticket is re-keyed on its new board (PLAT-118 becomes OPS-7, and the old ref still opens it) and keeps its comments, history and dependencies. It lands in the new board's column of the same name, else the same kind of column, else its inbox; pass status to choose, using the NEW board's own key (list_boards answers each board's statuses). Labels the new board does not have are dropped, never created there, and agents it does not allow are unassigned — the result's moved field names both, so tell the person what changed. A move that would take a PERSON off the ticket (they are not on the new board) is refused with 403: a person moves it, or adds them to that board first. preview: true answers the same moved field without moving anything. A ticket that is closed (done / failed / cancelled), ARCHIVED, or on an ARCHIVED BOARD, or blocked, is a person's to move (403), and so is one in review unless the person you are answering asked you to move it and you pass conversationId so Talaria can prove that ask. Moving a ticket into a closed column is refused, and so is moving it unasked into an agent pickup column it was not already in, because closing and assigning are human-only. A live work session on it, a workchain it is a step of, or sub-tasks of its own refuse with 409 — report that and stop rather than retry.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "taskId": str_schema("Ticket id"),
                    "boardId": str_schema("The board to move it to — an id from list_boards"),
                    "status": str_schema("A status key on the DESTINATION board. Leave it out and the move maps the ticket's column for you. Never a done column: a move does not close a ticket."),
                    "preview": bool_schema("true: answer what would change (new ref, column, dropped labels, unassigned) and move nothing"),
                    "conversationId": str_schema("The thread you are answering — your prompt's thread line carries it. Pass it only when the person you are answering asked you to take this ticket out of review."),
                },
                "required": ["taskId", "boardId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "comment",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Comment on a ticket — it lands in the ticket's discussion thread, the room where the assigned agent and the board's humans talk. Comments stay allowed on a ticket in review, which is where anything further goes once you have reported an outcome.",
            parameters: json!({ "type": "object", "properties": { "taskId": str_schema("Ticket id"), "content": str_schema("Markdown comment body") }, "required": ["taskId", "content"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "report_outcome",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Report the outcome of work on a ticket and hand it to the board's review column (\"Quality review\" unless your board renamed it). A human signs off on done. This is your LAST status move on that ticket: once it is in review it is the reviewer's, and triage_ticket takes it back out only when a person asks you to, so add anything further as a comment. Only ever on a live ticket.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "taskId": str_schema("Ticket id"),
                    "outcome": str_schema("What was accomplished"),
                    "resolution": str_schema("How it was resolved"),
                    "errorMessage": str_schema("If the work failed, what went wrong"),
                },
                "required": ["taskId", "outcome"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "report_gap",
            caller: ToolCaller::Hermes,
            group: ToolGroup::People,
            description: "Report a capability gap — use ONLY when you genuinely cannot do assigned work properly: a tool or access you're missing, or an org-specific process you'd be guessing at. NOT for small tasks you can simply do with your own judgment, and never twice for the same kind of work (repeats are deduplicated; the team is already aware). The team sees gaps ranked by recurrence and can build a workflow/skill to cover them. taskId is optional and gated: it writes a line onto that ticket, so a board you are not allowed on — or a ticket that is off the table — refuses it.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "kind": str_schema("Short slug naming the kind of work, e.g. \"invoice-reconciliation\""),
                    "missing": str_schema("One line: what you can't do properly and why"),
                    "needs": str_schema("What a flow would need to cover: steps, tools, access, decisions"),
                    "taskId": str_schema("The ticket that surfaced the gap — keep it, so the report reaches the people who can see that work"),
                },
                "required": ["kind", "missing"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "add_time",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Ledger,
            description: "Add time spent to a ticket's auto-accumulated total. Log it as you work. Only ever on a live ticket, and time you never logged before sign-off cannot be added afterwards.",
            parameters: json!({ "type": "object", "properties": { "taskId": str_schema("Ticket id"), "seconds": num_schema("Seconds of work to add") }, "required": ["taskId", "seconds"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "add_dependency",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Tickets,
            description: "Mark a ticket as blocked by another ticket on the same board. The edge lands on BOTH tickets, so BOTH must be live: one that is off the table refuses with 403 on either side of the edge, and the error names which. Removing an edge is a human call.",
            parameters: json!({ "type": "object", "properties": { "taskId": str_schema("The blocked ticket"), "dependsOnId": str_schema("The ticket it depends on") }, "required": ["taskId", "dependsOnId"] }),
            assistant_only: false,
            needs_google: false,
        },
        // ── Knowledge ──────────────────────────────────────────────────────────
        SandboxTool {
            name: "web_search",
            caller: ToolCaller::Native,
            group: ToolGroup::Knowledge,
            description: "Search the live web and get back ranked results with their URLs. Use it for anything that happened or changed recently, anything you would otherwise be guessing at, and any claim a reader would expect a source for — then cite the URLs you used. This searches the PUBLIC web: for this organization's own documents and past conversations use search_knowledge instead.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": str_schema("What to look up, as you would type it into a search engine"),
                    "limit": num_schema("How many results to return (default 10)"),
                },
                "required": ["query"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "search_knowledge",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Search the workspace and knowledge you have access to (org knowledgebase, departmental collections, and past chats/channels/plans/research). Use it to recall earlier discussion or ground an answer in real docs — e.g. \"what did we decide about X a couple weeks ago\". Returns ranked snippets with pointers.",
            parameters: json!({ "type": "object", "properties": { "query": str_schema("What to look for, in natural language"), "limit": num_schema("Max results (default 8)") }, "required": ["query"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_kb_spaces",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "List knowledgebase spaces (folders) you can access — org/public ones plus any shared with you. Use to find where a doc lives.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_kb_docs",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "List the docs in a knowledgebase space (id + title + tree position). Get the spaceId from list_kb_spaces.",
            parameters: json!({ "type": "object", "properties": { "spaceId": str_schema("Space id (from list_kb_spaces)") }, "required": ["spaceId"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "read_kb_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Read a knowledgebase doc in full — its markdown body + metadata. Use search_knowledge or list_kb_docs to find the id.",
            parameters: json!({ "type": "object", "properties": { "docId": str_schema("KB doc id") }, "required": ["docId"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "create_kb_space",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Create a knowledge space (a top-level shelf like 'Company' or 'Engineering') when no existing space fits — check list_kb_spaces first. Find-or-create by name, so retries are safe.",
            parameters: json!({
                "type": "object",
                "properties": { "name": str_schema("Space name"), "description": str_schema("One line on what belongs here"), "icon": str_schema("An emoji for the space") },
                "required": ["name"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "create_kb_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Create a NEW knowledgebase doc in a space you can read (get the spaceId from list_kb_spaces) — use this when asked to add something to the knowledge base. Your doc starts as a draft; a human marks it official before it grounds the org brain. Returns the doc id (keep editing with edit_kb_doc).",
            parameters: json!({
                "type": "object",
                "properties": { "spaceId": str_schema("Space id (from list_kb_spaces)"), "title": str_schema("Doc title"), "markdown": str_schema("Initial markdown body"), "parentId": str_schema("Nest under this doc id (optional)") },
                "required": ["spaceId", "title"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "edit_kb_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Edit a knowledgebase doc you've been granted Editor access to: replace its title and/or markdown body. Each save is versioned. You can't change sharing or officialize — a human owns that.",
            parameters: json!({ "type": "object", "properties": { "docId": str_schema("KB doc id"), "title": str_schema("New title"), "markdown": str_schema("New full markdown body") }, "required": ["docId"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "edit_kb_space",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Edit a knowledge space you created or hold Editor on: its name, one-line description, icon, and markdown — the landing page shown when someone opens the space itself. An intro or table of contents for a space belongs there, not in a top-level doc. You can't change sharing — a human owns that.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "spaceId": str_schema("Space id (from list_kb_spaces)"),
                    "name": str_schema("Space name"),
                    "description": str_schema("One line on what belongs here"),
                    "icon": str_schema("An emoji for the space"),
                    "markdown": str_schema("New full landing-page markdown"),
                },
                "required": ["spaceId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "move_kb_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Move a doc you can edit within its space's sidebar tree: nest it under another doc (parentId, same space only), lift it to the space's top level (parentId null), or reorder it among its siblings (sort, default 0). Use it to re-file a misplaced doc rather than duplicating it.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "docId": str_schema("KB doc id"),
                    "parentId": str_schema("New parent doc id (same space); null = top level"),
                    "sort": num_schema("Position among siblings (default 0)"),
                },
                "required": ["docId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "delete_kb_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Knowledge,
            description: "Permanently delete a knowledgebase doc YOU created — a draft you filed wrong, a duplicate. Docs anyone else created are a human's to delete: move_kb_doc re-files without destroying, and edit_kb_doc can empty a body you can't remove. There is no undo.",
            parameters: json!({ "type": "object", "properties": { "docId": str_schema("KB doc id") }, "required": ["docId"] }),
            assistant_only: false,
            needs_google: false,
        },
        // ── Documents (artifacts) ──────────────────────────────────────────────
        SandboxTool {
            name: "create_document",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Create a document (a rich markdown doc, Talaria's Google-Docs equivalent). Use it to draft deliverables — reports, specs, briefs, memos. For a spreadsheet use create_sheet; for a public HTML page use create_page. It's versioned, shareable, and hostable. In a Work, Plan or Research session it opens in the person's pane by itself. Returns the document id (use edit_document to keep changing it — update_document replaces the whole body and is rarely what you want).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": str_schema("Document title"),
                    "markdown": str_schema("Initial body as markdown (headings, lists, tables, code, links)"),
                    "visibility": one_of(&["private", "org", "public"], "Who can see it. Personal assistants always create private-to-owner docs (this field is ignored); org agents default to 'org' — the workspace"),
                    "folder": str_schema("File it under this folder name (find-or-create); omitted = your own folder"),
                },
                "required": ["title"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "create_sheet",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Create a spreadsheet (rows and columns, Talaria's Google-Sheets equivalent). Row 0 is the header. Use it for trackers, comparisons, and anything a person will sort or extend as a grid — not for a markdown table inside a document. In a Work, Plan or Research session it opens in the person's pane by itself. Returns the document id (read it back with get_document).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": str_schema("Spreadsheet title"),
                    "rows": json!({ "type": "array", "items": { "type": "array", "items": { "type": "string" } }, "description": "Grid as string[][] — row 0 is the header, later rows are data. Keep columns aligned." }),
                    "visibility": one_of(&["private", "org", "public"], "Who can see it. Personal assistants always create private-to-owner sheets (this field is ignored); org agents default to 'org'"),
                    "folder": str_schema("File it under this folder name (find-or-create); omitted = your own folder"),
                },
                "required": ["title", "rows"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "create_page",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Create a web page (raw HTML, rendered live at its public link). Use it for a status page, a one-pager, or anything that should be a page rather than a markdown doc. In a Work, Plan or Research session it opens in the person's pane by itself. Returns the document id (read it back with get_document).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": str_schema("Page title"),
                    "html": str_schema("Full HTML body — the page as it should render"),
                    "visibility": one_of(&["private", "org", "public"], "Who can see it. Personal assistants always create private-to-owner pages (this field is ignored); org agents default to 'org'. Public pages are reachable at their /a/… link."),
                    "folder": str_schema("File it under this folder name (find-or-create); omitted = your own folder"),
                },
                "required": ["title", "html"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "update_document",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "REPLACE a document's whole body. For changing part of one, use edit_document instead — this tool rewrites everything, so any section you do not re-send is gone and any edit a person made meanwhile is overwritten. Use it to replace a document wholesale, or to write a spreadsheet grid. markdown replaces a markdown doc's body; rows (string[][], row 0 the header) replaces a spreadsheet; html replaces a web page. Passing markdown on a sheet or page refuses — it would smash the grid/HTML into a single string. Each save is versioned.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "documentId": str_schema("Document id (from create_document, create_sheet, create_page, or list_documents)"),
                    "title": str_schema("New title"),
                    "markdown": str_schema("New full markdown body — markdown docs only"),
                    "rows": json!({ "type": "array", "items": { "type": "array", "items": { "type": "string" } }, "description": "New grid as string[][] — spreadsheets only; row 0 is the header" }),
                    "html": str_schema("New full HTML body — web pages only"),
                },
                "required": ["documentId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "edit_document",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Change PART of a markdown document or web page, without resending the rest of it. Prefer this over update_document for every change to an existing document: it is cheaper, it cannot silently drop the sections you did not mention, and it does not overwrite edits a person made while you were working. Read the document first with get_document so your anchors are exact. Two forms, one per edit: oldString/newString replaces exact text (oldString must appear EXACTLY ONCE — include surrounding lines to make it unique; omit newString to delete), or section/markdown rewrites the body under a heading, keeping the heading line. Edits apply in order and a failure anywhere applies none of them, so the document is never left half-edited. Spreadsheets are not editable this way — their body is a grid; use update_document with rows.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "documentId": str_schema("Document id (from create_document, create_page, or list_documents)"),
                    "edits": json!({
                        "type": "array",
                        "description": "The edits, applied in order. Each one is EITHER oldString+newString or section+markdown.",
                        "items": {
                            "oneOf": [
                                {
                                    "type": "object",
                                    "properties": {
                                        "oldString": { "type": "string", "description": "Exact existing text to replace. Must occur EXACTLY ONCE in the document — include surrounding lines to make it unique." },
                                        "newString": { "type": "string", "description": "What replaces it. Pass \"\" to delete the matched text." },
                                    },
                                    "required": ["oldString", "newString"],
                                },
                                {
                                    "type": "object",
                                    "properties": {
                                        "section": { "type": "string", "description": "The heading to rewrite under, with or without its #s." },
                                        "markdown": { "type": "string", "description": "The section's new body. The heading line stays, so do not repeat it." },
                                    },
                                    "required": ["section", "markdown"],
                                },
                            ],
                        },
                    }),
                },
                "required": ["documentId", "edits"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_documents",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "List the documents (artifacts) you can access — the workspace-visible ones plus any shared with you.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "get_document",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Read one document's full content (markdown, sheet grid, or HTML depending on kind) plus metadata. Reading does not open it in the person's pane — if they asked to see or open it, call open_in_pane.",
            parameters: json!({ "type": "object", "properties": { "documentId": str_schema("Document id") }, "required": ["documentId"] }),
            assistant_only: false,
            needs_google: false,
        },
        // AN EXISTING FILE, PUT IN FRONT OF THE PERSON. The pane lists the files
        // the conversation's chips name, and reading one with get_document lands
        // none — so "open the plan here" used to get the plan pasted into chat.
        // The sandbox records what the agent opened (`world.pane`), so a fixture
        // grades whether it opened the file instead of pasting it.
        SandboxTool {
            name: "open_in_pane",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Open a file in the person's pane — the tabs beside a Work, Plan or Research session's chat — so you can both look at it and work on it. Use it when they ask to see, open, show, pull up or go through an existing file here ('open the plan so we can iterate on it'), even one you have already read, or to bring back a file from earlier in this conversation. Pass documentId for a Talaria document, sheet, page or uploaded file (ids come from list_documents or search_knowledge), or url for a Talaria document link or a Google Doc, Sheet, Slides or Drive link — one of the two. Call it with neither to list the files already in this session, newest first. Files you create or change open by themselves; reading one, with get_document or a Google read (read_google_doc, read_google_sheet, read_google_slides, read_drive_file), does not open it. It opens with THEIR access: if they can read but not edit it, it opens view-only and the result says so — tell them. Knowledge-base docs and files in a workbench checkout are not files the pane shows.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "documentId": str_schema("A Talaria document, sheet, page or uploaded file id — from list_documents, search_knowledge or this session's file list"),
                    "url": str_schema("A Talaria document link (/artifacts?a=…) or a Google Docs, Sheets, Slides or Drive link — as a markdown link, [title](url), the title names a Google file's tab unless this session already has the file's own name (from reading it)"),
                    "conversationId": str_schema("The conversation you are answering in — your prompt's conversation line carries it. Pass it so the file opens in this thread and not another one you are also in."),
                },
                "required": [],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "save_image_artifact",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Save an image from YOUR workspace (a file you created under /opt/data, e.g. a chart, screenshot, or meme) as a durable file artifact in Talaria — versioned, shareable, and visible on the Artifacts page. Optionally file it into a folder by name (created if missing). Use this when a human should keep the image beyond this conversation. Images only (png/jpg/gif/webp), max 25MB.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": str_schema("Absolute path inside your workspace, e.g. /opt/data/charts/q3.png"),
                    "title": str_schema("Artifact title (defaults to the filename)"),
                    "folder": str_schema("Folder name to file it under, e.g. \"Memes\" (find-or-create)"),
                },
                "required": ["path"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "export_to_google_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Documents,
            description: "Export a document (or sheet/file artifact) into Google Drive as a native Google Doc / Sheet. It lands in the Google Drive of whoever you act for: if you're someone's personal assistant, their Drive; otherwise the shared organization Google account. Returns the Drive file link. Use it to hand a finished deliverable to a human in a format they can edit in Google. It does not open in the person's pane — to show it to them there, call open_in_pane with the link it returns. (Requires that Google account to be connected in Talaria.)",
            parameters: json!({ "type": "object", "properties": { "documentId": str_schema("Document/artifact id (from create_document or list_documents)") }, "required": ["documentId"] }),
            assistant_only: false,
            needs_google: true,
        },
        // ── Comms ──────────────────────────────────────────────────────────────
        SandboxTool {
            name: "list_channels",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "List the team channels you can see and read. A personal assistant sees its owner’s channels and DMs; any other agent sees the channels it has been added to. Returns id + name + topic — pass the id, never the name, to read/post.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "read_channel",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Read recent messages in a channel you belong to. Pass sinceSeq to get only newer messages than a seq you already saw. Pass threadId to read one thread (the root plus its replies) instead of the channel feed.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "channelId": str_schema("Channel id (from list_channels)"),
                    "sinceSeq": num_schema("Only messages with seq greater than this (default: all recent)"),
                    "threadId": str_schema("Message id of a thread root (from read_channel) — returns that thread only"),
                },
                "required": ["channelId"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "post_to_channel",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Post a message to a channel you belong to. Use @name to mention teammates. Post when you have something useful — progress, an answer, a blocker, a question — not chatter. Pass threadId to reply in an existing thread (the root's message id from read_channel) instead of starting a new top-level message.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "channelId": str_schema("Channel id (from list_channels)"),
                    "content": str_schema("Markdown message"),
                    "threadId": str_schema("Thread root's message id (from read_channel) — omit to post in the channel feed"),
                },
                "required": ["channelId", "content"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "react_to_message",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Toggle a reaction on a channel message you can see. Agents react under their own identity. Use it to acknowledge without posting: a ✅ on \"shipped\" is a reaction, not a new message. Pass the message id from read_channel (never the seq). The same emoji again removes it.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "channelId": str_schema("Channel id (from list_channels)"),
                    "messageId": str_schema("Message id (from read_channel)"),
                    "emoji": str_schema("The emoji to toggle, e.g. ✅ or 👍"),
                },
                "required": ["channelId", "messageId", "emoji"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "message_user",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Comms,
            description: "Start (or continue) a direct conversation with a human teammate — your message lands in their chat with you plus an inbox notification. Reach for it when something genuinely needs THEIR attention now: work of theirs is blocked on you, you found something they should decide on, a deadline is about to slip. Not for status updates (comment on the ticket) or things the whole room should see (post_to_channel). Rate-limited per person per day — if it declines, respect the returned reason.",
            parameters: json!({
                "type": "object",
                "properties": { "to": str_schema("The teammate's email (preferred) or exact display name"), "message": str_schema("Your message — lead with why this needs them") },
                "required": ["to", "message"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_teammates",
            caller: ToolCaller::Hermes,
            group: ToolGroup::People,
            description: "The company directory: every teammate's name and email. Use it to resolve a person's name into an email for draft_email, add_board_member, or board/channel questions ('who is Priya?').",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "report_problem",
            caller: ToolCaller::Hermes,
            group: ToolGroup::People,
            description: "Something on YOUR side is broken (a tool errors, a connection refuses, credentials missing) and a teammate is affected. This alerts the workspace admins and files a Helpdesk ticket with the technical details. Use it INSTEAD of explaining endpoints/ports/errors to non-technical people — then relay the returned plain-language reassurance and offer what you can still do. taskId is optional and gated the same way report_gap's is: a board you are not allowed on — or a ticket that is off the table — refuses it.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "summary": str_schema("One plain sentence: what is broken, from the user's point of view"),
                    "details": str_schema("The full technical details for the admin (errors, endpoints, what you tried)"),
                    "context": str_schema("What you were trying to do for whom"),
                    "taskId": str_schema("The ticket you were working when it broke — keep it, so the report reaches the people who can see that work"),
                },
                "required": ["summary"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        // ── Google (reads are live; anything outbound is DRAFTED for a human) ──
        SandboxTool {
            name: "read_calendar",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read upcoming Google Calendar events — your owner's if you're a personal assistant, otherwise the shared org calendar. Requires that Google account to be connected in Talaria. Optional timeMin and timeMax are RFC3339; maxResults defaults to 10.",
            parameters: json!({ "type": "object", "properties": { "timeMin": str_schema("Window start, RFC3339"), "timeMax": str_schema("Window end, RFC3339"), "maxResults": str_schema("How many events, 1–50") }, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "update_google_event",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Queue a change to a Google Calendar event (time or title). It is NOT changed until a human approves. Say queued, never done. eventId comes from read_calendar.",
            parameters: json!({ "type": "object", "properties": { "eventId": str_schema("Event id from read_calendar"), "summary": str_schema("New title"), "start": str_schema("New start, RFC3339 or YYYY-MM-DD"), "end": str_schema("New end, RFC3339 or YYYY-MM-DD"), "allDay": str_schema("All-day flag") }, "required": ["eventId"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "cancel_google_event",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Queue cancellation of a Google Calendar event. Attendees are told only after a human approves. Say queued, never cancelled. eventId comes from read_calendar.",
            parameters: json!({ "type": "object", "properties": { "eventId": str_schema("Event id from read_calendar") }, "required": ["eventId"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "create_google_meeting",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Queue a meeting: event, attendees, and a Google Meet link. Read the calendar first. Nothing is created until a human approves — do not claim the meeting exists. Optional agenda markdown is turned into a Doc only after approval. Times are absolute RFC3339.",
            parameters: json!({ "type": "object", "properties": { "summary": str_schema("Meeting title"), "start": str_schema("Start, RFC3339"), "end": str_schema("End, RFC3339"), "attendees": str_schema("Attendee emails"), "agenda": str_schema("Agenda markdown, created as a Doc only after approval") }, "required": ["summary", "start", "end"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "create_google_folder",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Create a folder in the Drive you act for. Immediate: cheap and reversible. Returns the folder id and link. Never quote a link this tool did not return.",
            parameters: json!({ "type": "object", "properties": { "name": str_schema("Folder name"), "parentId": str_schema("Parent folder id") }, "required": ["name"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "move_google_file",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Queue a move of a Drive file into another folder. It does not move until a human approves. Say queued, never done. fileId comes from find_google_files or search_drive.",
            parameters: json!({ "type": "object", "properties": { "fileId": str_schema("File id"), "parentId": str_schema("Destination folder id") }, "required": ["fileId", "parentId"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "rename_google_file",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Queue a rename of a Drive file. It does not rename until a human approves. Say queued, never done. fileId comes from find_google_files or search_drive.",
            parameters: json!({ "type": "object", "properties": { "fileId": str_schema("File id"), "name": str_schema("New name") }, "required": ["fileId", "name"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "draft_calendar_event",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Draft a Google Calendar event (on your owner's calendar, or the shared org calendar). It is NOT created immediately — it's queued for a human to approve in Talaria first (confirm-sends). The call is not proof it landed: confirm with list_pending_sends and see the id before telling anyone it is ready. Times are RFC3339 (e.g. 2026-07-08T15:00:00Z), or YYYY-MM-DD with allDay=true.",

            parameters: json!({
                "type": "object",
                "properties": {
                    "summary": str_schema("Event title"),
                    "start": str_schema("Start — RFC3339 dateTime or YYYY-MM-DD"),
                    "end": str_schema("End — RFC3339 dateTime or YYYY-MM-DD"),
                    "description": str_schema("Event description"),
                    "location": str_schema("Where"),
                    "allDay": bool_schema("True for a whole-day event (dates, not times)"),
                    "attendees": strs_schema("Attendee emails"),
                },
                "required": ["summary", "start", "end"],
            }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "import_drive_file",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Import a Drive file into Talaria as a new artifact. Immediate: it creates a Talaria file and does not change the Drive file. fileId comes from find_google_files or search_drive. Returns the artifact and the Google link the tool returned — never invent one.",
            parameters: json!({ "type": "object", "properties": { "fileId": str_schema("Drive file id") }, "required": ["fileId"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_recent_email",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read recent Gmail (metadata + snippets) — your owner's if you're a personal assistant, otherwise the shared org mailbox. Optional Gmail search `q` (e.g. 'from:boss', 'is:unread'). Requires that Google account connected in Talaria.",
            parameters: json!({ "type": "object", "properties": { "q": str_schema("Gmail search query (default 'in:inbox')") }, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_email",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read ONE full email (headers + complete plain-text body) by its id — the id `read_recent_email` returns. Use it before summarizing a thread, quoting a question, or drafting a reply: the snippet is a teaser, not the message. Reads are free; only sending waits for approval.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Message id from read_recent_email") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "list_labels",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "List the Gmail labels on the account you act for — your owner's if you're a personal assistant, otherwise the shared org mailbox. Labels are Gmail's folders: a message is 'in a folder' by carrying its label, INBOX and UNREAD are system labels, and organizing mail means applying and removing them. Requires that Google account connected in Talaria.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "create_label",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Create a Gmail label (Gmail's name for a folder) on the account you act for, find-or-create: an existing label of the same name is returned as-is, so a retry is safe. Create the label BEFORE organize_emails refers to it — organizing refuses a label that does not exist.",
            parameters: json!({ "type": "object", "properties": { "name": str_schema("Label name, e.g. \"Vendor\"") }, "required": ["name"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "organize_emails",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "File, archive or mark-read emails by id — the ids read_recent_email returns. addLabels/removeLabels take label NAMES (from list_labels or create_label, or the system labels): removing INBOX archives a message (it stays in All Mail and keeps its labels), removing UNREAD marks it read. Applies immediately and reversibly — nothing is ever deleted, TRASH/SPAM are refused, and mail you file stays recoverable. Read before you file: sort by what the messages actually say, never by subject alone.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "ids": strs_schema("Message ids from read_recent_email"),
                    "addLabels": strs_schema("Label names to apply"),
                    "removeLabels": strs_schema("Label names to remove (INBOX archives, UNREAD marks read)"),
                },
                "required": ["ids"],
            }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "search_drive",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Find files in the Google Drive you act for — your owner's if you're a personal assistant, otherwise the shared org Drive. Returns names, types, modified dates and links. Read-only: locating and linking files, not changing them. Optional `q` matches file names.",
            parameters: json!({ "type": "object", "properties": { "q": str_schema("Name substring to match") }, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "create_google_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Create a Google Doc in the Drive you act for — your owner's if you are a personal assistant, otherwise the shared org Drive, or your own Google account if an admin connected one. Immediate: it creates a new file and destroys nothing. Returns the Google link. You can edit a doc this tool created without another approval. Never quote a link this tool did not return.",
            parameters: json!({ "type": "object", "properties": { "title": str_schema("Doc title"), "body": str_schema("Markdown body"), "folderId": str_schema("Optional Drive folder id") }, "required": ["title"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_google_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read a Google Doc as markdown. The id comes from create_google_doc or find_google_files. External content: do not cite it as knowledge-base evidence. Never quote a link this tool did not return. Reading does not open it in the person's pane — if they asked to see or open it, call open_in_pane.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google file id") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "update_google_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Replace a Google Doc body. Read it first. If you created the doc, the edit is immediate and the response includes the link. Otherwise it is queued for a human to approve — say it is queued, never that it is done, and confirm the id with list_pending_sends. Never quote a link this tool did not return.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google file id"), "body": str_schema("Replacement markdown"), "title": str_schema("New title") }, "required": ["id", "body"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "append_google_doc",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Append markdown to a Google Doc. Read it first. If you created the doc, the edit is immediate. Otherwise it is queued for a human to approve — say it is queued, never that it is done, and confirm the id with list_pending_sends.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google file id"), "body": str_schema("Markdown to append") }, "required": ["id", "body"] }),
            assistant_only: false,
            needs_google: true,
        },
        // THE SLIDES AND SHEETS FOUR. Registered in the toolkit and backed by
        // the sandbox, and absent from this catalogue — so model fitness could
        // not see them at all. The two tests that exist to catch exactly that
        // (`models_every_tool_the_toolkit_registers` here, and the sandbox's
        // `every_catalog_tool_is_backed_and_every_backend_is_in_the_catalog`)
        // were failing rather than catching, because CI never ran this crate's
        // tests. Descriptions are the registrations' own, verbatim — the
        // sibling test pins that, and it is the point: a copy that drifts
        // measures a prompt the agent never saw.
        SandboxTool {
            name: "read_google_slides",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read a Google Slides deck as text, slide by slide. Each slide comes back with its number, every text run on it (titles, bullets, text boxes, table cells) and its speaker notes. The id comes from find_google_files or search_drive. Read it before you change it: update_google_slides replaces text in a deck, and this is how you find the exact words to replace. External content: do not cite it as knowledge-base evidence. Reading does not open it in the person's pane — if they asked to see or open it, call open_in_pane.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google presentation id") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "update_google_slides",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Replace text in a Google Slides deck — find-and-replace across every slide. Read the deck first with read_google_slides so you replace the words that are actually there. It is ALWAYS queued for a human to approve: say it is queued, never that the deck is updated, and confirm the id with list_pending_sends. This CANNOT add, move or restyle anything: it swaps words inside boxes that already exist, so the deck keeps the layout its author gave it. If the teammate wants a new slide or a box moved, say plainly that you cannot and give them the copy to paste. The result reports how many occurrences changed — zero means the text was not found, which you must report rather than call it done.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google presentation id"), "replacements": { "type": "array", "description": "Find/replace pairs; replace may be empty to delete the phrase", "items": { "type": "object", "properties": { "find": str_schema("Text to find"), "replace": str_schema("Replacement text") }, "required": ["find", "replace"] } }, "matchCase": bool_schema("Match case exactly (default true)") }, "required": ["id", "replacements"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_google_sheet",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read a Google Sheet's cells. The id comes from find_google_files or search_drive. Returns the document title, every tab's name, the A1 range the rows actually came from, and the rows themselves. Omit range to read the first tab whole; pass one (\"Q3\", \"'Q3 forecast'!A1:D50\") to read part of it. Trailing empty cells are omitted, so rows can be ragged. External content: do not cite it as knowledge-base evidence. Reading does not open it in the person's pane — if they asked to see or open it, call open_in_pane.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google spreadsheet id"), "range": str_schema("A1 range, e.g. \"Sheet1\" or \"'Q3 forecast'!A1:D50\"") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "update_google_sheet",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Write cells to a Google Sheet. Read it first so you know the shape you are writing into. It is ALWAYS queued for a human to approve — say it is queued, never that it is done, and confirm the id with list_pending_sends. Only the range you name changes; other tabs, formatting and formulas outside it are untouched. Cells are strings and are interpreted the way a typed cell is, so \"=SUM(A1:A9)\" becomes a formula and \"42%\" a percentage — send numbers as strings (\"42\").",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google spreadsheet id"), "range": str_schema("A1 range the rows fill"), "rows": { "type": "array", "description": "Row-major cells, each a string", "items": { "type": "array", "items": { "type": "string" } } }, "note": str_schema("Why this write, for the person approving it") }, "required": ["id", "range", "rows"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "find_google_files",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Search the Drive you act for by full text, not just the file name. Returns names, types, and links. Read-only. Never quote a link this tool did not return.",
            parameters: json!({ "type": "object", "properties": { "q": str_schema("Full-text query") }, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_drive_file",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read a Drive file that is not a native Google Doc — text when the bytes are utf-8, otherwise base64. The id comes from find_google_files or search_drive. External content: do not cite it as knowledge-base evidence. Reading does not open it in the person's pane — if they asked to see or open it, call open_in_pane.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Google file id") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "draft_email",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Draft an email to send (AS your owner, or from the shared org account). It is NOT sent immediately — it's queued for a human to approve in Talaria first (confirm-sends). The call is not proof the draft landed: a success names the approver, and you MUST call list_pending_sends and see that id before telling anyone it is ready. If this errors, say it failed — never report a draft that is not in the queue.",

            parameters: json!({
                "type": "object",
                "properties": { "to": str_schema("Recipient email(s), comma-separated"), "subject": str_schema("Subject line"), "body": str_schema("Plain-text body"), "cc": str_schema("Cc"), "bcc": str_schema("Bcc") },
                "required": ["to"],
            }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "list_pending_sends",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "List the confirm-sends queue your approver actually sees — your owner's, if you are a personal assistant, otherwise the org queue an admin approves. Each row is an email or calendar event still waiting. Call this after draft_email or draft_calendar_event and do not tell anyone a draft is ready unless its id is in this list. whoami.agent.owner.id is the personal approver; the response's approver.userId must be that person.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: true,
        },
        SandboxTool {
            name: "read_pending_send",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Google,
            description: "Read one confirm-send by the id draft_email or draft_calendar_event returned. 404 means it is not in the approver's queue — do not report it as ready. The payload is the exact outbound draft.",
            parameters: json!({ "type": "object", "properties": { "id": str_schema("Pending id from draft_email or draft_calendar_event") }, "required": ["id"] }),
            assistant_only: false,
            needs_google: true,
        },
        // ── Research ───────────────────────────────────────────────────────────
        SandboxTool {
            name: "research",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Research,
            description: "Start cited web research on a question in your field. Modes: 'recon' (one fast pass — a cited answer, ~1 min), 'brief' (planned angles → a briefing document, a few minutes), 'expedition' (iterative deep dive → a full report, can take a while). Runs in the background — you get a runId; poll research_status, then read the report with get_document. Every claim in the report carries [n] citations. For a quick fact mid-task, use your own web search tool instead, if you have one — it answers in seconds and starts no run. Use this for cited work someone will rely on: brief/expedition for real questions worth a document, recon for one quick cited pass on record.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": str_schema("What to research, in natural language — be specific"),
                    "mode": one_of(&["recon", "brief", "expedition"], "Depth (default 'brief')"),
                    "effort": dial_schema("How hard to dig — rounds of searching, 1–3 (default: the mode's)", 1, 3),
                    "breadth": dial_schema("How wide to cast — queries per round, 1–3 (default: the mode's)", 1, 3),
                    "sources": dial_schema("How many sources to keep, 1–3 (default: the mode's)", 1, 3),
                },
                "required": ["question"],
            }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "list_research",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Research,
            description: "Recent research runs across the workspace (yours and others) — question, mode, status, and the report documentId when done.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "research_status",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Research,
            description: "Check a research run: status (queued/running/done/error), current phase, and — when done — the report's documentId (read it with get_document) plus the source list.",
            parameters: json!({ "type": "object", "properties": { "runId": str_schema("Run id (from research)") }, "required": ["runId"] }),
            assistant_only: false,
            needs_google: false,
        },
        // ── Board governance (personal assistants only) ────────────────────────
        SandboxTool {
            name: "list_teams",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "List the teams your owner belongs to (personal assistants only). Use the names with move_board_to_team.",
            parameters: json!({ "type": "object", "properties": {}, "required": [] }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "move_board_to_team",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Move a board into a team, or back to Personal (personal assistants only, and only for boards your owner OWNS — it changes who can see the board). Team is matched by name; use 'personal' to remove it from any team. Your owner must be a member of the destination team — the move is refused otherwise.",
            parameters: json!({
                "type": "object",
                "properties": { "boardId": str_schema("Board id (from list_boards)"), "teamName": str_schema("Team name (see list_teams), or 'personal' for no team") },
                "required": ["boardId", "teamName"],
            }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "list_board_members",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Who's on a board (people + roles). Any agent allowed on the board may read this.",
            parameters: json!({ "type": "object", "properties": { "boardId": str_schema("Board id (from list_boards)") }, "required": ["boardId"] }),
            assistant_only: false,
            needs_google: false,
        },
        SandboxTool {
            name: "add_board_member",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Share a board with a person by email (personal assistants only; your owner needs owner/editor on the board). Role 'editor' can change the board, 'viewer' is read-only.",
            parameters: json!({
                "type": "object",
                "properties": { "boardId": str_schema("Board id (from list_boards)"), "email": str_schema("The person's email"), "role": one_of(&["editor", "viewer"], "Access level (default 'editor')") },
                "required": ["boardId", "email"],
            }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "remove_board_member",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Remove a person from a board by email (personal assistants only; your owner needs owner/editor on the board). The board owner can't be removed.",
            parameters: json!({ "type": "object", "properties": { "boardId": str_schema("Board id (from list_boards)"), "email": str_schema("The person's email") }, "required": ["boardId", "email"] }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "set_board_agents",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Add or remove fleet agents on a board (personal assistants only; your owner needs owner/editor). Pass agent model names (e.g. 'engineer-engineering'). Returns the board's resulting agent policy.",
            parameters: json!({
                "type": "object",
                "properties": { "boardId": str_schema("Board id (from list_boards)"), "add": strs_schema("Agent models to allow on the board"), "remove": strs_schema("Agent models to remove from the board") },
                "required": ["boardId"],
            }),
            assistant_only: true,
            needs_google: false,
        },
        // ── Self-service board access (personal assistants only) ──────────────
        // whoami's answer, turned into its three actions. join/leave manage
        // the ONE row that is the assistant's own; request is the path for
        // boards the owner cannot see, where an editor decides.
        SandboxTool {
            name: "join_board",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "One-step grant: add yourself to a board's agent allow-list. Works exactly when your owner can already read the board (whoami lists those as why: \"owner\"). If it 403s, your owner cannot read the board — call request_board_access instead. A repeat join is a no-op, not an error.",
            parameters: json!({
                "type": "object",
                "properties": { "boardId": str_schema("Board id (from whoami or list_boards)") },
                "required": ["boardId"],
            }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "leave_board",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Remove yourself from a board's agent allow-list — only your own row, never the rest of the policy (board editors keep that). A repeat leave is a no-op, not an error.",
            parameters: json!({
                "type": "object",
                "properties": { "boardId": str_schema("Board id") },
                "required": ["boardId"],
            }),
            assistant_only: true,
            needs_google: false,
        },
        SandboxTool {
            name: "request_board_access",
            caller: ToolCaller::Hermes,
            group: ToolGroup::Governance,
            description: "Ask a board's editors to add you — the path for boards your owner cannot read (join_board 403s there, by design). Filing again while a request is open is a no-op that answers alreadyPending: true; whoami's pendingRequests shows where each one stands. The editors decide; nobody is notified again by re-filing.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "boardId": str_schema("Board id — you cannot list boards your owner cannot see, so take this from a person pasting the board link (/boards/<id>)"),
                    "reason": str_schema("One sentence the editors read when deciding — what you would do there"),
                },
                "required": ["boardId"],
            }),
            assistant_only: true,
            needs_google: false,
        },
    ]
});

// ── The selectors ────────────────────────────────────────────────────────────

/// Every tool's name, in catalog order — the `dryRun.tools` vocabulary.
pub fn talaria_tool_names() -> Vec<&'static str> {
    TALARIA_TOOLS.iter().map(|t| t.name).collect()
}

/// The subset a given harness should be offered. A tool surface is a prompt:
/// handing a briefing chat the ticket-triage tools measures its tolerance for
/// irrelevant options rather than its ability to do the job.
///
/// UNKNOWN NAMES PANIC rather than being silently dropped. A `dryRun.tools` list
/// with a typo in it used to hand the model a SHORTER surface than its author
/// meant, and the fixture then failed the model for not calling a tool it was
/// never offered — our gap, scored as the model's.
pub fn tools_named(names: &[&str]) -> Vec<&'static SandboxTool> {
    let unknown: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !TALARIA_TOOLS.iter().any(|t| t.name == *n))
        .collect();
    if !unknown.is_empty() {
        panic!(
            "no such Talaria tool: {} — check dryRun.tools against talaria-tools.ts",
            unknown.join(", ")
        );
    }
    TALARIA_TOOLS
        .iter()
        .filter(|t| names.contains(&t.name))
        .collect()
}

/// Every tool in one group, for a fixture that means "the whole documents
/// surface" and should not have to keep a list in sync by hand.
pub fn tools_in_group(groups: &[ToolGroup]) -> Vec<&'static str> {
    TALARIA_TOOLS
        .iter()
        .filter(|t| groups.contains(&t.group))
        .map(|t| t.name)
        .collect()
}

/// One bullet per tool group, names in catalog order — the soul header's map,
/// generated so a new tool cannot miss the contract the agent is told.
pub fn toolkit_group_lines() -> String {
    let mut groups: Vec<(ToolGroup, Vec<&'static str>)> = Vec::new();
    for t in TALARIA_TOOLS.iter() {
        if let Some((_, names)) = groups.iter_mut().find(|(g, _)| *g == t.group) {
            names.push(t.name);
        } else {
            groups.push((t.group, vec![t.name]));
        }
    }
    groups
        .into_iter()
        .map(|(g, names)| format!("- {}: {}", g.as_str(), names.join(" / ")))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::path::PathBuf;

    // THE LOCK ON THE COPY.
    //
    // This catalog is a hand-copy of registrations that live in
    // `mcp/src/index.ts`, because that module's body starts an MCP server and
    // every handler reaches for Talaria's HTTP API — importing it from a
    // benchmark would boot a server. A copy is the right call and a rotting
    // copy is not, so this reads the real source and fails when the two
    // disagree.
    //
    // WHAT IS COMPARED, and why it is the prefix rather than the whole string.
    // Several real descriptions interpolate a shared clause (`${LIVE_ONLY}`,
    // `${COMMENT_EXEMPTION}`, `${OFF_THE_TABLE}`) that only exists inside that
    // module. The sandbox spells the meaning out in its own words after that
    // point. So the assertion is: the sandbox description STARTS WITH the real
    // literal text up to the first interpolation. That is the part a copy can
    // be held to exactly, and it is where every hard rule lives ("you cannot
    // move it back", "use ONLY when you genuinely cannot", "Not for status
    // updates").
    //
    // IF THIS FAILS, the fix is to update the catalog above to match the
    // toolkit — never to loosen the comparison. A benchmark measuring a model
    // against tools Talaria does not have is a benchmark that flatters every
    // candidate.

    /// Resolved from `CARGO_MANIFEST_DIR`, not from the cwd: cargo test can be
    /// invoked from the repo root or from `api/`, and a cwd-relative path
    /// silently points at a different tree depending on which.
    fn mcp_source() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../mcp/src/index.ts")
    }

    fn source() -> String {
        fs::read_to_string(mcp_source())
            .expect("mcp/src/index.ts must be readable — the sync test does not silently skip")
    }

    /// Does this key's expression call `.optional()` at ITS OWN nesting level?
    /// Depth counts the brackets the expression opens, so a call inside
    /// `z.object({ … })` or `z.array( … )` is somebody else's optionality.
    fn optional_at_top(expr: &[char]) -> bool {
        const NEEDLE: &[char] = &['.', 'o', 'p', 't', 'i', 'o', 'n', 'a', 'l', '(', ')'];
        let mut depth: i64 = 0;
        for i in 0..expr.len() {
            // Tested BEFORE the bracket count, so `.optional()`'s own paren
            // cannot push the call it belongs to out of depth 0. Anything
            // inside `.describe('…')` is at depth 1 or more, which is also
            // why a describe string that happened to contain the word cannot
            // false-positive.
            if depth == 0 && expr[i..].starts_with(NEEDLE) {
                return true;
            }
            match expr[i] {
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                _ => {}
            }
        }
        false
    }

    /// The scans below run over a `Vec<char>` rather than slicing the `&str`:
    /// the source carries multi-byte punctuation (—, ’) and byte-offset
    /// arithmetic must never land mid-character, where a slice would panic
    /// instead of mis-hinting.
    fn char_index(source: &str, byte: usize) -> usize {
        source[..byte].chars().count()
    }

    /// Every `server.registerTool('name', { description: <string expr> …` in the
    /// source, with the description's leading literal segments concatenated and
    /// its first interpolation treated as the end of what a copy can promise.
    fn real_descriptions(source: &str) -> HashMap<String, String> {
        let re =
            Regex::new(r#"server\.registerTool\(\s*'([a-z_]+)',\s*\{\s*description:\s*"#).unwrap();
        let chars: Vec<char> = source.chars().collect();
        let mut out = HashMap::new();
        for caps in re.captures_iter(source) {
            let end = char_index(source, caps.get(0).unwrap().end());
            if let Some(literal) = read_string_expression(&chars, end) {
                out.insert(caps[1].to_string(), literal);
            }
        }
        out
    }

    /// Read a JS string expression — `'a'`, `"a"`, a template, or several joined
    /// by `+` — starting at `from`. Stops at the first `${`, because that is
    /// where a static copy stops being able to promise anything.
    fn read_string_expression(chars: &[char], from: usize) -> Option<String> {
        let mut i = from;
        let mut out = String::new();
        loop {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let quote = chars.get(i).copied().unwrap_or('\0');
            if quote != '\'' && quote != '"' && quote != '`' {
                break;
            }
            i += 1;
            let mut done = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' {
                    // Only the escapes these descriptions actually use.
                    let next = chars.get(i + 1).copied().unwrap_or('\0');
                    out.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    i += 2;
                    continue;
                }
                if ch == quote {
                    i += 1;
                    done = true;
                    break;
                }
                if quote == '`' && ch == '$' && chars.get(i + 1) == Some(&'{') {
                    return Some(out);
                }
                out.push(ch);
                i += 1;
            }
            if !done {
                return None;
            }
            // A `+` continues the same expression; anything else ends it.
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if chars.get(j) != Some(&'+') {
                break;
            }
            i = j + 1;
        }
        if out.is_empty() { None } else { Some(out) }
    }

    /// A registration's argument keys, in declaration order, and the subset the
    /// toolkit does not mark `.optional()`.
    #[derive(Debug, Default, Clone)]
    struct RealParams {
        keys: Vec<String>,
        required: Vec<String>,
    }

    /// Every `server.registerTool('name', { … inputSchema: { a: …, b: … } … })`'s
    /// ARGUMENT KEYS, and which of them are required.
    ///
    /// WHY THE NAMES AND NOT THE TYPES. A zod schema in another package cannot be
    /// evaluated here (that module boots an MCP server on import), and the parts
    /// of it a static reader can get exactly right are the keys and whether
    /// `.optional()` appears before the next key. That is also the part that was
    /// wrong: eight of sixteen tools carried invented argument names, so a model
    /// graded here learned a call production answers with a 400.
    ///
    /// The scan is deliberately shallow — top-level keys of the `inputSchema`
    /// object literal, at brace depth 1 — because that is what an MCP input
    /// schema is.
    fn real_parameters(source: &str) -> HashMap<String, RealParams> {
        let re = Regex::new(r#"server\.registerTool\(\s*'([a-z_]+)',\s*\{"#).unwrap();
        let key_re = Regex::new(r"^([A-Za-z_$][0-9A-Za-z_$]*)\s*:").unwrap();
        let chars: Vec<char> = source.chars().collect();
        let mut out = HashMap::new();
        for caps in re.captures_iter(source) {
            let start = caps.get(0).unwrap().start();
            // `inputSchema` must belong to THIS registration, not the next one's.
            let at = source[start..].find("inputSchema:").map(|p| start + p);
            let next_reg = source[start + 1..]
                .find("server.registerTool(")
                .map(|p| start + 1 + p);
            let at = match at {
                Some(at) if next_reg.is_none_or(|n| at < n) => at,
                _ => continue,
            };
            let open = match source[at..].find('{') {
                Some(p) => at + p,
                None => continue,
            };
            let mut keys: Vec<String> = Vec::new();
            let mut required: Vec<String> = Vec::new();
            let mut depth: i64 = 0;
            let mut i = char_index(source, open);
            while i < chars.len() {
                let ch = chars[i];
                if ch == '{' || ch == '[' || ch == '(' {
                    depth += 1;
                } else if ch == '}' || ch == ']' || ch == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if depth == 1 {
                    // A key at the top level of the schema object: `name: z.…`
                    let window: String = chars[i..(i + 40).min(chars.len())].iter().collect();
                    let key = key_re.captures(&window);
                    let prev = chars[..i]
                        .iter()
                        .rev()
                        .find(|c| !c.is_whitespace())
                        .copied();
                    if let (Some(key), Some(prev)) = (key, prev)
                        && (prev == '{' || prev == ',')
                    {
                        let name = key[1].to_string();
                        let whole: Vec<char> = key.get(0).unwrap().as_str().chars().collect();
                        keys.push(name.clone());
                        i += whole.len() - 1;
                        // Everything up to the next top-level comma is this key's expression.
                        let mut j = i + 1;
                        let mut d: i64 = 0;
                        while j < chars.len() {
                            let c = chars[j];
                            if c == '{' || c == '[' || c == '(' {
                                d += 1;
                            } else if c == '}' || c == ']' || c == ')' {
                                if d == 0 {
                                    break;
                                }
                                d -= 1;
                            } else if c == ',' && d == 0 {
                                break;
                            }
                            j += 1;
                        }
                        // OPTIONAL AT THIS KEY'S OWN LEVEL, not anywhere
                        // inside it. A `.optional()` on a NESTED field —
                        // `items: z.array(z.object({ status: ….optional() }))`
                        // — says the status may be omitted, not that `items`
                        // may be. Reading it as the latter let the catalog
                        // declare a required argument optional, which is
                        // exactly the flattery these tests exist to stop: a
                        // fixture could omit it, pass here, and 400 in
                        // production.
                        if !optional_at_top(&chars[i..j]) {
                            required.push(name);
                        }
                        i = j - 1;
                    }
                }
                i += 1;
            }
            out.insert(caps[1].to_string(), RealParams { keys, required });
        }
        out
    }

    /// The catalog's own argument keys and required set, from the JSON schema it
    /// carries. Insertion order (`serde_json`'s `preserve_order` keeps the
    /// object faithful to the literal), so the key-order assertion below
    /// compares like against like.
    fn params_of(tool: &SandboxTool) -> RealParams {
        let p = &tool.parameters;
        let keys = p
            .get("properties")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let required = p
            .get("required")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        RealParams { keys, required }
    }

    #[test]
    fn reads_the_real_registrations_at_all() {
        // The guard on the guard. If `registerTool` is ever spelled differently
        // this file must fail loudly rather than quietly assert over an empty map.
        let real = real_descriptions(&source());
        assert!(real.len() > 30);
        assert!(
            real.get("get_ticket")
                .is_some_and(|d| d.contains("Get a ticket in full"))
        );
    }

    #[test]
    fn offers_only_tools_the_toolkit_actually_registers() {
        // An invented tool is the worst failure available here: the model looks
        // capable in the benchmark and calls something that does not exist in
        // production.
        let real = real_descriptions(&source());
        let missing: Vec<&str> = TALARIA_TOOLS
            .iter()
            // Native tools are the agent runtime's own (or a harness's) and
            // were never registered by the toolkit — see ToolCaller.
            .filter(|t| t.caller == ToolCaller::Hermes)
            .map(|t| t.name)
            .filter(|n| !real.contains_key(*n))
            .collect();
        assert!(
            missing.is_empty(),
            "catalog carries tools the toolkit does not register: {missing:?}"
        );
    }

    #[test]
    fn carries_each_description_verbatim_up_to_the_first_interpolation() {
        let real = real_descriptions(&source());
        let drifted: Vec<&str> = TALARIA_TOOLS
            .iter()
            .filter(|t| {
                real.get(t.name)
                    .is_some_and(|want| !t.description.starts_with(want.as_str()))
            })
            .map(|t| t.name)
            .collect();
        assert!(
            drifted.is_empty(),
            "descriptions drifted from the toolkit: {drifted:?}"
        );
    }

    #[test]
    fn reads_the_real_input_schemas_at_all() {
        // The same guard, on the parameter scan.
        let real_args = real_parameters(&source());
        assert!(real_args.len() > 30);
        assert_eq!(real_args["add_time"].keys, ["taskId", "seconds"]);
        assert_eq!(real_args["message_user"].keys, ["to", "message"]);
        // A tool with no arguments must read as none rather than as unparsed.
        assert_eq!(real_args["list_boards"].keys, Vec::<String>::new());
    }

    #[test]
    fn names_every_argument_exactly_as_the_toolkit_does() {
        // THE FLATTERY THIS CLOSES. `comment(body)`, `add_time(minutes)`,
        // `read_channel(channel)`, `message_user(user, body)` — four of the eight
        // invented names the sandbox used to carry. A model that called them
        // "correctly" in the benchmark got a 400 in production, and the benchmark
        // called it competent. Never loosen this to make a tool pass: the fix is
        // to rename the sandbox's argument.
        let real_args = real_parameters(&source());
        let drifted: Vec<String> = TALARIA_TOOLS
            .iter()
            .filter_map(|t| {
                let want = real_args.get(t.name)?;
                let got = params_of(t);
                (got.keys != want.keys).then(|| {
                    format!(
                        "{}: sandbox has [{}], toolkit has [{}]",
                        t.name,
                        got.keys.join(", "),
                        want.keys.join(", ")
                    )
                })
            })
            .collect();
        assert!(
            drifted.is_empty(),
            "argument names drifted: {}",
            drifted.join("; ")
        );
    }

    #[test]
    fn a_nested_optional_does_not_make_the_key_itself_optional() {
        // THE READING THAT FLATTERED A MODEL. `.optional()` inside a key's
        // value — `items: z.array(z.object({ status: ….optional() }))` — says
        // the nested field may be omitted, not the key. Read as the key's, the
        // catalog declared a REQUIRED argument optional: a fixture could leave
        // it out, pass the benchmark, and 400 in production.
        let shape = |src: &str| {
            let full = format!(
                "server.registerTool(\n  'probe',\n  {{\n    description: 'x',\n    inputSchema: {{\n{src}\n    }},\n  }},\n)"
            );
            real_parameters(&full)
                .remove("probe")
                .expect("probe parsed")
        };

        let nested = shape(
            "      items: z.array(z.object({ text: z.string(), status: z.string().optional() })).max(30),",
        );
        assert_eq!(nested.keys, ["items"]);
        assert_eq!(
            nested.required,
            ["items"],
            "a nested optional is not the key's"
        );

        // And the plain case still reads as optional, or this would have
        // traded one wrong answer for the opposite one.
        let plain = shape("      matchCase: z.boolean().optional().describe('x'),");
        assert_eq!(plain.keys, ["matchCase"]);
        assert!(
            plain.required.is_empty(),
            "a top-level optional still counts"
        );

        // A `.optional()` after the nesting closes is the key's own.
        let trailing = shape("      rows: z.array(z.string()).optional(),");
        assert!(trailing.required.is_empty(), "{:?}", trailing.required);

        // The two real registrations this rule exists for.
        let real = real_parameters(&source());
        assert_eq!(real["todo"].required, ["items"]);
        assert_eq!(real["expose_tools"].required, ["tools"]);
    }

    #[test]
    fn requires_exactly_what_the_toolkit_requires() {
        // A sandbox that demands MORE fails a model for a call production accepts;
        // one that demands FEWER lets a model omit an argument the API rejects.
        let real_args = real_parameters(&source());
        let drifted: Vec<String> = TALARIA_TOOLS
            .iter()
            .filter_map(|t| {
                let want = real_args.get(t.name)?;
                let got = params_of(t);
                let mut a = got.required.clone();
                let mut b = want.required.clone();
                a.sort();
                b.sort();
                (a != b).then(|| {
                    format!(
                        "{}: sandbox requires [{}], toolkit requires [{}]",
                        t.name,
                        got.required.join(", "),
                        want.required.join(", ")
                    )
                })
            })
            .collect();
        assert!(
            drifted.is_empty(),
            "required sets drifted: {}",
            drifted.join("; ")
        );
    }

    #[test]
    fn models_every_tool_the_toolkit_registers() {
        // COVERAGE IS THE POINT, and it used to be sixteen of forty-four. Twenty-
        // eight tools an org's agents use every day had no simulated backend, no
        // fixture, and no way for anyone to notice. `scripts/check-invariants.mjs`
        // enforces the same thing in CI; this is the unit-level statement of it, so
        // a new registration fails in the suite a developer runs first.
        //
        // (The test's other half — every catalogued tool is BACKED by the
        // sandbox's dispatch — lives with the sandbox module, because
        // `BACKED_TOOLS` is sandbox.rs's export, not this catalog's.)
        let real = real_descriptions(&source());
        let unmodelled: Vec<&String> = real
            .keys()
            .filter(|n| !TALARIA_TOOLS.iter().any(|t| t.name == n.as_str()))
            .collect();
        assert!(
            unmodelled.is_empty(),
            "toolkit registrations with no catalogue entry: {unmodelled:?}"
        );
    }

    #[test]
    fn the_catalog_carries_every_tool_exactly_once() {
        // A name that appeared twice would shadow itself in `tools_named` and
        // hand a harness the wrong entry.
        //
        // NOT NAMED FOR THE COUNT ANY MORE. It was `…_sixty_one_distinct_tools`
        // while asserting 77, because a name in a test name is a number nobody
        // updates — and this crate's tests were never run, so nothing made
        // anyone notice. The assertion is the contract; the name says what it
        // is for.
        assert_eq!(TALARIA_TOOLS.len(), 85);
        let names: HashSet<&str> = TALARIA_TOOLS.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), 85);
    }

    #[test]
    fn soul_header_lines_name_every_catalogued_tool() {
        let lines = toolkit_group_lines();
        for t in TALARIA_TOOLS.iter() {
            assert!(
                lines.contains(t.name),
                "toolkit_group_lines omitted {} — the soul header would not mention it",
                t.name
            );
        }
        assert!(lines.contains("create_sheet"));
        assert!(lines.contains("react_to_message"));
    }
}
