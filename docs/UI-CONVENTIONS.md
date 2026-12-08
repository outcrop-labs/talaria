# Talaria UI conventions

The contract that keeps fifteen surfaces feeling like one app. Written after a
full audit (2026-07-10, screenshots + code inventory); enforced by shared
primitives — reach for the primitive, not a hand-rolled recreation.

## Page shells — exactly two archetypes

1. **Rail surface** (work surfaces: Comms, Plan, Research, Knowledge,
   Artifacts): `<RailSurface>` → `<Rail>` (LEFT, always `w-72`, `bg-sidebar`,
   `border-r`) + `<Stage header={<StageHeader …>}>`. The rail header and stage
   header are both `h-12`, so the top line runs straight across the app.
   Never put a rail on the right; never invent a new width.
2. **Page surface** (Home, Agents, Models, MCP, Observability, Studio,
   Templates, Apps, Admin, Settings): `<PageSurface>` — it owns the scroll box,
   the `p-8` gutter and the centred column. Put section rhythm (`space-y-6`) and
   `use:staggerIn` on your own child inside it. Title row: `<ViewHeader>`.

Components: `components/app/` — `PageSurface`, `RailSurface`, `Rail`, `Stage`,
`StageHeader`, `RailSection`, `RailRow`, `CountPill`.

### One width scale, four names

Every centred column in the app is one of three tokens (`styles.css`). They are
tokens, not Tailwind classes at the call site, because that is where this broke
before: page surfaces alone had drifted to `max-w-2xl` / `4xl` / `5xl` / `6xl`,
`Models` changed width between its own TABS, and the `AppLayout` skeleton was
wider than most of the content it stood in for — so a cold load settled narrower
and every tab change slid sideways.

| Token | Width | Used by |
|---|---|---|
| `--page-width` | 1152px | every centred page surface, via `PageSurface` |
| `--settings-width` | 960px | every page in the settings area (Manage, Settings, Admin), via `SettingsPage` |
| `--converse-width` | 900px | Chat, Plan, Research transcripts |
| `--read-width` | 46rem | long-form prose: KB docs, artifact bodies, shares |

There was briefly a fourth, `--focus-width`, for the Home inbox column. It was
drift wearing a design's clothes: the inbox is a Home TAB, so holding it at
800px slid the page 352px every time you moved between it and a sibling tab.
**A narrower measure has to be earned by the content, not by the surface's
mood** — the brief's one prose block carries its own `62ch` and wanted nothing
from the frame.

- **`PageSurface` has no `width` prop, deliberately.** An escape hatch would be
  taken within a week by whichever table felt cramped, and one view opting out is
  the drift coming back. A surface that needs more room scrolls its wide child
  (`overflow-x-auto`) instead of widening the page under everything else.
- **A skeleton must be the width of the content that replaces it.** Otherwise the
  skeleton→content swap is itself a width shift, which is the one jump every
  cold load pays.
- **Frames are what must not move; measures may differ.** The three narrow
  tokens exist because their content is read rather than scanned — forcing prose
  to 1152px is ~145 characters a line. Inside a page surface, a field or a prose
  column is sized by what it holds (`max-w-md` on a lone input + button row);
  that is not drift, because the panel edges still line up view to view.

## Settings area

Every page behind the dock's gear and the user menu's Settings and Instance
settings (`/manage`, the manage views, `/settings/*`, `/admin/*`) follows seven
rules.

1. **One shell.** The same sidebar and the same page header on every page.
2. **A page says what it is.** A title and one sentence, then the content.
3. **Sans for anything a person reads.** Mono is for identifiers only, in
   lowercase. Nothing is uppercase by CSS, and nothing is under 12px.
4. **Rows in one card.** Related settings are rows of a single card with
   hairline dividers. Never a card inside a card.
5. **One control per kind of value.** A boolean is a `Toggle`. One of a few is
   a `Segmented` or a `Select`. Destructive is a `DangerLink` or a `danger` menu
   item. At most one gold primary button, in the page header.
6. **Say it once, briefly.** A label of one to four words, and a hint of one
   sentence. Longer explanations go behind the `info` tip.
7. **The first screen carries the page.** At 1440×900 the title, the tabs and
   the most important content show without scrolling.

The components are in `components/settings/`, and a page composes them
instead of styling its own panels:

- `SettingsPage` is the page: `title`, `blurb`, `tabs`, `actions`. Every page
  in the area renders exactly one. `fill` gives a `LibraryPane` the window
  height left under the header.
- `SettingsSidebar` is the area's navigation. Its rows, active row and search
  come from the pure `lib/settings-nav.ts`. A new page adds its row there. It
  has four groups: Personal, Workspace, App settings and Instance. Every page
  an installed app contributes (its settings tab, its manage surface) sits
  under App settings with the app's own glyph, and search results keep the
  groups. The Apps page itself is a row of Workspace.
