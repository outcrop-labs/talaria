// The settings area's sidebar reads this model, so its rules are pinned here.
// Fixtures are hand-built cores shaped like NAV, as in manage-area.test.ts.
import { describe, expect, it } from 'vitest'
import { MODEL_TABS } from '@/routes/app/models'
import type { NavSection } from './nav'
import { INSTANCE_PAGES, instanceAt, OWN_PAGE_TABS, searchSettings, settingsNav, type SettingsNavApp, type SettingsPageTabs } from './settings-nav'

const CORE: NavSection[] = [
  { id: 'work', items: [{ to: '/work', label: 'Work', icon: 'work' }] },
  {
    id: 'manage',
    title: 'Manage',
    items: [
      { to: '/agents', label: 'Agents', icon: 'agents' },
      { to: '/models', label: 'Models', icon: 'models' },
      { to: '/observability', label: 'Observability', icon: 'obs' },
    ],
  },
]
const TABS: SettingsPageTabs = {
  // The Models page's own table, as the sidebar passes it, so what search
  // finds there is what the page shows.
  '/models': MODEL_TABS,
  '/observability': [
    { id: 'overview', label: 'Overview' },
    { id: 'cost', label: 'Cost' },
  ],
  ...OWN_PAGE_TABS,
}
const admin = { isAdmin: true, denied: [] as string[], appGrants: [] as string[] }
const crm: SettingsNavApp = { slug: 'crm', icon: 'c', surfaces: { work: 'CRM', manage: 'CRM setup', settings: 'CRM' } }

const labels = (nav: ReturnType<typeof settingsNav>) =>
  Object.fromEntries(nav.groups.map((g) => [g.id, g.rows.map((r) => r.label)]))

describe('settingsNav groups', () => {
  it('gives an admin Personal, Workspace and Instance, in that order, and no App settings group with no app', () => {
    const nav = settingsNav(CORE, [], admin, '/manage')
    expect(nav.groups.map((g) => g.label)).toEqual(['Personal', 'Workspace', 'Instance'])
    expect(labels(nav)).toEqual({
      personal: ['Profile', 'Notifications', 'Assistant', 'Connections', 'API keys'],
      workspace: ['Overview', 'Agents', 'Models', 'Observability'],
      instance: ['Organization', 'Agent policy', 'Data & security'],
    })
  })

  it('puts every page an app contributes under App settings, between Workspace and Instance, with the app glyph', () => {
    const nav = settingsNav(CORE, [crm], admin, '/settings')
    expect(nav.groups.map((g) => g.label)).toEqual(['Personal', 'Workspace', 'App settings', 'Instance'])
    expect(nav.groups[2]!.rows).toEqual([
      { to: '/settings/app:crm', label: 'CRM', icon: 'c' },
      { to: '/x/crm/manage', label: 'CRM setup', icon: 'c', badge: undefined },
    ])
    expect(labels(nav).personal).toEqual(['Profile', 'Notifications', 'Assistant', 'Connections', 'API keys'])
    expect(labels(nav).workspace).toEqual(['Overview', 'Agents', 'Models', 'Observability'])
  })

  it("keeps each app's rows together, in the order the apps come", () => {
    const tms: SettingsNavApp = { slug: 'tms', icon: 't', surfaces: { manage: 'Load rules' } }
    const rates: SettingsNavApp = { slug: 'rates', icon: '$', surfaces: { settings: 'Rate Desk' } }
    const nav = settingsNav(CORE, [crm, tms, rates], admin, '/manage')
    expect(labels(nav).apps).toEqual(['CRM', 'CRM setup', 'Load rules', 'Rate Desk'])
  })
})

