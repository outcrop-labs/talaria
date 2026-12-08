import { openStream } from '@/lib/sse'
import { resolve, type MaybeGetter } from '@/lib/reactive-arg'
import { confirm } from '@/components/ui/confirm.svelte'
import { accessLossMessage, lossName } from '@/lib/access-loss'
import type { MoveSummary } from '@/lib/ticket-move'
import { createQuery, useQueryClient } from '@tanstack/svelte-query'
import { delJson, getJson, getJsonOr404, getList, patchJson, postJson, putJson } from '@/lib/fetch-json'
import type { Effort, Priority, Task, TaskActivity, TaskComment, TaskLink, TaskStatus } from '@/lib/task-const'

/** A reactive argument: pass a plain value, or a getter for values that change
 *  over a component's life (route params, selections). */

/** Subscribe to a board's live event stream — multiplayer. On any event, refetch
 *  the board's tasks (and the open task) so all viewers stay in sync. */
export function useBoardLive(boardId: MaybeGetter<string | null>) {
  const qc = useQueryClient()
  $effect(() => {
    const id = resolve(boardId)
    if (!id) return
    const refresh = () => {
      // Refresh the board (cards) live. We deliberately do NOT refetch an open
      // ticket here — that would thrash its editors mid-edit; the detail refetches
      // on the viewer's own actions. Workchain writes ride the SAME generic
      // board event (the api bumps it on every workchain mutation), so the
      // chains invalidate here too — the workchains lens stays live.
      void qc.invalidateQueries({ queryKey: ['board-tasks', id] })
      void qc.invalidateQueries({ queryKey: ['board-workchains', id] })
      // The ClickUp sync publishes one board event per batch it writes and one
      // when a run finishes (talaria-board-sync), so its chip and settings
      // read the projection again on the same stream (lib/board-sync.ts).
      void qc.invalidateQueries({ queryKey: ['board-sync', id] })
    }
    // Reconnecting (lib/sse.ts): a deploy's 502 no longer leaves the board
    // silently frozen, and a REopen refetches what the gap may have dropped.
    // Paused while the tab is hidden (BT-3): the stream closes after 30 s
    // out of sight. Coming back refetches the cards at once (what changed
    // meanwhile shows now), reopens, and refetches again once the stream is
    // live — a change landing between that first read and the subscription
    // would otherwise wait for the next event.
    return openStream(`/api/boards/${id}/events`, refresh, {
      reconnect: true,
      pauseWhenHidden: true,
      onResume: refresh,
      onOpen: ({ first, resumed }) => {
        if (!first || resumed) refresh()
      },
    })
  })
}

export type BoardRole = 'owner' | 'editor' | 'viewer'
export interface Board {
  id: string
  name: string
  ownerId: string
  teamId: string | null
  teamName: string | null
  role: BoardRole
  judgeMode?: 'inherit' | 'off' | 'advisory' | 'enforcing'
  createdAt: string
  updatedAt: string
  archivedAt: string | null
}
export interface BoardMember {
  userId: string
  email: string | null
  name: string | null
  role: BoardRole
}

// Mutations live in fetch-json now. The local `j`/`post` pair below was that
// door re-implemented (it even documents the same evolution: it used to reject
// with `new Error('403')` until it learned to carry the server's sentence) —
// and it had drifted: `post` on its own resolves a failed Response as success,
// which `shareBoard` shipped to callers.

export function useBoards() {
  return createQuery(() => ({
    queryKey: ['boards'],
    // A 500 here is what convinced an owner his company's boards were deleted.
    // It must reach the surface as an error, not as an empty list.
    queryFn: (): Promise<Board[]> => getList<Board>('/api/boards', 'boards'),
  }))
}

/** Archived boards — for the "Archived" section on the boards index. */
export function useArchivedBoards() {
  return createQuery(() => ({
    queryKey: ['boards', 'archived'],
    queryFn: (): Promise<Board[]> => getList<Board>('/api/boards?archived=1', 'boards'),
  }))
}