- Instance holds three pages, for admins only: Organization (General, People),
  Agent policy (Oversight, Git hosts, GitHub access, Web search, Knowledge
  search) and Data & security (Storage, Secrets, Security). They are one route,
  and every tab keeps the address it had as one of nine under `/admin`;
  GitHub access, the tenth, is `/admin/github`, and `?agent=<id>` on it is one
  agent's editor. A tab can carry its own search words (`TAB_KEYWORDS`), so
  "workflows" or "token" lands on the tab itself, not on its page's first. `INSTANCE_PAGES` in
  `lib/settings-nav.ts` says which page holds which tab, and the page and the
  sidebar's lit row both read it through `instanceAt`. "Admin" is not a page
  name: copy names the page and the tab, and search still finds the three
  pages under "admin".
- Every model and every model setting lives on Models (`/models`): Language
  models, Decision models, Retrieval models, Roles, Fitness and Access &
  limits. Pricing is set per model in each provider's dialog on Language
  models, and the LLM budgets are on Access & limits. A setting that moves
  there leaves one pointer where it was — a line that names the value and
  links to its tab (Quality review's judge model), a list whose rows link to
  where each is set (the Cost tab's unpriced models, which open their
  provider), or, for one release, a `NoticeRow` saying where it went (the
  decision model on Oversight, the reranker on Knowledge search, the budgets
  on Security). A link into one provider is `/models?provider=<id>`, or
  `?endpoint=<name>` from a usage row, with `&model=<id>`
  (`components/models/provider-link.ts`).
- The page at `/mcp` is called Tools wherever a person reads its name: the
  label comes from `NAV` and `MANAGE_VIEWS` in `lib/nav.ts`. Its blurb names
  the protocol once, and search still finds it under "mcp".
- `SettingsSection` is a titled block. `SettingsGroup` is the card.
  `SettingsRow` is one row: `label`, `hint`, an `icon` tile or a bare `lead`
  mark, inline `meta`, a `status` (a `StatusDot` and a word), and the control
  as children. `SettingsRowMenu` is the kebab that holds a row's secondary and
  destructive actions. It takes `up` and `align` for a kebab at the foot of a
  dialog. It is a fixed 32px cell, and as the last control of a row its dots
  end on the card's content edge, where a button in the next row ends. A row
  with nothing in its menu passes `items={[]}` and keeps the cell, so the
  column holds down the list.
- A row that opens the thing it is about takes `onOpen`. The whole row lights
  on hover and takes the click, and it can still hold a status and the kebab.
  Tab reaches the row first, then its controls. The row ends in a chevron,
  after the kebab. In a group where only some rows open, the rest hold the
  chevron's cell empty, so the kebabs stay in one column.
- A row ends in one thing at rest, besides its own value control (a switch, a
  select, a field). A row that opens ends in its chevron. A row whose state
  needs one action from a person ends in a `SettingsRowAction` instead: a
  small secondary button at the row's edge, named for what it does ("Connect",
  "Reconnect", "Verify", "Set credentials"), the name its menu or dialog uses.
  That holds for a row that opens too (a tool server that needs credentials):
  the button takes the chevron's place and the row still opens when clicked.
  No row says "Fix". The row's status says what is wrong.
- The kebab of a row that opens, or that holds a `SettingsRowAction`, appears
  when the row is hovered, when focus is anywhere inside the row and while its
  menu is open. It keeps its cell, its tab stop and its name, and a device
  that cannot hover always shows it. A row whose only control is its kebab
  keeps it visible, and so does an agent card, which has no chevron.
- A row that expands or opens and names its action (an app waiting for
  approval, a tool server that needs setting up) ends in the button alone.
  `SettingsRow` leaves its chevron out, the row still takes the click, and
  its menu says "Show details" or "Manage".
- The alert rows on the overview and in Observability end in `SettingsRowFix`:
  "Fix" or "Review" and a chevron, read as one link. The row is the button.
- A group lines its rows up: the right side is one column, as wide as the
  widest row needs. Put the state of a thing in `status`, not among the
  controls, and down a list every status starts at the same place and every
  control ends at the card edge. Below `sm` a row wraps, so a wide control
  drops under its label. The add row at the foot of an entity list is `apart`,
  so its wide field does not size that column. On a surface that is already a
  panel (a `LibraryPane` detail), the group is `bare`: hairlines, no card.
- `StatStrip` and `Stat` are one card of numbers. Any count from one to eight
  fills the card: the strip sizes its rows from the count and the last stat
  spans what is left. A `Stat` with `href` draws an arrow at its top right that
  brightens on hover. `SettingsField` is a stacked field for a dialog, and
  `required` marks its label.
