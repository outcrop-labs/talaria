// The settings area's navigation: the sidebar's groups, the row that is
// "here", and what a search finds. PURE, like manage-area.ts which it builds
// on: NAV and the page tab tables arrive as arguments, because the modules
// that own them import Svelte files a node-env test cannot load.

import { appAccess, type AppGrantSubject, type ViewerGrants } from '@/lib/app-grants'
import { MANAGE_HOME, manageArea } from '@/lib/manage-area'
import type { NavItem, NavSection } from '@/lib/nav'
import { appManageItem, type AppManifestLike } from '@/lib/nav-sections'
import { activeAmong, isUnder, tabFromPath } from '@/lib/route-tabs'

export const SETTINGS_HOME = '/settings'
export const ADMIN_HOME = '/admin'

export type SettingsNavGroupId = 'personal' | 'workspace' | 'apps' | 'instance'

export interface SettingsNavRow {
  to: string
  label: string
  /** Set for rows that come from NAV or an app manifest (the app's own
   *  glyph). The sidebar keeps the icons of the rows this module names. */
  icon?: NavItem['icon']
  badge?: NavItem['badge']
}

export interface SettingsNavGroup {
  id: SettingsNavGroupId
  label: string
  rows: SettingsNavRow[]
}

/** A page's tabs, home tab first. A tab lives at its `to` when it names one.
 *  Otherwise the home tab lives at the page's own path and every other tab at
 *  `<page>/<id>`. */
export type SettingsPageTabs = Readonly<Record<string, ReadonlyArray<{ id: string; label: string; to?: string }>>>

/** The tabs of the pages that keep no tab table of their own. Each page
 *  renders its strip from here, so what search finds is what the page shows. */
export const AGENTS_TABS = [
  { id: 'agents', label: 'Agents' },
  { id: 'templates', label: 'Role templates' },
  { id: 'schedules', label: 'Schedules' },
] as const
export const MCP_TABS = [
  { id: 'internal', label: 'Built-in' },
  { id: 'external', label: 'External' },
] as const
export const TEMPLATES_TABS = [
  { id: 'ticket', label: 'Tickets' },
  { id: 'plan', label: 'Plans' },
] as const
export const APPS_TABS = [
  { id: 'installed', label: 'Installed' },
  { id: 'discover', label: 'Discover' },
] as const

export type InstanceTabId = 'org' | 'people' | 'agents' | 'git' | 'github' | 'search' | 'retrieval' | 'storage' | 'secrets' | 'security'
export interface InstanceTab {
  id: InstanceTabId
  label: string
  to: string
}
export interface InstancePage {
  /** The sidebar row's address, which is its first tab's. */
  to: string
  label: string
  blurb: string
  tabs: readonly InstanceTab[]
}

// Every Instance tab keeps the address it had when the nine were one strip
// under /admin, so a tab's address says nothing about which page holds it.
const instanceTab = (id: InstanceTabId, label: string): InstanceTab => ({ id, label, to: id === 'org' ? ADMIN_HOME : `${ADMIN_HOME}/${id}` })
const instancePage = (label: string, blurb: string, tabs: readonly [InstanceTab, ...InstanceTab[]]): InstancePage => ({
  to: tabs[0].to,
  label,
  blurb,
  tabs,
})

const ORGANIZATION = instancePage('Organization', 'Your business, how people sign in, and what each of them can do.', [
  instanceTab('org', 'General'),
  instanceTab('people', 'People'),
])
/** The Instance group's pages, in the sidebar's order. */
export const INSTANCE_PAGES: readonly InstancePage[] = [
  ORGANIZATION,
  instancePage('Agent policy', "How agents' work is checked, and the code, web and knowledge they can reach.", [
    instanceTab('agents', 'Oversight'),
    instanceTab('git', 'Git hosts'),
    // Every agent's repositories, permissions, tokens and requests on its
    // git hosts, in one place.
    instanceTab('github', 'GitHub access'),
    // Two kinds of search, named for what is searched.
    instanceTab('search', 'Web search'),
    instanceTab('retrieval', 'Knowledge search'),
  ]),
  instancePage('Data & security', 'Where files and secrets are kept, and how this instance is protected.', [
    instanceTab('storage', 'Storage'),
    // Its own tab, not a section of Security: the banner about unreadable
    // secrets links here.
    instanceTab('secrets', 'Secrets'),
    instanceTab('security', 'Security'),
  ]),
]
const INSTANCE_TAB_IDS = INSTANCE_PAGES.flatMap((p) => p.tabs.map((t) => t.id))

/** The Instance page and tab an address under /admin shows. An address that
 *  names no tab shows Organization's first, so the sidebar's lit row and the
 *  page agree on every address. */
export function instanceAt(pathname: string): { page: InstancePage; tab: InstanceTabId } {
  const tab = tabFromPath(pathname, ADMIN_HOME, INSTANCE_TAB_IDS, 'org')
  return { page: INSTANCE_PAGES.find((p) => p.tabs.some((t) => t.id === tab)) ?? ORGANIZATION, tab }
}