export function useBoardTasks(boardId: MaybeGetter<string | null>, includeArchived: MaybeGetter<boolean> = false) {
  return createQuery(() => {
    const id = resolve(boardId)
    const archived = resolve(includeArchived)
    return {
      queryKey: ['board-tasks', id, archived],
      enabled: !!id,
      // Liveness comes from SSE (useBoardLive → invalidate). This is just a slow
      // safety-net in case the event stream drops; a fast poll would churn
      // re-renders behind an open ticket modal.
      refetchInterval: 30_000,
      queryFn: (): Promise<Task[]> =>
        getList<Task>(`/api/boards/${id}/tasks${archived ? '?archived=1' : ''}`, 'tasks'),
    }
  })
}

export interface BoardAgentConfig {
  allowAll: boolean
  models: string[]
}

/** The board's agent policy (restrictive by default: allowAll off, no models). */
export function useBoardAgents(boardId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-agents', id],
      enabled: !!id,
      // The restrictive default belongs to a board that HAS no policy (a 200),
      // never to a request that failed — that would silently hide every agent.
      queryFn: (): Promise<BoardAgentConfig> => getJson<BoardAgentConfig>(`/api/boards/${id}/agents`),
    }
  })
}

export const setBoardAgents = (boardId: string, allowAll: boolean, models: string[]) =>
  putJson<{ ok: true }>(`/api/boards/${boardId}/agents`, { allowAll, models })

export interface BoardAgentRequest {
  id: string
  agentModel: string
  agentName: string | null
  requestedBy: string | null
  requestedByName: string | null
  reason: string | null
  status: string
  createdAt: string
}

/** Open "add this agent to the board" requests, oldest first. The GET gates on
 *  editor-or-elevated server-side, so `enabled` keeps a viewer's tab from
 *  carrying a 403 it would only render as an error card. */
export function useBoardAgentRequests(
  boardId: MaybeGetter<string | null>,
  enabled: MaybeGetter<boolean> = true,
) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-agent-requests', id],
      enabled: !!id && resolve(enabled),
      queryFn: (): Promise<BoardAgentRequest[]> =>
        getList<BoardAgentRequest>(`/api/boards/${id}/agent-requests`, 'requests'),
    }
  })
}

/** One press on a request: approve (the grant and the close land in one
 *  transaction) or decline (close only). Callers invalidate
 *  ['board-agent-requests', id] and ['board-agents', id]. */
export const decideBoardAgentRequest = (
  boardId: string,
  agentModel: string,
  action: 'approve' | 'reject',
) => putJson<{ ok: true }>(`/api/boards/${boardId}/agent-requests`, { agentModel, action })

export interface BoardViewConfig {
  view?: 'board' | 'list' | 'gantt' | 'workchains'
  group?: string
  q?: string
  status?: string
  assignee?: string
  priority?: string
  label?: string
  due?: string
}
export interface BoardView {
  id: string
  boardId: string
  name: string
  config: BoardViewConfig
  createdBy: string
  position: number
  createdAt: string
  updatedAt: string
}

export type LabelColor =
  | 'slate' | 'bronze' | 'green' | 'amber' | 'red' | 'blue' | 'purple' | 'teal'
  | 'pink' | 'orange' | 'lime' | 'cyan' | 'indigo' | 'magenta' | 'olive' | 'brown'
export interface BoardLabel {
  id: string
  boardId: string
  name: string
  color: LabelColor
  position: number
}

/** The board's label registry (first-class, colored, manageable). */
export function useBoardLabels(boardId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-labels', id],
      enabled: !!id,
      queryFn: (): Promise<BoardLabel[]> => getList<BoardLabel>(`/api/boards/${id}/labels`, 'labels'),
    }
  })
}
export const createBoardLabel = (boardId: string, name: string, color?: LabelColor) =>
  postJson<{ label: BoardLabel }>(`/api/boards/${boardId}/labels`, { name, color })
export const updateBoardLabel = (boardId: string, labelId: string, patch: { name?: string; color?: LabelColor }) =>
  putJson<{ label: BoardLabel }>(`/api/boards/${boardId}/labels`, { labelId, ...patch })
export const deleteBoardLabel = (boardId: string, labelId: string) =>
  delJson<{ ok: true }>(`/api/boards/${boardId}/labels`, { labelId })

