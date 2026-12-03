// Shared types + helpers for the MCP page (Mcp.svelte + its cards/modals) and
// the agent settings MCP tab, which browses and assigns the same registry.
import { createQuery } from '@tanstack/svelte-query'
import { BookOpen, FileBox, LayoutGrid } from '@lucide/svelte'
import { errorMessage, getJson, getList, postJson, putJson } from '@/lib/fetch-json'
import { iconDomains } from '@/lib/mcp-icon'
export { isInternalServer } from '@/lib/mcp-servers'
export {
  catalogLine,
  checkedLine,
  healthChecked,
  emptyHint,
  missingTools,
  serverStatus,
  staleAssignments,
  withoutMissing,
  type CatalogStatus,
  type ProbeRow,
  type ServerStatus,
} from '@/lib/mcp-status'
// The teams directory is one read app-wide (`@/lib/teams`); the MCP access
// dialog reaches it through this module like the page's other shared helpers.
export { useTeamsDirectory, type TeamDirectoryEntry } from '@/lib/teams'
export {
  composeHeader,
  composeHeaders,
  headerFields,
  literalHeaders,
  type HeaderDecl,
  type HeaderField,
} from '@/lib/mcp-headers'
import type { DotStatus } from '@/components/ui/chip'
import type { CatalogStatus, ProbeRow, ServerStatus } from '@/lib/mcp-status'
import type { CatalogLiveness, FeaturedConfigRow, FeaturedResponse, LibraryLive } from '@/lib/mcp-catalog'
export {
  addDomain,
  deadLine,
  featuredChips,
  hiddenDeadLine,
  isBareHost,
  livenessLine,
  showDeadLabel,
  toggleChip,
  type CatalogLiveness,
  type FeaturedChip,
  type FeaturedConfigRow,
  type FeaturedResponse,
  type LibraryLive,
  type StandInRow,
} from '@/lib/mcp-catalog'
import type { HeaderDecl } from '@/lib/mcp-headers'
export { repoFoundLine, repoInstallLink, type RepoHow } from '@/lib/mcp-repo'
import type { RepoHow } from '@/lib/mcp-repo'
export {
  checkedAgo,
  envMerge,
  envNameOk,
  lastRunFailed,
  readsWithoutAsking,
  runActive,
  runDetail,
  runLabel,
  runOutcome,
  serverNameProblem,
  updateAvailable,
  type UpkeepRow,
  type UpkeepRunRow,
} from '@/lib/mcp-upkeep'
import { runActive, type UpkeepRow } from '@/lib/mcp-upkeep'

/** A marketplace package install (npm/pypi/oci): how the runtime container
 *  is built. Declarations only — env values are sealed server-side. */
export interface LibraryPackageRow {
  kind: 'npm' | 'pypi' | 'oci'
  identifier: string
  version: string | null
  runtimeHint: string | null
  transport: 'stdio' | 'http'
  containerPort: number | null
  transportPath: string | null
  image: string
  runArgs: Array<{ type?: string; name?: string; value?: string; default?: string | null; placeholder?: string | null; description?: string | null; isRequired?: boolean }>
  declaredEnv: LibraryHeaderRow[]
  /** Set when the image is built on this instance from a repository rather
   *  than pulled or downloaded (`resolveRepo`). The api re-validates it and
   *  names the image itself. */
  build?: RepoBuildRow
  /** Where a repository install came from, whatever it resolved to: the
   *  link, the ref it follows, the commit installed. Updates re-read it. */
  source?: RepoSourceRow
  /** The api's pull/build state for the image (never sent by the UI). */
  pull?: { state: 'pulling' | 'building' | 'ready' | 'error'; error?: string | null; log?: string[] | null } | null
  /** Apply updates as they appear (the api's update check, through the same
   *  update run a person starts). */
  autoUpdate?: boolean
}

/** A repository install's origin, recorded for every outcome (server.json,
 *  a verified package, a Dockerfile, a generated container). */
export interface RepoSourceRow {
  url: string
  /** The branch, tag or commit it follows; null = the default branch. */
  ref: string | null
  path: string
  sha: string
  how: RepoHow
}

/** How a repository install builds its image: the repository at one pinned
 *  commit, built from its own Dockerfile or from a container Talaria writes
 *  for a Node or Python project. */
export interface RepoBuildRow {
  url: string
  ref: string | null
  sha: string
  /** The subdirectory the server lives in; "" = the repository root. */
  path: string
  recipe: 'dockerfile' | 'node' | 'python'
  dockerfile: string | null
  context: string
  /** What the built container runs (node/python recipes). */
  entry: string | null
  /** The base image pinned by digest at the first build (generated recipes). */
  base?: string | null
}