describe('settingsNav grants', () => {
  it('leaves a member with no manage grants only the Personal group', () => {
    const member = { isAdmin: false, denied: ['/agents', '/models', '/observability'], appGrants: [] }
    const nav = settingsNav(CORE, [crm], member, '/settings')
    expect(nav.groups.map((g) => g.id)).toEqual(['personal'])
  })

  it('drops a denied manage view and never shows an Instance page to a member', () => {
    const member = { isAdmin: false, denied: ['/models', '/observability'], appGrants: [] }
    const nav = settingsNav(CORE, [], member, '/agents')
    expect(labels(nav).workspace).toEqual(['Overview', 'Agents'])
    expect(nav.groups.some((g) => g.id === 'instance')).toBe(false)
    for (const path of ['/admin', '/admin/git', '/admin/secrets']) {
      expect(settingsNav(CORE, [], member, path), path).toMatchObject({ inside: false, activePath: null })
    }
  })

  it("shows an app's settings tab on its manage grant, and only then", () => {
    const granted = { isAdmin: false, denied: ['/agents', '/models', '/observability'], appGrants: ['/x/crm/manage'] }
    const theirs = settingsNav(CORE, [crm], granted, '/settings')
    expect(labels(theirs)).toMatchObject({ workspace: ['Overview'], apps: ['CRM', 'CRM setup'] })
    const workOnly = { ...granted, appGrants: ['/x/crm'] }
    expect(settingsNav(CORE, [crm], workOnly, '/settings').groups.map((g) => g.id)).toEqual(['personal'])
  })

  it('holds no app row when the grants could not be read', () => {
    const unreadable = { isAdmin: false, denied: [], appGrants: null }
    const rows = settingsNav(CORE, [crm], unreadable, '/settings').groups.flatMap((g) => g.rows.map((r) => r.to))
    expect(rows).not.toContain('/settings/app:crm')
    expect(rows).not.toContain('/x/crm/manage')
  })
})

describe('settingsNav active row', () => {
  it('lights Profile on /settings and the tab row on a settings tab', () => {
    expect(settingsNav(CORE, [], admin, '/settings')).toMatchObject({ inside: true, activePath: '/settings' })
    expect(settingsNav(CORE, [], admin, '/settings/keys')).toMatchObject({ inside: true, activePath: '/settings/keys' })
    expect(settingsNav(CORE, [crm], admin, '/settings/app:crm').activePath).toBe('/settings/app:crm')
    expect(settingsNav(CORE, [crm], admin, '/x/crm/manage')).toMatchObject({ inside: true, activePath: '/x/crm/manage' })
  })

  it('falls back to Profile on a settings address that names no row, as the page does', () => {
    expect(settingsNav(CORE, [], admin, '/settings/nonsense')).toMatchObject({ inside: true, activePath: '/settings' })
  })

  it('lights Overview on /manage and a manage view on anything nested in it', () => {
    expect(settingsNav(CORE, [], admin, '/manage').activePath).toBe('/manage')
    expect(settingsNav(CORE, [], admin, '/observability/cost').activePath).toBe('/observability')
  })

  it('lights the Instance page that holds the tab an /admin address names', () => {
    const lit = (path: string) => {
      const nav = settingsNav(CORE, [], admin, path)
      expect(nav.inside, path).toBe(true)
      return nav.groups.flatMap((g) => g.rows).find((r) => r.to === nav.activePath)?.label
    }
    for (const path of ['/admin', '/admin/people']) expect(lit(path), path).toBe('Organization')
    for (const path of ['/admin/agents', '/admin/git', '/admin/github', '/admin/search', '/admin/retrieval']) expect(lit(path), path).toBe('Agent policy')
    for (const path of ['/admin/storage', '/admin/secrets', '/admin/security']) expect(lit(path), path).toBe('Data & security')
  })

  it('lights Organization on an /admin address that names no tab, as the page shows it', () => {
    for (const path of ['/admin/nonsense', '/admin/git/extra']) {
      expect(settingsNav(CORE, [], admin, path), path).toMatchObject({ inside: true, activePath: '/admin' })
      expect(instanceAt(path), path).toMatchObject({ page: { label: 'Organization' }, tab: 'org' })
    }
  })

  it('is outside on work views', () => {
    for (const path of ['/work', '/home', '/boards/abc', '/x/crm', '/managers']) {
      expect(settingsNav(CORE, [crm], admin, path)).toMatchObject({ inside: false, activePath: null })
    }
  })

  it('is inside on Settings for a member who has no manage view at all', () => {
    const member = { isAdmin: false, denied: ['/agents', '/models', '/observability'], appGrants: [] }
    expect(settingsNav(CORE, [], member, '/settings/notifications')).toMatchObject({
      inside: true,
      activePath: '/settings/notifications',
    })
    expect(settingsNav(CORE, [], member, '/manage').inside).toBe(false)
  })
})