/** Saved views: named filter/layout presets shared with the board. */
export function useBoardViews(boardId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-views', id],
      enabled: !!id,
      queryFn: (): Promise<BoardView[]> => getList<BoardView>(`/api/boards/${id}/views`, 'views'),
    }
  })
}
export const createBoardView = (boardId: string, name: string, config: BoardViewConfig) =>
  postJson<{ view: BoardView }>(`/api/boards/${boardId}/views`, { name, config })
export const updateBoardView = (boardId: string, viewId: string, patch: { name?: string; config?: BoardViewConfig }) =>
  putJson<{ view: BoardView }>(`/api/boards/${boardId}/views`, { viewId, ...patch })
export const deleteBoardView = (boardId: string, viewId: string) =>
  delJson<{ ok: true }>(`/api/boards/${boardId}/views`, { viewId })

export function useBoardMembers(boardId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-members', id],
      enabled: !!id,
      queryFn: (): Promise<BoardMember[]> => getList<BoardMember>(`/api/boards/${id}/members`, 'members'),
    }
  })
}

/** Everyone who can see the board — its direct members and the owning team's
 *  (`?audience=1`): who a ticket @mention reaches, so who its pickers offer.
 *  Keyed under 'board-members', so a share or unshare refreshes it too. */
export function useBoardAudience(boardId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(boardId)
    return {
      queryKey: ['board-members', id, 'audience'],
      enabled: !!id,
      queryFn: (): Promise<BoardMember[]> => getList<BoardMember>(`/api/boards/${id}/members?audience=1`, 'members'),
    }
  })
}

export interface TaskUsage {
  promptTokens: number
  completionTokens: number
  cost: number
  unpricedTokens: number
  /** `includedTokens`: priced at $0 because the model is included in a plan. */
  perModel: Array<{ llmModel: string | null; tokens: number; cost: number | null; includedTokens?: number }>
}

/** Where a watch came from (`GET /api/tasks/{id}` `watcherOrigins`):
 *  `addedBy` names whoever added it when that was someone other than the
 *  watcher. Null for a person's own watch (and one from before anyone
 *  recorded who added a watch). A watch someone else added does not carry the
 *  ticket through a board its watcher set to Off; pressing Watch makes it
 *  theirs. */
export interface WatcherOrigin {
  watcher: string
  addedBy: { id: string; name: string } | null
}

export interface TaskFull {
  task: Task
  comments: TaskComment[]
  activity: TaskActivity[]
  watchers: string[]
  /** Absent from an api older than it. */
  watcherOrigins?: WatcherOrigin[]
  reviews: import('@/lib/task-const').QualityReview[]
  judgeReviews: JudgeReview[]
  blockedBy: TaskLink[]
  blocks: TaskLink[]
  usage: TaskUsage
}

export interface JudgeReview {
  id: string
  model: string | null
  verdict: 'pass' | 'revise' | 'escalate'
  summary: string
  issues: string[]
  createdAt: string
}

/** Warm the ticket cache from a card hover/press: by the time the modal's
 *  entrance finishes, the content is usually already there — the modal opens
 *  full, not skeleton-then-pop ("half-animated"). Same key+fn as useTask, so
 *  the modal's query resolves from cache. Fire-and-forget; staleTime keeps a
 *  hover from spamming the endpoint. */
export function prefetchTask(qc: import('@tanstack/svelte-query').QueryClient, taskId: string) {
  void qc.prefetchQuery({
    queryKey: ['task', taskId],
    queryFn: (): Promise<TaskFull | null> => getJsonOr404<TaskFull>(`/api/tasks/${taskId}`),
    staleTime: 15_000,
  })
}

export function useTask(taskId: MaybeGetter<string | null>) {
  return createQuery(() => {
    const id = resolve(taskId)
    return {
      queryKey: ['task', id],
      enabled: !!id,
      // 404 is a real answer here: the ticket was deleted, or the URL is stale.
      // Anything else (403/500) is a failure and must surface as one.
      queryFn: (): Promise<TaskFull | null> => getJsonOr404<TaskFull>(`/api/tasks/${id}`),
    }
  })
}