/** Where the OAuth app gets created, for providers the api has a row for. */
export interface OauthGuide {
  domain: string
  portal: string
  appName: string
  notes: string[]
}

export interface OauthMeta {
  dcr: boolean
  clientSet: boolean
  documentation: string | null
  /** The upstream's error code when it refused our registration (Vercel:
   *  "invalid_redirect_uri"); null when never refused or since cleared. */
  dcrRejected: string | null
  /** THE callback to register with the provider — computed by the api the
   *  same way the authorize request names it. */
  callbackUrl: string
  scopes: string[]
  scopesOverride: string[] | null
  guide: OauthGuide | null
}

export interface McpServerRow {
  id: string
  name: string
  label: string
  description: string | null
  url: string
  /** The NAMES of the stored org headers. Values are sealed at rest and
   *  never leave the api — not masked, absent. */
  headerKeys: string[]
  timeoutSecs: number | null
  enabled: boolean
  allAgents: boolean
  /** `google`: a Google Workspace MCP server from the pack (Admin → Org →
   *  Google Workspace MCP). Each agent speaks with its own Google principal;
   *  the row's address, credentials and mode are the pack's. */
  authMode: 'org' | 'per-user' | 'google'
  builtin: boolean
  appSlug: string | null
  /** App servers: why the app is not serving — turned off, failed its build,
   *  lost its mcp.ts. No agent carries the server meanwhile; its grants are
   *  kept. Null = serving. */
  appOff?: string | null
  oauthEnabled: boolean
  /** Header declarations captured at install (drive the credential forms). */
  requiredHeaders: HeaderDecl[]
  /** Package installs: the stored declarations doc (never env values). */
  package: LibraryPackageRow | null
  /** Package runtime state: pulling | building | error | ready | idle | stopped. */
  pkgStatus: string | null
  /** OAuth org connection state (null for header-auth servers). */
  orgConnected: boolean | null
  oauthMeta: OauthMeta | null
  /** What the last discovery said; null = never probed. */
  probe: ProbeRow | null
  tools: Array<{ name: string; description?: string }>
  toolsRefreshedAt: string | null
  assignments: Array<{ agentModel: string; tools: string[] | null }>
  userAccess: Array<{ userId: string; allowed: boolean; tools: string[] | null }>
  teamAccess: Array<{ teamId: string; allowed: boolean; tools: string[] | null }>
  /** Package servers: what runs, what updates follow, the last check and the
   *  update/rebuild/roll back run in flight or last finished. Computed by the
   *  api; null for servers that are not packages. */
  upkeep?: UpkeepRow | null
  /** Admins, package servers: the NAMES of the env variables set (values are
   *  sealed and never leave the api). */
  envKeys?: string[]
}

export const connectPopup = (serverId: string, scope: 'org' | 'me') =>
  window.open(`/api/mcp/oauth/start?server=${serverId}&scope=${scope}`, 'talaria-mcp-oauth', 'width=620,height=780')

/** The registry is an `agents.manage` read. A page a member can open passes
 *  `enabled`, so the request is only sent for someone who may make it. */
export function useMcpServers(enabled: () => boolean = () => true) {
  return createQuery(() => ({
    queryKey: ['mcp-servers'],
    // "No MCP servers yet" invites an admin to register one they may already
    // have. Only a genuine empty registry earns that screen.
    queryFn: (): Promise<McpServerRow[]> => getList<McpServerRow>('/api/mcp/servers', 'servers'),
    enabled: enabled(),
    // A build or an update runs on the api for minutes; the rows say how far
    // along it is. Ask again while one is in flight, and stop when none is.
    refetchInterval: (q: { state: { data?: McpServerRow[] } }) => (serversBusy(q.state.data) ? 4_000 : false),
  }))
}

/** Whether any row is mid-build, mid-pull or mid-run — what the list polls for. */
export const serversBusy = (rows: McpServerRow[] | undefined): boolean =>
  !!rows?.some((s) => s.pkgStatus === 'building' || s.pkgStatus === 'pulling' || runActive(s.upkeep?.run))

/** Where a registered server's mark might live, best first: the one rule
 *  for the Tools page and for the same server's row on Connections. */
export const serverMarkDomains = (s: Pick<McpServerRow, 'url' | 'oauthMeta'>): string[] =>
  iconDomains({ publisher: s.oauthMeta?.guide?.domain, url: s.url })