describe('searchSettings', () => {
  const groups = settingsNav(CORE, [crm], admin, '/manage').groups
  const found = (q: string) => searchSettings(groups, TABS, q).map((m) => (m.parent ? `${m.parent} › ${m.label}` : m.label))

  it('finds nothing for an empty query', () => {
    expect(searchSettings(groups, TABS, '   ')).toEqual([])
  })

  it('matches a row by label, whatever the case', () => {
    expect(found('NOTIF')).toEqual(['Notifications'])
  })

  it('matches a row by keyword', () => {
    expect(found('token')).toEqual(['API keys', 'Agent policy › GitHub access'])
    expect(found('invites')).toEqual(['Organization'])
  })

  it('matches a page tab and links to it', () => {
    expect(searchSettings(groups, TABS, 'roles')).toEqual([
      { to: '/agents', label: 'Agents', icon: 'agents', rowTo: '/agents', group: 'workspace' },
      { to: '/models/roles', label: 'Roles', parent: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' },
    ])
    expect(found('people')).toEqual(['Organization › People'])
  })

  it("links a page's home tab to the page itself", () => {
    expect(searchSettings(groups, TABS, 'general').at(-1)).toMatchObject({ to: '/admin', parent: 'Organization' })
    expect(searchSettings(groups, TABS, 'oversight').at(-1)).toMatchObject({ to: '/admin/agents', parent: 'Agent policy' })
  })

  it('finds every Instance tab under the page that holds it, at the address it always had', () => {
    const tabs = INSTANCE_PAGES.flatMap((p) => p.tabs.map((t) => ({ page: p.label, tab: t })))
    expect(tabs.map(({ tab }) => tab.to)).toEqual([
      '/admin',
      '/admin/people',
      '/admin/agents',
      '/admin/git',
      '/admin/github',
      '/admin/search',
      '/admin/retrieval',
      '/admin/storage',
      '/admin/secrets',
      '/admin/security',
    ])
    for (const { page, tab } of tabs) {
      expect(searchSettings(groups, TABS, tab.label), tab.label).toContainEqual(
        expect.objectContaining({ to: tab.to, label: tab.label, parent: page, group: 'instance' }),
      )
    }
    expect(found('secrets')).toEqual(['Data & security › Secrets'])
    expect(found('knowledge')).toEqual(['Agent policy › Knowledge search'])
  })

  it("finds Agent policy's GitHub access tab under the words its owner looks for, at the tab itself", () => {
    for (const q of ['github', 'GitHub', 'workflows', 'permissions', 'token', 'repositories']) {
      expect(found(q), q).toContain('Agent policy › GitHub access')
      expect(searchSettings(groups, TABS, q), q).toContainEqual(
        expect.objectContaining({ to: '/admin/github', label: 'GitHub access', parent: 'Agent policy', rowTo: '/admin/agents', group: 'instance' }),
      )
    }
    // The row keywords still land on the page's first tab, and the tab once.
    expect(found('workflows')).toEqual(['Agent policy › GitHub access'])
    expect(found('installation')).toEqual(['Agent policy › GitHub access'])
  })

  it("finds Agent policy's Git hosts tab, where GitHub is connected, under the words an admin looks for", () => {
    for (const q of ['github', 'GitHub', 'forgejo', 'gitea', 'private key', 'connect']) {
      expect(searchSettings(groups, TABS, q), q).toContainEqual(
        expect.objectContaining({ to: '/admin/git', label: 'Git hosts', parent: 'Agent policy', rowTo: '/admin/agents', group: 'instance' }),
      )
    }
    // GitHub finds where it is connected and where each agent's access is set.
    expect(found('github')).toEqual(expect.arrayContaining(['Agent policy › Git hosts', 'Agent policy › GitHub access']))
  })

  it('never finds the GitHub access tab for a viewer who cannot open Agent policy', () => {
    const member = { isAdmin: false, denied: [] as string[], appGrants: [] as string[] }
    const theirs = settingsNav(CORE, [], member, '/agents').groups
    for (const q of ['workflows', 'github', 'installation']) {
      expect(searchSettings(theirs, TABS, q).map((m) => m.to), q).not.toContain('/admin/github')
    }
  })

  it('finds the three Instance pages under the name they shared, which is no longer a label', () => {
    expect(found('admin')).toEqual(['Organization', 'Agent policy', 'Data & security'])
    expect(groups.flatMap((g) => g.rows.map((r) => r.label))).not.toContain('Admin')
  })

  it("finds the Models page under its first tab's old name, Providers, once, at the page", () => {
    // The tab is Language models now. The word people still search for is a
    // keyword of the row, and a row lands on its page's first tab.
    expect(MODEL_TABS[0]).toEqual({ id: 'models', label: 'Language models' })
    for (const q of ['providers', 'Providers', 'provider']) {
      expect(searchSettings(groups, TABS, q), q).toEqual([{ to: '/models', label: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' }])
    }
    expect(found('language models')).toEqual(['Models › Language models'])
    expect(searchSettings(groups, TABS, 'language').at(-1)).toMatchObject({ to: '/models', label: 'Language models', parent: 'Models' })
  })

  it('finds Decision models at its own tab, under the words its owner looks for', () => {
    for (const q of [
      'decision',
      'Decision models',
      'decisions',
      'jev',
      'JEV',
      'typesafe',
      'system one',
      'systemone',
      'classifier',
      'tei',
      'decision host',
      'Decision hosts',
      'decision model',
      'openrouter decisions',
      'OpenRouter decisions',
      'requesty decisions',
      'deepinfra decisions',
      'openai decisions',
      'OpenAI Decisions',
      'vercel decisions',
    ]) {
      expect(searchSettings(groups, TABS, q), q).toEqual([
        { to: '/models/decision', label: 'Decision models', parent: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' },
      ])
    }
  })

  it('sends a bare router name to Language models first, where that provider is added', () => {
    // "openrouter" is inside the tab keyword "openrouter decisions", so it
    // also finds Decision models, but second.
    for (const q of ['openrouter', 'OpenRouter', 'requesty', 'deepinfra', 'openai', 'OpenAI', 'vercel']) {
      expect(found(q), q).toEqual(['Models', 'Models › Decision models'])
    }
  })

  it('no longer sends a search for decisions to Agent policy, where the decision model was', () => {
    for (const q of ['decision', 'decisions', 'jev']) {
      expect(searchSettings(groups, TABS, q).map((m) => m.rowTo), q).not.toContain('/admin/agents')
    }
    // What still lives on Oversight is still found there. The judge model is
    // picked on Roles, so "judge" finds both.
    expect(found('judge')).toEqual(['Models › Roles', 'Agent policy'])
    expect(found('guardrails')).toEqual(['Agent policy'])
  })

  it('finds Retrieval models at its own tab, under the words for the models that moved there', () => {
    for (const q of ['rerank', 'reranker', 'Reranker', 'embedding', 'embeddings', 'embedding model', 'retrieval models']) {
      expect(searchSettings(groups, TABS, q), q).toEqual([
        { to: '/models/retrieval', label: 'Retrieval models', parent: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' },
      ])
    }
  })

  it('still finds Knowledge search, where the index is built and repaired, and never lands "retrieval" on Oversight', () => {
    expect(found('retrieval')).toEqual(['Models › Retrieval models', 'Agent policy › Knowledge search'])
    for (const q of ['retrieval', 'index', 'collections', 'backfill', 'rebuild', 'qdrant']) {
      expect(searchSettings(groups, TABS, q), q).toContainEqual({
        to: '/admin/retrieval',
        label: 'Knowledge search',
        parent: 'Agent policy',
        rowTo: '/admin/agents',
        group: 'instance',
      })
      // The Agent policy row lands on Oversight, which holds none of this.
      expect(searchSettings(groups, TABS, q).map((m) => m.to), q).not.toContain('/admin/agents')
    }
    for (const q of ['backfill', 'rebuild', 'qdrant']) expect(found(q), q).toEqual(['Agent policy › Knowledge search'])
  })

  it('finds where the judge model is picked under its name, apart from Quality review', () => {
    expect(found('judge model')).toEqual(['Models › Roles'])
    expect(found('quality review')).toEqual(['Agent policy'])
  })

  it('finds LLM budgets on Models › Access & limits, where they moved, and no longer on Data & security', () => {
    expect(MODEL_TABS.find((t) => t.id === 'access')).toEqual({ id: 'access', label: 'Access & limits' })
    const access = { to: '/models/access', label: 'Access & limits', parent: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' }
    for (const q of ['budget', 'budgets', 'Budgets', 'LLM budgets', 'limits', 'spend cap', 'access & limits']) {
      expect(searchSettings(groups, TABS, q), q).toContainEqual(access)
      expect(searchSettings(groups, TABS, q).map((m) => m.rowTo), q).not.toContain('/admin/storage')
    }
    for (const q of ['budget', 'spend cap']) expect(found(q), q).toEqual(['Models › Access & limits'])
    // An API key's own limits are still its owner's, on API keys.
    expect(found('limits')).toEqual(['API keys', 'Models › Access & limits'])
  })

  it('finds pricing on Models › Language models, where each provider prices its models', () => {
    for (const q of ['pricing', 'price', 'Prices', 'unpriced', 'included in a plan']) {
      expect(searchSettings(groups, TABS, q), q).toEqual([
        { to: '/models', label: 'Language models', parent: 'Models', icon: 'models', rowTo: '/models', group: 'workspace' },
      ])
    }
    // Cost still shows spend, and is found by it; pricing is not set there.
    expect(found('cost')).toEqual(['Observability', 'Observability › Cost'])
  })

  it('never finds budgets or pricing for a viewer who cannot open Models', () => {
    const member = { isAdmin: false, denied: ['/models'], appGrants: [] as string[] }
    const theirs = settingsNav(CORE, [], member, '/agents').groups
    for (const q of ['budget', 'spend cap', 'pricing', 'unpriced']) expect(searchSettings(theirs, TABS, q), q).toEqual([])
  })

  it('never finds Retrieval models or Knowledge search for a viewer who cannot open them', () => {
    const member = { isAdmin: false, denied: ['/models'], appGrants: [] as string[] }
    const theirs = settingsNav(CORE, [], member, '/agents').groups
    for (const q of ['rerank', 'embedding', 'retrieval', 'backfill']) expect(searchSettings(theirs, TABS, q), q).toEqual([])
  })

  it('never finds Decision models for a viewer who cannot open Models', () => {
    const member = { isAdmin: false, denied: ['/models'], appGrants: [] as string[] }
    const theirs = settingsNav(CORE, [], member, '/agents').groups
    for (const q of ['jev', 'decision', 'providers']) expect(searchSettings(theirs, TABS, q), q).toEqual([])
  })

  it('lists rows before tabs and does not repeat a page as its own tab', () => {
    expect(found('cost')).toEqual(['Observability', 'Observability › Cost'])
    expect(found('agents')).toEqual(['Agents'])
    expect(found('models')).toEqual(['Models', 'Models › Language models', 'Models › Decision models', 'Models › Retrieval models'])
  })

  it('says which group each match is in, and lists them in the order of the groups', () => {
    const where = (q: string) => searchSettings(groups, TABS, q).map((m) => `${m.group}: ${m.label}`)
    expect(where('crm')).toEqual(['apps: CRM', 'apps: CRM setup'])
    expect(where('model')).toEqual([
      'personal: Profile',
      'workspace: Models',
      'workspace: Language models',
      'workspace: Decision models',
      'workspace: Retrieval models',
      'workspace: Roles',
    ])
    expect(where('setup')).toEqual(['apps: CRM setup'])
  })

  it('never finds a tab of a page the viewer cannot open', () => {
    const member = { isAdmin: false, denied: ['/models', '/observability'], appGrants: [] }
    const theirs = settingsNav(CORE, [], member, '/agents').groups
    expect(searchSettings(theirs, TABS, 'cost')).toEqual([])
    expect(searchSettings(theirs, TABS, 'people')).toEqual([])
  })
})

describe('the tabs of pages with no table of their own', () => {
  const core: NavSection[] = [
    {
      id: 'manage',
      title: 'Manage',
      items: [
        { to: '/agents', label: 'Agents', icon: 'agents' },
        { to: '/mcp', label: 'Tools', icon: 'tools' },
        { to: '/templates', label: 'Templates', icon: 'templates' },
        { to: '/apps', label: 'Apps', icon: 'apps' },
      ],
    },
  ]
  const groups = settingsNav(core, [], admin, '/manage').groups
  const tabLinks = (q: string) =>
    searchSettings(groups, OWN_PAGE_TABS, q)
      .filter((m) => m.parent)
      .map((m) => m.to)

  it('finds every tab of Agents, Tools, Templates and Apps at its own address', () => {
    expect(tabLinks('role templates')).toEqual(['/agents/templates'])
    expect(tabLinks('schedules')).toEqual(['/agents/schedules'])
    expect(tabLinks('built-in')).toEqual(['/mcp'])
    expect(tabLinks('external')).toEqual(['/mcp/external'])
    expect(tabLinks('tickets')).toEqual(['/templates'])
    expect(tabLinks('plans')).toEqual(['/templates/plan'])
    expect(tabLinks('installed')).toEqual(['/apps'])
    expect(tabLinks('discover')).toEqual(['/apps/discover'])
  })

  it('finds Tools by its own name and by the protocol it is served over', () => {
    const rows = (q: string) =>
      searchSettings(groups, OWN_PAGE_TABS, q)
        .filter((m) => !m.parent)
        .map((m) => `${m.label} ${m.to}`)
    for (const q of ['tools', 'mcp', 'MCP', 'model context protocol', 'servers', 'integrations']) {
      expect(rows(q), q).toContain('Tools /mcp')
    }
  })
})