- Saving says the truth. A page (or tab) where every control saves on change
  passes `autosave` to `SettingsPage`, or its components call `useAutosave()`.
  The header says "Changes save automatically" in one fixed place and flashes
  "Saved" in the same box. On a phone the cue takes its own line under the
  blurb. A component that only sometimes shows such controls passes a
  condition: `useAutosave(() => canEdit)`.
- A group that saves with a button ends in `SettingsSaveBar`, which is not
  there while nothing changed. When a field changes it slides in as the
  group's footer: one sentence on why the group needs a Save, Discard, and
  the gold button named for what it saves ("Save identity"). When the save
  lands it says "Saved" for a moment and goes. A record editor's footer keeps
  its sentence and shows no button while clean, and a key field's
  `SaveAction` waits in a cell ahead of the field. No Save is ever a disabled
  outline. A dialog's footer keeps its primary visible and disabled until
  valid. While a `SettingsSaveBar` is mounted, shown or not, the header shows
  no cue, so the two are never on screen together. A control on that page that still
  saves on change passes `saved={autosave.saved(key)}` to its `SettingsRow`,
  which shows a check and "Saved" beside the control for two seconds. The
  same holds in a dialog, where the header is out of sight.
- A focus ring on something that fills a card (a row, a stat) is drawn inside
  it with `focus-visible:-outline-offset-2!`. The `!` is needed: the global
  `:focus-visible` rule in `styles.css` is unlayered, so it beats a plain
  utility, and a ring outside the row is cut off by the card.
- A filter row that holds a `Segmented` beside a `sm` `Select` gives the
  `Segmented` `size="md"`, so both are one height. Money in the area groups
  thousands: `formatUsd(n, { group: true })`, or `formatCost`.
- Diagnostics go behind one closed `Disclosure` with `variant="card"`. Add
  `keepMounted` when the readings must stay live while it is closed.
- A row that opens what follows it (a history, a list of addresses, a group
  of an inventory) takes `onclick` and `expanded`. The row draws the chevron.
  No Show and Hide buttons.
- A state is a `StatusDot` and a word, never a chip, and the same state has
  the same word on every page: Connected, Not connected, Needs sign-in,
  Reachable, Unreachable, Running, Stopped, Idle, Not set.
- What a GitHub installation holds is never drawn in the success tone: it is
  the most an admin may grant an agent, not what any token carries. Its
  chips are neutral, and green belongs to a token that was read carrying the
  key (`accessStatus`, `keyState` in `lib/`).
- A row whose open action is navigation takes `openHref`, not `onOpen`, so
  it opens in a new tab like any other link.
- A dialog step that shows something once (a new key) is `dismissible={false}`
  on `Modal`: Escape, a click outside and the close button do nothing, and it
  leaves by its own gold Done.
- In the sans voice `Modal`'s scrim is 75% and takes the colour out of the
  page behind it, so the page's gold primary does not read through beside a
  wide dialog.
- A dialog's footer holds its buttons: Cancel then the one primary on the
  right, a `DangerLink` on the left. A dialog that only shows or saves as it
  goes ends in an outline Done. A page's primary is a label with no icon.
- A value that is an identifier renders mono with `font-mono` on the `Input`.

Settings is its own mode of the dock. On every route where the sidebar shows,
the tab strip and the gear give way to one "Back to app" link, which returns
to the last address outside the area (`lib/settings-return.ts`) or to Home.
The working readout and the assistant button are left out there too, and the
account name is sans: the settings dock is the wordmark, the way back, search,
the bell and the account. Outside the area the dock is unchanged.

The area speaks sans through `lib/ui-voice`. `SettingsPage` and
`SettingsSidebar` call `setUiVoice('sans')`, and the shared primitives (`Button`,
`Tabs`, `Chip`, `Modal` and the rest) read it unless their own `voice` prop is
passed. Context follows the component tree, so a dialog a page opens is sans
too. The default is `mono`, so no other screen changes.

CSS cannot see context, so everything in the sans voice also carries
`data-voice="sans"` on its root: the page (`PageSurface`), the sidebar, and
each portaled surface (`Modal`, `DropdownMenu`, `ContextMenu`, `Popover`, the
`Combobox` panel, `InfoTip`). `voiceScope(voice)` gives the value. Under that
attribute `styles.css` re-derives Mercury's tokens with `color-mix`, per
theme: a lighter card and field and a brighter hairline in dark, a stronger
hairline in light, and `text-muted` at about 7:1 in both. In dark a card's
own edge (`rounded-lg border border-line bg-panel`) is one step past the
hairline, `--settings-card-line`; a state border on the card still wins. A new portaled
primitive that is voice-aware sets the attribute, or it renders with the
app's tokens inside a settings page. Two fills exist only in the scope:
`--settings-selected` for the sidebar's selected row, and `--settings-fill`
(the `sansFill` class) for a thing with no border of its own, such as a
neutral chip or the picked row of a `LibraryPane`. `bg-raised` is white on
cream in the light theme, so it is not a selected state there.

