// THE UPDATE AND CONFIGURE DIALOGS ARE URL STATE: /mcp/external?update=<name>
// and ?configure=<name> (UI-CONVENTIONS, "Deep links"), so an update can be
// handed to another admin as a link and survives a refresh. Package servers
// are always external, so both live on that tab (Mcp.svelte renders them and
// heals a link that lands elsewhere). Opening is a PUSH; closing drops the
// param. Kept out of mcp.ts so that module never pulls in the router.
import { navigate } from '@/router'

export type ServerDialog = 'update' | 'configure'

export const openServerDialog = (kind: ServerDialog, name: string) =>
  void navigate('/mcp/:tab', { params: { tab: 'external' }, search: { [kind]: name } })

export const closeServerDialog = () => void navigate('/mcp/:tab', { params: { tab: 'external' } })