// ── Actions ──────────────────────────────────────────────────────────────────
export const createBoard = (name: string, teamId?: string | null) => postJson<{ board: Board }>('/api/boards', { name, teamId })
/** The access-loss preview for a prospective team move (owner only): who
 *  would lose sight of the board if it moved to `teamId` (null → Personal)
 *  right now. A read verb — the server answers and applies nothing. */
export const previewBoardTeamMove = (boardId: string, teamId: string | null) =>
  patchJson<{ preview: boolean; loseAccess: { userId: string; email: string | null; name: string | null }[] }>(
    `/api/boards/${boardId}`,
    { teamId, previewAccessLoss: true },
  )
/** Move a board between teams (null → personal). Owner only.
 *
 *  Refusals (400: unknown team, or the destination-membership rule — the
 *  mover must be ON the destination team) resolve to `{ error }` rather than
 *  throwing, because the caller is a drag handler that shows the message in
 *  an alert. It used to swallow the status entirely — a 403 resolved to
 *  `{}`, the rail said nothing, and the board quietly snapped back to its
 *  old team on the next refetch. */
export const moveBoardToTeam = async (boardId: string, teamId: string | null): Promise<{ error?: string }> => {
  try {
    await patchJson(`/api/boards/${boardId}`, { teamId })
    return {}
  } catch (e) {
    return { error: e instanceof Error ? e.message : `The server refused the move.` }
  }
}

/** The user-facing team move: preview who loses sight of the board, put that
 *  list in front of the mover, and only move on an explicit confirm. A team
 *  move changes who can SEE the board, so the confirm dialog must show the
 *  people it cuts off rather than silently revoking them (TALA-38). Resolves
 *  `{}` when nothing happened (cancel, or the caller is told why not) and
 *  `{ error }` when the move was refused — same contract as
 *  moveBoardToTeam, whose callers own the refetch. */
export const moveBoardWithPreview = async (
  boardId: string,
  teamId: string | null,
  targetLabel: string,
): Promise<{ error?: string }> => {
  let loseAccess: Awaited<ReturnType<typeof previewBoardTeamMove>>['loseAccess']
  try {
    ;({ loseAccess } = await previewBoardTeamMove(boardId, teamId))
  } catch (e) {
    return { error: e instanceof Error ? e.message : 'Could not preview who would lose access.' }
  }
  const names = loseAccess.map(lossName)
  const message = accessLossMessage(names)
  const ok = await confirm({
    title: `Move to ${targetLabel}?`,
    message,
    confirmLabel: `Move to ${targetLabel}`,
    danger: names.length > 0,
  })
  if (!ok) return {}
  return moveBoardToTeam(boardId, teamId)
}
export const createTask = (
  boardId: string,
  input: {
    title: string
    description?: string
    priority?: Priority
    effort?: Effort | null
    assignees?: string[]
    dueDate?: string | null
    startDate?: string | null
    color?: string | null
    estimatedHours?: number | null
    parentId?: string | null
    tags?: string[]
    /** The column to create it in (the board's intake when omitted). Its
     *  assignees never pick it: assigning moves nothing. */
    status?: string
  },
) => postJson<{ task: Task }>(`/api/boards/${boardId}/tasks`, input)

/** Move a ticket to another board (POST /api/tasks/{id}/move). `preview`
 *  answers what WOULD change and writes nothing — the confirm dialog reads it
 *  first. `status` is a key on the DESTINATION board; omitted, the server
 *  maps the column (same name, then category, then intake). Refusals reject
 *  with the server's sentence (400/403/409). */
export const moveTask = (taskId: string, input: { boardId: string; status?: string; preview?: boolean }) =>
  postJson<{ task?: Task; preview?: boolean; moved: MoveSummary }>(`/api/tasks/${taskId}/move`, input)

/** Open (or find) the ticket's discussion thread — the ensure route. Most
 *  tickets are read and moved, never discussed, so a thread is not created
 *  with the task: the first person to open a ticket's Discussion tab is what
 *  makes it exist. Idempotent — the second caller gets the same room. */