In the sans voice a `Toggle` that is on is a solid gold track with a ground
knob. Off is a neutral track with a muted knob.

A brand mark and the fallback share one tile: 32px, `rounded-md`, the same
border, and in dark the same light plate (`McpServerMark`). A server with no
brand mark shows two letters of its name on that plate (`serverMonogram`), set
as an avatar's initials are, never one letter and never a shared glyph. A
brand is never guessed from a name. The rich-text
toolbar is short in the sans voice: bold, italic, the two lists, link, a
"Text style" menu and "More" for everything else.

`ConfirmHost` mounts at the app root, above every context. It asks
`screenVoice()` when it opens, which is `sans` while the sidebar holds the
screen (`holdSansScreen`), so `confirm()` from a settings page matches the page.

## Pick-one-and-edit-it — use `LibraryPane`

A picker on the left, the record you picked on the right. This had FIVE
independent implementations — Templates, the agent role library, Studio, the
Teams dialog, and the rail views — and they had drifted into different
*behaviour*, not merely different markup: whether the list scrolls with the page
or inside itself, whether a failed read renders as an empty list, whether the
picker sits in a `Panel` or a bare grid, what "nothing selected" says.

`components/ui/LibraryPane.svelte` is the one answer. It owns the two-pane
frame, independent scroll on both sides, the grouped picker with its section
headers, row-shaped loading skeletons, the failure notice, and the
nothing-selected pane. Callers bring data and snippets.

- **Selection is the caller's.** Templates keeps it in the URL, the Teams
  dialog in a local `$state`. A component that insisted on one would have kept
  the other on a private copy of this.
- **Feed it `listQuery`.** It takes `pending` and `notice`, not a raw query, so
  "the read failed" arrives already shaped and cannot be dropped on the way in.
- **Creation belongs to the pane.** Pass `onCreate` (plus `createLabel`) and
  the pane renders the one shared control — `InlineCreate` in `icon` mode, a
  bare left-aligned `+` in the picker footer that expands into an input. Do not
  hand-roll a create field: there were three of them across three views (a raw
  Input+Button under the list, an `InlineCreate`, and a `+` in the header
  opening an empty form), in three positions. The caller receives a trimmed,
  non-empty name and decides what a record made of it is — a saved row, or an
  unsaved draft in the editor. That difference is the caller's; the control
  does not change shape. In the settings area the same control is a quiet
  labeled button ("New role"), and it is the page's one create: Teams and
  Templates put no second one in the page header.
- **`bare` inside a dialog.** The Modal is already a surface; a Panel within a
  Panel is a border inside a border with the padding twice. For the same reason
  a detail component rendered into the pane must not wrap itself in a `Panel`.

### Which archetype, when

The distinction is what the right-hand side IS, not how the left-hand side looks:

| | Left | Right | Use |
|---|---|---|---|
| **Rail surface** | context switcher — *which* thing you are working in | a whole workspace | `<RailSurface>` + `<Rail>` |
| **Library pane** | a library of records | a form that edits one | `<LibraryPane>` |

Comms, Knowledge and Artifacts are the first. Templates, the agent role library
and Teams are the second. **Studio is the first and does not use it yet** — it
picks *who you are building for* beside a full authoring workspace, so it wants
`Rail`, not `LibraryPane`; forcing it into a library pane would frame a
page-scroll workspace in a fixed-height panel and break its stagger contract.

## Controls — fewer, smaller, closer

- **Do not label what placement already says.** A button in the footer of the
  Roles library does not read "New role", and one on the Tickets tab of
  Templates does not read "New ticket template" — the reader is standing in the
  thing. It is a `+`. The house form is `<IconButton title="…">`, or
  `<InlineCreate icon>` where the create expands into a field.

  The exception is a page's one or two genuinely primary actions, and anything
  destructive or deploying, which stay labeled.

  **This is about VISIBLE text only.** The tooltip and accessible name go the
  other way and should be specific — "New role", not "New" — because a screen
  reader gets none of the context that placement gives everyone else. `title` on
  `IconButton` is required for exactly this reason, and it sets `aria-label`
  too. Terse on screen, precise in the accessibility tree.

- **Icon buttons with tooltips** (`<IconButton title="…">`) for every action
  whose verb is implied by placement: rail-header "new", row-hover actions.
  A surface-header settings door is `<SettingsButton label="… settings">`
  (the gear, below). A labeled `<Button>` is reserved for a page's one or two
  real actions, and for anything destructive or deploying.
- **No giant buttons.** `size="sm"` is the default posture for anything in a
  header or rail. Full-width primaries in sidebars are banned.
- **Autosave by default.** Selects, toggles, and pickers apply on change.
  Explicit Save/Apply survives ONLY where the action deploys, restarts
  containers, spends real money, or commits a secret (key entry).