const OWN_MARKS = { boards: LayoutGrid, knowledge: BookOpen, files: FileBox } as const

/** A built-in server is a part of Talaria, so its mark is that part's own
 *  icon from the app's navigation. Null for any other server. */
export const ownMark = (s: { builtin: boolean; name: string }) =>
  s.builtin && s.name in OWN_MARKS ? OWN_MARKS[s.name as keyof typeof OWN_MARKS] : null

export async function patchServer(id: string, body: unknown): Promise<string | null> {
  try {
    await putJson<{ ok: true }>(`/api/mcp/servers/${id}`, body)
    return null
  } catch (e) {
    return errorMessage(e)
  }
}

// Scope dropdown sentinels: explicit states, not empty-placeholder magic.
export const ALL_TOOLS = '__all_tools__'
export const NO_ACCESS = '__no_access__'

/** What a scope selection means. Sentinels win over tool picks when NEWLY
 *  added; otherwise the tool subset stands. */
export function resolveScopePick(
  sel: string[],
  prev: { denied: boolean; tools: string[] | null },
): { denied: boolean; tools: string[] | null } {
  const pickedNone = sel.includes(NO_ACCESS) && !prev.denied
  if (pickedNone) return { denied: true, tools: null }
  const pickedAll = sel.includes(ALL_TOOLS) && (prev.denied || prev.tools !== null)
  if (pickedAll) return { denied: false, tools: null }
  const tools = sel.filter((t) => t !== ALL_TOOLS && t !== NO_ACCESS)
  return { denied: false, tools: tools.length ? tools : null }
}

export interface LibraryHeaderRow {
  name: string
  description: string | null
  isRequired: boolean
  isSecret: boolean
  placeholder: string | null
  default: string | null
  choices: string[] | null
  /** The registry's template ("Bearer {api_key}") — null when the whole
   *  header is user-supplied; a brace-free string is a fixed header. */
  value: string | null
  variables: Record<
    string,
    { description: string | null; isSecret: boolean; placeholder: string | null; default: string | null; choices: string[] | null }
  > | null
}

export interface LibraryServerRow {
  registryName: string
  title: string
  description: string | null
  url: string
  domain: string | null
  icon: string | null
  tier: 'first-party' | 'verified' | 'community'
  requiredHeaders: LibraryHeaderRow[]
  /** Package-shipping entries (no hosted endpoint): how to run them. */
  package: LibraryPackageRow | null
  /** The liveness job's last verdict; null = never checked. */
  live?: LibraryLive | null
}

export interface LibraryResponse {
  servers: LibraryServerRow[]
  /** Matching servers left out because the liveness job found them dead. */
  hiddenDead?: number
  catalog: CatalogStatus & { liveness?: CatalogLiveness }
}

export type TierFilter = 'all' | 'official' | 'verified' | 'community'
export type KindFilter = 'all' | 'hosted' | 'package'

/** The catalog read: the featured shelf for an empty query with no filters,
 *  a search otherwise. Both arms carry the catalog status. */
export function useMcpLibrary(params: () => { q: string; tier: TierFilter; kind: KindFilter; includeDead?: boolean }) {
  return createQuery(() => {
    const { q, tier, kind, includeDead = false } = params()
    const query = q.trim()
    const sp = new URLSearchParams()
    if (!query && tier === 'all' && kind === 'all') sp.set('featured', '1')
    else {
      if (query) sp.set('q', query)
      if (tier !== 'all') sp.set('tier', tier)
      if (kind !== 'all') sp.set('kind', kind)
    }
    if (includeDead) sp.set('includeDead', '1')
    return {
      queryKey: ['mcp-library', query, tier, kind, includeDead],
      queryFn: (): Promise<LibraryResponse> => getJson<LibraryResponse>(`/api/mcp/library?${sp.toString()}`),
      placeholderData: (prev: LibraryResponse | undefined) => prev,
      staleTime: 60_000,
    }
  })
}

export function useMcpCatalogStatus() {
  return createQuery(() => ({
    queryKey: ['mcp-library-status'],
    queryFn: async (): Promise<CatalogStatus> => (await getJson<LibraryResponse>('/api/mcp/library?featured=1')).catalog,
    staleTime: 15_000,
  }))
}

export const syncCatalog = () => postJson<{ ok: true; catalog: CatalogStatus }>('/api/mcp/library/sync')

