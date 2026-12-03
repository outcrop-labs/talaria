// The upkeep actions a package server's card menu and its Manage dialog
// share: check for updates, rebuild, roll back. Each confirms what needs
// confirming, asks the api, and answers one sentence for the caller to show
// (or an error). The run itself is the api's; the list's polling shows it.
import { confirm } from '@/components/ui/confirm.svelte'
import { errorMessage } from '@/lib/fetch-json'
import { checkUpdates, rebuildServer, rollbackServer, type McpServerRow } from './mcp'

export interface ActionAnswer {
  note: string | null
  error: string | null
}

const ok = (note: string | null = null): ActionAnswer => ({ note, error: null })
const failed = (e: unknown): ActionAnswer => ({ note: null, error: errorMessage(e) })

/** Ask the source for its newest version now. */
export async function checkNow(s: McpServerRow): Promise<ActionAnswer> {
  try {
    const { upkeep } = await checkUpdates(s.id)
    if (upkeep.check?.error) return { note: null, error: `Could not check for updates: ${upkeep.check.error}` }
    const next = upkeep.check?.available
    return ok(next ? `${next.label} is available.` : `${upkeep.current} is the newest.`)
  } catch (e) {
    return failed(e)
  }
}

/** Build the image again (fresh base image, same source), pull it again, or
 *  restart the package — whichever this server's kind means by it. */
export async function rebuild(s: McpServerRow): Promise<ActionAnswer | null> {
  const built = !!s.package?.build
  const failedBuild = s.pkgStatus === 'error'
  const yes = await confirm({
    title: failedBuild ? 'Retry' : built ? 'Rebuild image' : 'Fetch the image again',
    message: failedBuild
      ? `Try ${built ? 'building' : 'fetching'} "${s.label}" again? It takes a few minutes, and the card shows how far along it is.`
      : built
        ? `Build "${s.label}" again from the same commit, on the newest base image? The current image keeps serving until the new one is ready, and stays as the version to roll back to.`
        : `Fetch "${s.label}" again and restart it? The current version keeps serving until the new one is ready.`,
    confirmLabel: failedBuild ? 'Retry' : built ? 'Rebuild' : 'Fetch again',
  })
  if (!yes) return null
  try {
    await rebuildServer(s.id)
    return ok()
  } catch (e) {
    return failed(e)
  }
}

/** Put the previous version back. */
export async function rollBack(s: McpServerRow): Promise<ActionAnswer | null> {
  const to = s.upkeep?.previous
  if (!to) return null
  const yes = await confirm({
    title: 'Roll back',
    message: `Roll "${s.label}" back to ${to}? It restarts on that version and lists its tools again. ${s.upkeep?.current ?? 'The current version'} stays as the version to go forward to.`,
    confirmLabel: 'Roll back',
  })
  if (!yes) return null
  try {
    await rollbackServer(s.id)
    return ok()
  } catch (e) {
    return failed(e)
  }
}