- **One chat width.** Every conversation surface (agent DMs, channels,
  research reports and composers) centers on `--chat-content-max-width`
  (900px). No per-surface widths. The ONE exception: plan mode, where chat sits side by side with the living document and fills its pane.
- **There is no send button.** Enter IS send, in every composer; Esc stops a
  streaming reply. The KeyHint chip beside the input is the affordance.
- **Keyboard-first, visibly.** Composers show contextual KeyHint chips ("⏎
  send", "esc stop") that fade in when the shortcut is live. Motion marks
  interruptible moments: Stop pulses while a reply streams.
- **Attach is a menu, not a file browser.** The paperclip offers Knowledge
  docs, Artifacts, and file upload; knowledge/artifact picks become reference
  chips whose content travels to the model (ACL-checked at attach time).
- **Composer geometry.** Rows are `flex items-end`; h-9 controls carry
  `self-end mb-1`, pill controls `self-end mb-[7px]` — one optical line
  against the resting textarea, bottom-anchored as it grows.
- **No ellipsis in UI copy.** Buttons, placeholders, menu items, and loading
  states use plain words ("Delete channel", "Loading", "Search") — never a
  trailing "…". Content truncation markers on clipped USER text are the only
  tolerated use.
- **Em dashes sparingly.** In UI copy an em dash must earn its place; the
  default is a period, comma, or colon. This applies to agent prose too (the
  rendered soul's voice contract enforces it fleet-wide).
- **Agents converse like colleagues.** The rendered soul carries a voice
  contract: acknowledge (or ask ONE clarifying question) before diving into
  tools, keep process narration out of chat, and report outcomes in a few
  short sentences. Copy surfaces should assume replies are short.
- **Destructive actions are never buttons.** They render as quiet red LINKS
  (`<DangerLink>`): small text, muted until hover, tucked at the edge of the
  section they affect — they must not compete for attention. The in-app
  `confirm()` dialog remains the deliberate step; the trigger stays quiet.

## Primitive-first (post-audit, 2026-07)

A full modularity audit swept the top surfaces onto the kit; these primitives now exist so nobody
re-rolls them (each replaced 5-20 hand-rolled copies):

- **`<Tabs>`** — the underline tab strip; absorbs the `?tab=` deep-link pattern's render half.
- **`<Checkbox>` / `<Radio>` / `<Toggle>`** — accent-styled selection controls, label included.
  A raw `<input type="checkbox">` (native blue in a bronze app) is a bug.
- **`<SectionHeader title info action>`** — the panel-header cluster (title + InfoTip + trailing
  control).
- **`<Segmented>`** — small exclusive mode switches (read/edit). Tabs for page sections; Segmented
  for modes inside a surface.
  `disabled` holds every option (a write the choice depends on is in flight), an option's own
  `disabled` holds that one (the None a set's last key cannot take), and `label` names the group
  (`role="group"`) for a screen reader: "Workflows permission level".
- **`<DropdownMenu trigger items>`** — anchored menus sharing the context-menu shell/grammar.
  Ad-hoc `absolute top-full` panels with hand-rolled outside-click are banned for action lists
  (search/typeahead popovers remain bespoke).
- **`<Chip>` grew modes** — `tone` (accent/success/warn/danger), filter pills (`onSelect` +
  `selected`), removable tokens (`onRemove`). Filled `rounded-full` pills are a different species;
  don't force them into Chip.
- **`<EmptyState variant="compact" | "inline">`** — panel-scale and one-line zero states; the
  hand-rolled "no X yet" div stays banned at every size.
- **`<SaveButton>` / `useSavedFlash()`** — the "Save → Saved ✓" pattern; no more setTimeout state
  machines.
- **`<CopyButton value|path>`** — every copy affordance flashes the check.
- **`Button` variants** — `danger-outline` (quiet destructive in dense panels), `accent-soft`
  (connect/enable nudges), `link` (inline text actions).

Parity rule for adoption: swapping onto a primitive must not redesign the surface. When a primitive
can't express the existing look without fighting it, keep the bespoke markup and leave a comment —
that's a signal the kit needs a variant, not more overrides.

## Rows, chips, dots

- Selectable list rows: `<RailRow>` (rounded-lg px-2 py-1.5 text-sm,
  hover:bg-card, active bg-card text-fg). Don't fork it.
- Count badges: `<CountPill>`. Kind/status chips: `<Chip>` (bordered,
  `text-[10px] uppercase`). Health/status dots: `<StatusDot>` (h-2 w-2;
  status→color mapping inside).
- Micro-labels (section headers, chips): `text-[10px] font-semibold uppercase
  tracking-wide text-muted` — one size, not 9/10/11px per screen.
- Chat transcripts group a run from one sender into one block: the first row carries the avatar, name and time, and later rows are continuation lines with their own time in the gutter on hover. The rules (a sender change, a gap over `GROUP_GAP_MS` or a negative one, a new day, a `fresh` row) live once in `lib/message-groups.ts`; each surface maps its rows to facts in a tested pure helper (`channelGroupFacts`, `threadGroupFacts`, `turnGroupFacts`) and renders `continued` rows. Don't decide grouping in a component.
- Chat chips are not `<Chip>`. A platform link, an exposed tool, a protected-action approval, and the tools that approval unlocked render through `ChatChips` / `PlatformLinkChip` (`components/chat/`). Don't paint a raw in-app URL in a message, and don't invent a second approval control for an action that already has a chip.

## Icon language

Two deliberate registers — don't mix them:
- **Glyphs** (`◈ ⊞ ◎ ❖ ◆ …`) are the BRAND register: nav rail, EmptyState
  icons, welcome moments. (Nav glyphs were deliberately chosen; keep them.)
- **lucide-react** is the ACTION register: toolbars, menus, row actions,
  anything clickable inside content.

### Settings cog

Every door into a settings surface wears one gear, from
`components/ui/settings-cog.ts` (apps: `@talaria/sdk`).
`scripts/settings-glyph.mjs` fails a gear, or the sliders that used to stand
in for one, imported or re-exported anywhere else.

- **One glyph.** lucide `Settings`, the standard gear, at the default stroke.
  `<SettingsButton label>` is the icon-only door, `cogMenuIcon` is the icon of a
  menu entry that opens settings, and `SettingsGlyph` is the gear beside a
  visible label. `Settings2` and the sliders read as adjust or filter. `Cog`
  is the dock's Manage tile: a destination in app chrome, not a door in a view.
- **One size scale.** `size="sm"` is a 28px target with a 14px glyph, the
  default; `size="md"` is 32/16 (a view's own header row, such as the board's).
  The glyph is always half the tile, and the button takes no `class`, so no call
  site stretches, clips or shrinks it below the 24px floor (WCAG 2.5.8). A gear
  beside a label is `COG.sm` (14px).
- **Name the scope, never a bare "Settings".** "<Scope> settings", sentence
  case, where the scope is the noun the surface configures: Board, Column,
  Channel or Group, View, Workchain, Notification. On the icon-only door it is
  the tooltip and the accessible name both (`label`, whose type ends in
  " settings"). The panel or popover header repeats it.
- **Colour.** `text-muted` at rest, `text-fg` on hover, focus and while open,
  from existing tokens. Muted is at least 4.47:1 on every surface a gear sits on
  in both Mercury themes (ground, panel, raised, hover), above the 3:1 of WCAG
  1.4.11. The dither field lights on focus as well as hover, so the door
  brightens on focus too: muted over a lit field is about 2.64:1 at worst (the
  field is a dot lattice, not a fill), fg is above 7:1. No opacity modifier, no
  accent, no `ink-dim` (under 3:1).
- **What is a settings door, and what is not.**
  - A control whose only job is to open the configuration of the thing in view
    (a dialog, popover or page) is a door. It wears the gear.
  - An ⋯ menu of verbs stays an ellipsis. An entry in it that opens the thing's
    settings wears `cogMenuIcon`; the menu's name ("Actions for X") carries the
    scope. Sharing and permissions are a verb (Share), not settings.
  - A value-faced control keeps its value: a notification level shows its bell,
    @ or bell-off; Group by, the archived chip and the view switch show their
    value. Its accessible name says whose setting and what the value means
    ("Channel notifications: mentions only"), and a menu it opens ends in a
    `cogMenuIcon` entry to the full settings ("Notification settings").
  - A control that holds settings beside other or destructive verbs is split:
    the settings go behind a `SettingsButton`, the verbs stay where they were,
    and Delete goes on that panel's danger line (`DangerLink`). The saved-view
    gear and the Workchain settings gear are the two in the board views. A
    settings panel with a danger zone is not mixed.
- **Who sees the door.** It is offered to the people whose writes it can make;
  a door that would only 403 is not drawn.

## Popovers & panels

- Dropdown menus: one shell — `rounded-xl border border-line bg-card p-1
  shadow-lg z-30`.
- `<Panel>` for cards; the light inset sub-card is `rounded-xl border
  border-line-subtle p-3` (pick 3; stop drifting to 2/4/5).
- `<EmptyState>` for every zero state. The inline "no X yet" div is banned.

## Zero states own their container

`EmptyState variant="full"` is the rendering for a pane that resolved EMPTY, and
it fills that pane edge to edge — the dithered vignette is part of it, and a
vignette that stops short of the container's edge reads as a textured card
floating inside an untextured one.

Two things follow, and both have bitten:

- **Do not wrap it in padding.** The component carries its own inner padding, so
  a `<Panel>` (which is `p-6` by default) or a padded `<div>` around it is a
  band of container the treatment cannot reach. Use `<Panel class="p-0">`.
- **`h-full` is not enough on its own.** It is `height: 100%`, which resolves
  against the parent only if the parent has a DEFINITE height; otherwise it
  computes to `auto` and the zero state collapses to the height of its own three
  lines. `full` carries a `min-h-48` floor for exactly that case, so it reads as
  a region it owns wherever it lands. If a container does have a height, it
  still fills it.

`compact` and `inline` are the other answers: `compact` for a zero state inside
a list or panel that is not the whole surface, `inline` for a single quiet line.
Neither draws a vignette, so neither has this constraint.

## Layers — a surface must differ from what it sits on

Mercury's fills are a hierarchy, and they are what tell a reader that one
region is *inside* another: ground (`bg-surface`) → panel (`bg-panel`) → raised
(`bg-raised`) → hover.

**`Modal` is panel-filled, and so is `Panel`.** A `Panel` inside a `Modal`
therefore paints exactly its container's colour, and the whole region collapses
to a bare outline with nothing behind it. The same is true of a `Panel` inside a
page section that is itself panel-filled.

Inside a panel or a modal, a content region is an **inset well**: `rounded-lg
border border-line bg-surface`. That is already the house form —
`InternalEditorModal`'s preview, the chat composer, `AgentConfigForm`'s soul
box. `LibraryPane` takes `surface="well"` for exactly this, and the components
that wrap it (`SkillsLibrary`, `MemoryPanel`) forward it.

On a page, an unfilled bordered box is fine: the ground behind it already
differs from the border, and it reads as a grouping rather than a surface. The
rule is only about a fill matching its container.

## Color

- Tokens only (`var(--theme-*)`); no hex fallbacks in call sites — the theme
  defines the values once.
- Prefer the class spelling `text-[color:var(--theme-danger)]` over inline
  `style` when static.

## Typography — two voices

- **Mono (`--font-mono`, the default via body)** is the CHROME voice: nav,
  buttons, tabs, tiny uppercase labels, chips, stats, timestamps, and every
  IDENTIFIER (ticket refs, model ids, slugs, keys, config, code).
- **Sans (`--font-sans`, IBM Plex Sans — apply via `font-sans`)** is the
  READING/BUSINESS voice: anywhere someone reads paragraphs or types real
  content. Already wired: all rendered markdown (`<Markdown>`), all TipTap
  content (`.tiptap`), Input/Textarea/Select/Combobox, board card + list
  titles/descriptions, home queue/mail/agenda rows, notification titles,
  KB/artifact content titles.
- Inside a sans surface, identifiers re-assert mono with
  `font-[var(--font-mono)]` (ticket refs on cards do this); `cn()` resolves
  the conflict in the caller's favor on shared controls.
- New content-bearing text → `font-sans`. New chrome → nothing (mono is the
  default). When unsure: would a user READ or TYPE a sentence here? Sans.

## Context menus

- Every row, card, and tile a user can act on gets a right-click menu:
  `useContextMenu()` from `ui/context-menu.tsx`, items at the cursor,
  keyboard-navigable, same shell as dropdowns.
- A context menu is a SHORTCUT: items mirror actions the surface already
  offers (same functions, same confirms, same role guards) — never the only
  home of an action, never a new capability.
- Order: primary action first, Copy link second (`copyAppLink` + the deep
  link), destructive items last behind a `'sep'`, styled danger.
- Native context menus are suppressed app-wide in `_app.tsx`; editable
  fields (input/textarea/contenteditable) keep the browser menu — paste and
  spellcheck are real workflows.

## Deep links — the URL is the selection

- Any selection a user could want to share, revisit, or step back through
  lives in the URL, not in component state: route paths for entities
  (`/boards/:id/:taskId`), search params for view state (`/?tab=boards`,
  `/knowledge?space=…&doc=…`, `/artifacts?a=…`, `/research?r=…`,
  `/comms?c=…` / `?a=…&x=…`, `/plan?p=…`, `/admin?tab=…`, `/settings?tab=…`,
  `/boards/:id?settings=<tab>` for Board settings open on a tab).
- Pattern: derive the selection FROM `Route.useSearch()` and shadow the old
  setter as a navigate wrapper — call sites don't change. User picks are
  PUSH navigations (back/forward walks them); defaults and healing are
  REPLACE (housekeeping never pollutes history).
- Never the one-shot apply-then-clear pattern — it breaks copy-link.
- New surface or new selection state → wire the param first, then build.

## Loading

- Never render a blank pane or a "Loading" string while a query is in flight —
  use `Skeleton` / `SkeletonRows` / `SkeletonCard`
  (`ui/src/components/ui/Skeleton.svelte`), shaped like the content they stand
  in for so the swap doesn't jump.
- The material is SIGNAL STATIC: a dithered dot field on the house Bayer grid,
  noise re-rolled at 8Hz around a steady mean — an instrument that has not
  acquired its signal yet. `lib/skeleton-static.ts` owns it; a skeleton is a
  transparent box that gets masked out of one page-wide field, so neighbouring
  blocks are windows onto the same material and NOT independent effects.
- The static re-rolls at 8Hz, and it rides the page clock (`lib/motion.ts`
  `subscribeToClock`) as a PERIODIC subscriber: `subscribeToClock(fn, 125)`
  runs on the first frame of each 125 ms tick, and while only periodic
  subscribers are left the clock sleeps between ticks instead of running every
  frame. Anything that changes slower than the frame rate should subscribe that
  way rather than filter 60 frames a second down to the few it uses.
- Static has no direction and no phase, so there is no `delay` and no stagger
  on a skeleton — sweeps and fills imply a completion a fetch cannot promise.
  Size and shape are the only things a call site chooses (`h-*`, `w-*`, and a
  border radius, where `rounded-full` reads as a capsule or a circle).
- A skeleton stands in for content whose SHAPE is unknown until it arrives.
  Row rails — the leading status dot every row has, in the same place at the
  same size whatever the data turns out to be — are not that: rendering one as
  static claims an uncertainty that does not exist. Give those a flat
  `bg-line` element instead. Not `StatusDot` either, which would imply a status
  nothing yet knows.
- Below that, the material has a FLOOR at roughly 16px. A skeleton is a
  statistical field — around half its cells light — so a box covering only a
  handful of cells lights a handful of dots, and sometimes none. Below the
  floor the field eases toward solid rather than thinning out, so it stays
  visible and stops flickering. The floor is counted in CELLS and so moves with
  the grid pitch; it is rescaled alongside it to hold the same physical size.
  Above the floor, judge by whether the shape is genuinely unknown.
- `Generating` is for MODEL output being written; `Skeleton` is for FETCHES.
  Adjacent languages, different meaning — don't mix them.
- Empty states (`EmptyState`) only render once the query has RESOLVED empty;
  loading must never flash "No X yet".

### Three languages, three questions

| Question | Family | Material |
|---|---|---|
| Has the FETCH resolved? | `Skeleton` / `SkeletonRows` / `SkeletonCard` | signal static |
| What SHAPE is the output? | `Generating` / `GeneratingOverlay` | bar rows sized like the coming text |
| Is the agent still WORKING? | `Waiting` / `WaitingMark` | one of thirty dot-field marks |

- The activity MARK is `WaitingMark`, never a hand-rolled spinner and no longer
  `GeneratingDots`. A call site names a SITE (`site="chat/first-token"`) and
  nothing else: which of the thirty states it draws, and how fast, are decided
  by the rotation in `ui/src/lib/waiting/`.
- Every site is a row in `lib/waiting/sites.ts` with a `role` and a `slot`.
  **Role** is what the wait means (`submitting` / `reasoning` / `tool` /
  `background`) and sets the tempo against spec §9's rungs. **Slot** is where it
  physically sits (`button` / `inline` / `status`) and is what keeps a 5×5 grid
  out of a 28px button. A `site` with no row is a type error — that is
  deliberate, because an undecided mark is an undecided meaning.
- The set is dealt, not hashed. One seed per browsing session (sessionStorage)
  shuffles the catalogue and deals it across every site, so a session shows
  ~30 distinct marks and the same spot keeps the same mark for as long as you
  are looking at it. Adding a site does not re-deal the ones before it.
- Review overrides: `?waiting=<slug>` pins every site to one state,
  `?waiting-seed=<n>` replays a specific hand. Both are read once at boot.
- Use `<Waiting site label>` rather than `<WaitingMark>` unless the surrounding
  row already says what is happening in words. The mark is `aria-hidden` and the
  LABEL is the live region — a screen reader must never be handed a run of
  braille codepoints.
- Marks never blank. Every state holds a floor, because an indicator that empties
  even for two frames reads as *finished*.

## Editors

One rule decides which input a field gets:
- **Prose someone reads later** (descriptions, doc/skeleton bodies, souls,
  personalities, comments) → `RichEditor`. Markdown under the hood
  (`onSave` fires on blur, or debounced with `autosave`); reseed by
  remounting with a `key`, never by mutating `value`.
- **Machine or prompt text** (YAML/config, raw HTML source, AI instructions,
  agent guidance) → `Textarea`, usually mono. Rich formatting in a prompt is
  noise the model has to see past.
- Chat/channel composers stay `Textarea` deliberately: Enter-to-send +
  caret-based @mention autocomplete beat a toolbar there. Rendering is
  always `<Markdown>` on the way out — both directions of a conversation.
- Long-form editing gets an escape hatch: fullscreen toggle (artifacts, KB,
  plan doc) or the slide-in editor (tickets); `InternalEditorModal` when
  version history + muse drafting belong next to the text.