/** Admin: the operator's featured-shelf edits. */
export function useMcpFeatured() {
  return createQuery(() => ({
    queryKey: ['mcp-library-featured'],
    queryFn: (): Promise<FeaturedResponse> => getJson<FeaturedResponse>('/api/mcp/library/featured'),
  }))
}

export const saveFeatured = (cfg: FeaturedConfigRow) => putJson<FeaturedResponse>('/api/mcp/library/featured', cfg)

/** Admin: one liveness batch now (the probes run behind the answer). */
export const runLivenessCheck = () => postJson<{ ok: true; running: boolean }>('/api/mcp/library/liveness')

export interface InstallOpts {
  headers?: Record<string, string>
  authMode?: 'org' | 'per-user'
  env?: Record<string, string>
  argValues?: Record<string, string>
  /** The registry name; the title's slug when absent. */
  name?: string
  /** Package fields the person chose in the dialog (HTTP instead of stdio
   *  for a Dockerfile that exposes a port). */
  packageOverride?: Partial<Pick<LibraryPackageRow, 'transport' | 'containerPort' | 'transportPath'>>
}

export interface InstallOutcome {
  serverId: string
  oauthMeta: OauthMeta | null
  /** OAuth without self-registration: the admin must create an app first. */
  needsOauthApp: boolean
  /** OAuth that self-registers: the org account can be connected right away. */
  needsConnect: boolean
  /** Discovery's refusal, verbatim — a 401 here is "needs credentials". */
  discoveryError: string | null
  needsCredentials: boolean
  /** A repository install whose image is building on this instance: there
   *  are no tools to discover yet — the api discovers them when the build
   *  finishes. */
  building?: boolean
}

/** What the marketplace knows about an entry it installed in this sitting:
 *  the registry row it became, and what that row still needs. */
export interface MarketplaceAdded {
  serverId: string
  state: 'ok' | 'needs-key' | 'connect' | 'needs-app' | 'failed'
  detail?: string
}

export const needsOauthApp = (m: OauthMeta | null) => !!m && !m.clientSet && (!m.dcr || !!m.dcrRejected)

/** Register a marketplace entry in the org registry and run discovery, so
 *  the caller learns in one step whether the server is usable, needs a key,
 *  or needs an OAuth connection. The POST's own failure (a taken name, a
 *  refused package flag) throws; discovery's does not. */
export async function installLibraryServer(l: LibraryServerRow, opts: InstallOpts): Promise<InstallOutcome> {
  const { server } = await postJson<{ server: { id: string; oauthMeta: OauthMeta | null } }>('/api/mcp/servers', {
    name: opts.name?.trim() || slugify(l.title),
    label: l.title,
    url: l.package ? undefined : l.url,
    description: l.description,
    headers: opts.headers,
    authMode: l.package ? 'org' : opts.authMode,
    requiredHeaders: l.requiredHeaders,
    // `source` rides inside the package as the resolver wrote it, so the
    // server knows where to look for updates.
    package: l.package ? { ...l.package, ...opts.packageOverride } : undefined,
    env: l.package ? opts.env : undefined,
    argValues: l.package ? opts.argValues : undefined,
    // The person chose "show unreachable" and picked this one: that is the
    // acknowledgement the api asks for before registering a dead endpoint.
    force: l.live?.state === 'dead' ? true : undefined,
  })
  const meta = server.oauthMeta
  const oauthApp = needsOauthApp(meta)
  const connect = !!meta && !oauthApp
  // A repository build runs behind the POST's answer; asking for tools now
  // would only answer "still building". The api discovers them itself once
  // the image is built.
  if (l.package?.build) {
    return { serverId: server.id, oauthMeta: meta, needsOauthApp: false, needsConnect: false, discoveryError: null, needsCredentials: false, building: true }
  }
  // An OAuth server cannot be asked for its tools before it is connected;
  // discovery would only answer the 401 the card already explains.
  const discoveryError = connect || oauthApp ? null : await patchServer(server.id, { refreshTools: true })
  return {
    serverId: server.id,
    oauthMeta: meta,
    needsOauthApp: oauthApp,
    needsConnect: connect,
    discoveryError,
    needsCredentials: !!discoveryError && /requires authentication/i.test(discoveryError) && !meta,
  }
}

/** What a repository link resolved to: the commit it was read at, how the
 *  server will run, and the catalog-shaped entry the install dialog takes. */