export const OWN_PAGE_TABS: SettingsPageTabs = {
  '/agents': AGENTS_TABS,
  '/mcp': MCP_TABS,
  '/templates': TEMPLATES_TABS,
  '/apps': APPS_TABS,
  ...Object.fromEntries(INSTANCE_PAGES.map((p) => [p.to, p.tabs])),
}

export interface SettingsNavMatch {
  to: string
  label: string
  /** The page a tab match belongs to, shown as "Observability › Cost". */
  parent?: string
  icon?: NavItem['icon']
  /** The sidebar row this match belongs to, which is where its icon comes from. */
  rowTo: string
  /** The sidebar group that row sits in. Matches come grouped, in the
   *  sidebar's order. */
  group: SettingsNavGroupId
}

export interface SettingsNav {
  groups: SettingsNavGroup[]
  /** The row that is "here", or null outside the area. */
  activePath: string | null
  /** Whether the route is in the settings area. The sidebar shows exactly then. */
  inside: boolean
}

export type SettingsNavApp = AppManifestLike & AppGrantSubject

const PERSONAL: SettingsNavRow[] = [
  { to: SETTINGS_HOME, label: 'Profile' },
  { to: '/settings/notifications', label: 'Notifications' },
  { to: '/settings/assistant', label: 'Assistant' },
  { to: '/settings/connections', label: 'Connections' },
  { to: '/settings/keys', label: 'API keys' },
]

/** The address of an app's settings tab. The Settings page reads it back. */
export const appSettingsPath = (slug: string): string => `/settings/app:${slug}`

export function settingsNav(
  core: NavSection[],
  apps: readonly SettingsNavApp[],
  viewer: ViewerGrants,
  pathname: string,
): SettingsNav {
  // Everything an installed app contributes sits together, app by app: its
  // settings tab, then its manage surface. `manageArea` has already applied
  // the grants, so an app's manage row is here only when it is in its items.
  const area = manageArea(core, apps, viewer, pathname)
  const granted = new Map(area.items.map((item) => [item.to, item]))
  const appManagePaths = new Set<string>()
  const appRows = apps.flatMap((a): SettingsNavRow[] => {
    const rows: SettingsNavRow[] = []
    if (appAccess(a, viewer).settings && a.surfaces.settings) {
      rows.push({ to: appSettingsPath(a.slug), label: a.surfaces.settings, icon: a.icon })
    }
    const manage = appManageItem(a)
    if (manage) {
      appManagePaths.add(manage.to)
      const item = granted.get(manage.to)
      if (item) rows.push({ to: item.to, label: item.label, icon: item.icon, badge: item.badge })
    }
    return rows
  })

  const workspace: SettingsNavRow[] =
    area.items.length > 0
      ? [
          { to: MANAGE_HOME, label: 'Overview' },
          ...area.items.filter((item) => !appManagePaths.has(item.to)).map(({ to, label, icon, badge }) => ({ to, label, icon, badge })),
        ]
      : []
  const instance: SettingsNavRow[] = viewer.isAdmin ? INSTANCE_PAGES.map(({ to, label }) => ({ to, label })) : []

  const groups: SettingsNavGroup[] = [
    { id: 'personal' as const, label: 'Personal', rows: PERSONAL },
    { id: 'workspace' as const, label: 'Workspace', rows: workspace },
    { id: 'apps' as const, label: 'App settings', rows: appRows },
    { id: 'instance' as const, label: 'Instance', rows: instance },
  ].filter((g) => g.rows.length > 0)

  const appSettings = appRows.filter((r) => !appManagePaths.has(r.to))
  const instanceHere = viewer.isAdmin && isUnder(pathname, ADMIN_HOME) ? instanceAt(pathname).page.to : null
  const outside = instanceHere ?? activeAmong(pathname, [...PERSONAL, ...appSettings].map((r) => r.to))
  const activePath = area.activePath ?? outside
  return { groups, activePath, inside: area.inside || outside !== null }
}

