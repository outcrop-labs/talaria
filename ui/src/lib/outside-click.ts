// The outside-close tests both sanctioned shells make.
//
// Popover.svelte and DropdownMenu.svelte each wrote the same four lines: a
// document `mousedown` closes the panel unless the event landed inside the
// trigger (`ref`) or inside the panel. That, and what Escape does, must not
// differ between them — the other decisions (scroll, stacking) are what the
// shells exist to answer differently.

/** True when a document-level mousedown landed outside both the trigger and
 *  the panel — i.e. "this click closes us". A missing element is not a match:
 *  a panel that has not mounted yet must not swallow the click that opens it. */
export function outsidePointer(
  e: MouseEvent,
  ref: HTMLElement | undefined | null,
  panel: HTMLElement | undefined | null,
): boolean {
  const t = e.target as Node
  return !ref?.contains(t) && !panel?.contains(t)
}

/** The body of a shell's window keydown listener in the capture phase:
 *  Escape closes the open panel and goes no further. Every open Modal closes
 *  on an Escape that reaches the document, so a menu in a provider's dialog
 *  closed the dialog with it until the key was stopped here, before any
 *  document listener runs. ConfirmHost does the same for a confirm. */
export function escapeClosesPanel(e: KeyboardEvent, open: boolean, close: () => void): void {
  if (!open || e.key !== 'Escape' || e.defaultPrevented) return
  e.preventDefault()
  e.stopPropagation()
  close()
}