export interface RepoResolution {
  repo: {
    url: string
    ref: string | null
    sha: string
    /** The subdirectory the server lives in; "" = the repository root. */
    path: string
    how: RepoHow
    notes: string[]
    /** The port its Dockerfile EXPOSEs, when it does: the server may speak
     *  HTTP there instead of stdio. */
    exposes?: number | null
  }
  entry: LibraryServerRow & { verified?: boolean }
  /** Other ways the repository could run, each with why it is not the
   *  default (a published package nothing proves came from it). */
  alternatives?: RepoAlternative[]
  /** The server already installed from this repository (same link and
   *  folder), if any: the answer to a second install is an update. */
  installed?: { id: string; name: string; label: string; current: string } | null
}

export interface RepoAlternative {
  how: RepoHow
  label: string
  warning: string
  entry: LibraryServerRow & { verified?: boolean }
}

/** Admin: read a repository at one commit and say how its MCP server runs.
 *  A real shallow fetch — seconds, not milliseconds. The api's refusal (git's
 *  own words when the fetch fails) throws verbatim. */
export const resolveRepo = (url: string, ref?: string) =>
  postJson<RepoResolution>('/api/mcp/library/repo', { url, ref: ref?.trim() ? ref.trim() : undefined })

// ── keeping a package current ───────────────────────────────────────────────
// Every route is admin-only; the run itself is the api's (its state is the
// row's `upkeep`), so these only start things and read answers.

export interface UpdatePreview {
  from: string
  to: string
  upToDate: boolean
  compareUrl?: string | null
  how?: RepoHow | string | null
  /** The repository now runs another way than the installed version did. */
  howChanged?: { from: string; to: string } | null
  notes: string[]
  /** Variables the new version declares that are not set yet. */
  needsEnv: Array<{ name: string; description?: string | null; isRequired: boolean; isSecret: boolean }>
  tracks: string
}

export const checkUpdates = (id: string) => postJson<{ upkeep: UpkeepRow }>(`/api/mcp/servers/${id}/update/check`)
export const previewUpdate = (id: string, ref?: string | null) =>
  postJson<UpdatePreview>(`/api/mcp/servers/${id}/update/preview`, ref?.trim() ? { ref: ref.trim() } : {})
export const startUpdate = (id: string, body: { ref?: string; env?: Record<string, string> }) =>
  postJson<{ upkeep: UpkeepRow }>(`/api/mcp/servers/${id}/update`, body)
export const rebuildServer = (id: string) => postJson<{ upkeep: UpkeepRow }>(`/api/mcp/servers/${id}/rebuild`)
export const rollbackServer = (id: string) => postJson<{ upkeep: UpkeepRow }>(`/api/mcp/servers/${id}/rollback`)

/** A catalog tier's name. `word` is the settings area's, a quiet word on the
 *  publisher's line; `label` and `cls` are the mono chip the agent dialog
 *  still draws in comms. */
export const TIER_BADGE: Record<LibraryServerRow['tier'], { label: string; cls: string; word: string; hint: string }> = {
  'first-party': {
    label: 'official',
    cls: 'border-accent/50 text-accent',
    word: 'Official',
    hint: 'Published by the company itself, hosted on its own verified domain',
  },
  verified: { label: 'verified', cls: 'border-line text-muted', word: 'Verified', hint: 'Domain-verified publisher, hosted elsewhere' },
  community: {
    label: 'community',
    cls: 'border-line-subtle text-ink-dim', // voice-ok: the mono chip, for the agent dialog in comms
    word: 'Community',
    hint: 'Community-built (io.github namespace)',
  },
}

export const STATUS_DOT: Record<ServerStatus['tone'], DotStatus> = {
  muted: 'idle',
  warning: 'warn',
  danger: 'danger',
  success: 'ok',
}

export { addressHost as serverDomain } from '@/lib/mcp-icon'

export const slugify = (v: string) => v.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40)

/** A free-form header row in the credential forms. */
export interface HeaderRow {
  name: string
  value: string
}

export const emptyHeaderRow = (): HeaderRow => ({ name: '', value: '' })

/** Rows → the header map the api stores: named rows with a value, trimmed
 *  names, last duplicate wins. */
export function headersOfRows(rows: HeaderRow[]): Record<string, string> {
  const out: Record<string, string> = {}
  for (const r of rows) {
    const name = r.name.trim()
    if (name && r.value.trim()) out[name] = r.value
  }
  return out
}

/** "a, b c" → ["a", "b", "c"]; null when nothing is left — the scopes field. */
export function parseScopes(input: string): string[] | null {
  const scopes = input
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean)
  return scopes.length ? Array.from(new Set(scopes)) : null
}