const KEYWORDS: Readonly<Record<string, readonly string[]>> = {
  [SETTINGS_HOME]: ['name', 'photo', 'avatar', 'title', 'time zone', 'timezone', 'model', 'account'],
  '/settings/notifications': ['email', 'digest', 'desktop', 'push', 'alerts', 'pause', 'quiet hours'],
  '/settings/assistant': ['agent', 'personality', 'voice', 'schedules', 'skills', 'memory'],
  '/settings/connections': ['google', 'github', 'accounts', 'integrations', 'oauth', 'sign in'],
  '/settings/keys': ['token', 'api', 'scripts', 'cli', 'limits'],
  [MANAGE_HOME]: ['dashboard', 'attention', 'activity', 'restart', 'fleet'],
  '/agents': ['fleet', 'roster', 'roles', 'schedules'],
  '/teams': ['groups', 'members', 'access'],
  // The page's first tab is Language models: the providers and the models
  // each offers. It was labelled "Providers" until the other model classes
  // joined, and that is still the word people search for, so it is a keyword
  // here — and a row keyword lands on the page's first tab, which is that tab.
  // Pricing is on that tab too, as a tab keyword, so the match names the tab.
  // The routers whose decision catalogs Decision models finds ("openrouter
  // decisions") are named here too: a bare router name is someone adding that
  // provider, so it lands here first and on Decision models second.
  '/models': ['llm', 'providers', 'endpoints', 'keys', 'openrouter', 'requesty', 'deepinfra', 'openai', 'vercel'],
  // The page is called Tools. The protocol's name is how people who know it look for it.
  '/mcp': ['mcp', 'model context protocol', 'servers', 'connectors', 'integrations'],
  '/templates': ['tickets', 'plans'],
  '/studio': ['skills', 'memory', 'teach'],
  '/observability': ['health', 'cost', 'spend', 'logs', 'usage'],
  '/apps': ['install', 'discover', 'catalog'],
  // "admin" is what the three Instance pages were called as one page.
  [ADMIN_HOME]: ['admin', 'instance', 'business', 'domain', 'email', 'google', 'sign-up', 'users', 'members', 'invites', 'permissions', 'password'],
  // Knowledge search's own words are on its tab (TAB_KEYWORDS), not here, so
  // "retrieval" lands on that tab rather than on Oversight.
  '/admin/agents': ['admin', 'instance', 'rules', 'judge', 'quality review', 'guardrails', 'coding subscriptions', 'check-ins', 'repositories', 'github', 'pull requests', 'searxng'],
  // LLM budgets moved to Models › Access & limits, and "limits" with them.
  '/admin/storage': ['admin', 'instance', 'files', 'uploads', 's3', 'bucket', 'replica', 'credentials', 'encryption', 'updates'],
}

/** Words a page tab is found by besides its label, keyed by the tab's
 *  address. A row's keywords land on the row, which is its page's first tab;
 *  these land on the tab itself. */
const TAB_KEYWORDS: Readonly<Record<string, readonly string[]>> = {
  // Where GitHub is connected: an admin looking for it types "github", not "git hosts".
  '/admin/git': ['github', 'forgejo', 'gitea', 'private key', 'connect'],
  '/admin/github': ['github', 'permissions', 'token', 'workflows', 'repositories', 'developer', 'installation'],
  // Each provider's dialog prices its models: a manual rate, included in a
  // plan, a retried lookup. The Cost tab lists what is unpriced and links
  // there, so these words find the place where the fix is.
  '/models': ['pricing', 'prices', 'unpriced', 'included in a plan'],
  // LLM budgets moved here from Data & security; the label says "limits".
  '/models/access': ['budget', 'budgets', 'llm budgets', 'spend cap', 'spending limit', 'ceilings'],
  // On the tab and not the Models row, so "jev" lands on Decision models
  // rather than on the page's first tab, where nothing says Jev. The hosts a
  // decision model is picked from are found by what they are, and a router's
  // decision catalog by "<router> decisions".
  '/models/decision': [
    'decision',
    'decisions',
    'decision model',
    'decision host',
    'decision hosts',
    'decision catalog',
    'jev',
    'typesafe',
    'system one',
    'systemone',
    'classifier',
    'tei',
    'openrouter decisions',
    'requesty decisions',
    'deepinfra decisions',
    'openai decisions',
    'vercel decisions',
  ],
  // The reranker and the embedding model moved here from Knowledge search.
  '/models/retrieval': ['rerank', 'reranker', 'embeddings', 'embedding model'],
  // The judge model is picked with every other model job, on Roles; Oversight
  // keeps Quality review's switch and stance, and "judge" finds both.
  '/models/roles': ['judge model'],
  // Where the index is built and repaired. "retrieval" finds it beside
  // Retrieval models, whose label says the word.
  '/admin/retrieval': ['retrieval', 'collections', 'index', 'backfill', 'rebuild', 'vector store', 'qdrant'],
}

/**
 * What a search finds: group by group in the sidebar's order, the rows whose
 * label or keywords contain the query, then the page tabs whose label or tab
 * keywords do. Only rows the viewer has are searched, so a tab of a page they
 * cannot open never shows.
 */
export function searchSettings(groups: readonly SettingsNavGroup[], tabs: SettingsPageTabs, query: string): SettingsNavMatch[] {
  const q = query.trim().toLowerCase()
  if (!q) return []
  const has = (text: string) => text.toLowerCase().includes(q)

  return groups.flatMap((g) => {
    const rowMatches = g.rows
      .filter((r) => has(r.label) || (KEYWORDS[r.to] ?? []).some(has))
      .map((r): SettingsNavMatch => ({ to: r.to, label: r.label, icon: r.icon, rowTo: r.to, group: g.id }))

    const tabMatches = g.rows.flatMap((r) =>
      (tabs[r.to] ?? []).flatMap((t, i): SettingsNavMatch[] => {
        const to = t.to ?? (i === 0 ? r.to : `${r.to}/${t.id}`)
        return (has(t.label) || (TAB_KEYWORDS[to] ?? []).some(has)) && t.label.toLowerCase() !== r.label.toLowerCase()
          ? [{ to, label: t.label, parent: r.label, icon: r.icon, rowTo: r.to, group: g.id }]
          : []
      }),
    )
    return [...rowMatches, ...tabMatches]
  })
}