/** Find-or-open a ticket's discussion room — a channel linked to the task.
 *  Idempotent: the room exists once, the ensure returns it every time. */
export const openTaskDiscussion = (taskId: string) =>
  postJson<{ channelId: string }>(`/api/tasks/${taskId}/channel`)
export const deleteTask = (taskId: string) => delJson<{ ok: true }>(`/api/tasks/${taskId}`)

export const watchTask = (taskId: string, watcher: string) => postJson<{ ok: true }>(`/api/tasks/${taskId}/watchers`, { watcher })
export const unwatchTask = (taskId: string, watcher: string) => delJson<{ ok: true }>(`/api/tasks/${taskId}/watchers`, { watcher })
export const reviewTask = (taskId: string, status: 'approved' | 'rejected', notes?: string) =>
  postJson<{ ok: true }>(`/api/tasks/${taskId}/review`, { status, notes })

export const addDependency = (taskId: string, dependsOnId: string) =>
  postJson<{ ok: true }>(`/api/tasks/${taskId}/dependencies`, { dependsOnId })
export const removeDependency = (taskId: string, dependsOnId: string) =>
  delJson<{ ok: true }>(`/api/tasks/${taskId}/dependencies`, { dependsOnId })

/** Stop the ticket's live work session — the brake. Board-member gated
 *  server-side and idempotent: a ticket with no live session still answers
 *  `{ok:true}`, so a double-click or a stale chip costs nothing. Callers
 *  invalidate the work-session reads (`['work-session', taskId]`, the
 *  board's `['board-work-sessions']`) once it resolves, as they do for
 *  every other verb here. */
export async function stopWorkSession(taskId: string): Promise<void> {
  await postJson<{ ok: true }>(`/api/tasks/${taskId}/work-session/stop`)
}

// The patch literal below is the WIRE BODY — the shape routes/api/tasks.$id.ts
// validates with zod — and not server TaskPatch, deliberately. The two have
// drifted apart in both directions and each difference is load-bearing:
// `attachmentIds`/`refs` are what THIS UI sends, and the route resolves them
// (ACL-checked, never trusted from a client) into TaskPatch's `attachments`;
// TaskPatch's `statusNote` and `attachments` are server-internal and the wire
// schema strips them. Importing TaskPatch here would either drop the two
// fields the attachments UI sends or advertise two that silently do nothing.
export const updateTask = (
  taskId: string,
  patch: {
    title?: string
    description?: string | null
    status?: TaskStatus
    priority?: Priority
    effort?: Effort | null
    assignees?: string[]
    dueDate?: string | null
    startDate?: string | null
    color?: string | null
    tags?: string[]
    outcome?: string | null
    resolution?: string | null
    errorMessage?: string | null
    archived?: boolean
    estimatedHours?: number | null
    parentId?: string | null
    addTimeSpentSeconds?: number
    attachmentIds?: string[]
    refs?: Array<{ type: 'kb-doc' | 'artifact'; id: string }>
  },
) => putJson<{ task: Task }>(`/api/tasks/${taskId}`, patch)

export const renameBoard = (boardId: string, name: string) => patchJson<{ board: Board }>(`/api/boards/${boardId}`, { name })
export const setBoardJudgeMode = (boardId: string, judgeMode: 'inherit' | 'off' | 'advisory' | 'enforcing') =>
  patchJson<{ board: Board }>(`/api/boards/${boardId}`, { judgeMode })
export const archiveBoard = (boardId: string, archived: boolean) =>
  patchJson<{ board: Board }>(`/api/boards/${boardId}`, { archived })
export const deleteBoard = (boardId: string) => delJson<{ ok: true }>(`/api/boards/${boardId}`)
export const archiveTask = (taskId: string, archived: boolean) => updateTask(taskId, { archived })
export const shareBoard = (boardId: string, email: string, role: 'owner' | 'editor' | 'viewer') =>
  postJson<{ ok: true }>(`/api/boards/${boardId}/members`, { email, role })
export const unshareBoard = (boardId: string, userId: string) =>
  delJson<{ ok: true }>(`/api/boards/${boardId}/members`, { userId })
