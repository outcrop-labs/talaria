// Connecting a GitHub host (docs/WORKBENCH.md, "Git hosts, the operator's
// choice"). A GitHub host does nothing until it is connected, and its App ID,
// private key and installations, or its access token, live in one dialog:
// the host's connection. Three doors lead there and none is behind a menu —
// adding a GitHub host opens it, a host that is not connected ends its row in
// Connect, and the host's own dialog has the button. Each chapter makes its
// own host on an address nobody serves (a host that is not connected is never
// dialled), and the hook after it removes the host even when it timed out.
import { expect, test, type Page } from '@playwright/test'
import { Api, RUN } from './support'

interface Seeded {
  id: string
  name: string
}

const hostsUrl = '/api/workbench/git-hosts'
const made: string[] = []

function hostFor(chapter: string): Seeded & { baseUrl: string } {
  const id = `e2e-${chapter}-${RUN}`
  made.push(id)
  return { id, name: `E2E ${chapter} ${RUN}`, baseUrl: `https://${chapter}-${RUN}.example.invalid` }
}

test.afterEach(async ({ request }) => {
  const api = new Api(request)
  for (const id of made.splice(0)) await api.del(`${hostsUrl}/${id}`).catch(() => {})
})

const dialog = (page: Page, title: string) => page.getByRole('dialog').filter({ hasText: title })

/** The connection dialog, with the fields that connect a GitHub App. */
async function expectConnection(page: Page, host: Seeded) {
  const connect = dialog(page, `Connect ${host.name}`)
  await expect(connect).toBeVisible()
  await expect(connect.getByLabel('App ID', { exact: true })).toBeVisible()
  await expect(connect.getByLabel('App private key', { exact: true })).toBeVisible()
  await expect(connect.getByRole('button', { name: 'Setup guide' })).toBeVisible()
  return connect
}

test('adding a GitHub host opens its connection, and its row then ends in Connect', async ({ page }) => {
  const host = hostFor('add')
  await page.goto('/admin/git')
  await page.getByRole('button', { name: 'Add host' }).click()
  const add = dialog(page, 'Add git host')
  await add.getByRole('button', { name: 'GitHub', exact: true }).click()
  await add.getByLabel('Name', { exact: true }).fill(host.name)
  await add.getByLabel('Base URL', { exact: true }).fill(host.baseUrl)
  await add.getByLabel('Id', { exact: true }).fill(host.id)
  await add.getByRole('button', { name: 'Add host' }).click()

  const connect = await expectConnection(page, host)
  // The other method is one switch away, in the same dialog.
  await connect.getByRole('button', { name: 'Access token', exact: true }).click()
  await expect(connect.getByLabel('Access token', { exact: true })).toBeVisible()
  await connect.getByRole('button', { name: 'Cancel' }).click()
  await expect(dialog(page, `Connect ${host.name}`)).toHaveCount(0)

  // Closed without connecting: the row says so and names the way in, at rest.
  await page.mouse.move(0, 0)
  const row = page.getByTestId('git-host').filter({ hasText: host.name })
  await expect(row).toContainText('Not connected')
  await expect(row.getByRole('button', { name: `Connect ${host.name}` })).toBeVisible()
})

test("a host that is not connected opens its connection from its row and from its own dialog, and the guide is there", async ({ page, request }) => {
  const api = new Api(request)
  const host = hostFor('row')
  await api.post(hostsUrl, { id: host.id, kind: 'github', name: host.name, baseUrl: host.baseUrl })
  await page.goto('/admin/git')
  const row = page.getByTestId('git-host').filter({ hasText: host.name })
  await expect(row).toContainText('Not connected')

  // The row's own button.
  await row.getByRole('button', { name: `Connect ${host.name}` }).click()
  let connect = await expectConnection(page, host)
  await connect.getByRole('button', { name: 'Setup guide' }).click()
  const guide = dialog(page, 'GitHub setup guide')
  await expect(guide).toBeVisible()
  await expect(guide.getByRole('link', { name: 'github.com/settings/apps/new' })).toBeVisible()
  await guide.getByRole('button', { name: 'Done' }).click()
  // The guide hands the connection back.
  connect = await expectConnection(page, host)
  await connect.getByRole('button', { name: 'Cancel' }).click()

  // Clicking the row opens the host; its dialog hands over to the connection.
  await row.getByRole('button', { name: `Edit ${host.name}` }).click()
  const edit = dialog(page, 'Save host')
  await expect(edit).toBeVisible()
  await edit.getByRole('button', { name: 'Connect', exact: true }).click()
  await expect(dialog(page, 'Save host')).toHaveCount(0)
  await expectConnection(page, host)
})
