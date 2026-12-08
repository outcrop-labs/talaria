// FOCUS A FIELD WHEN IT MOUNTS, whatever held focus a moment before.
//
// Not the `autofocus` attribute. Svelte applies it only while focus is on
// <body> (its own rule), and a dialog opened from a menu item — "Add key" on a
// provider's row — mounts while that item still holds focus. The item is then
// removed with its menu, focus falls to <body>, and the field the dialog was
// opened for is not the one the cursor is in. This takes focus on the next
// frame, after the menu has closed and the dialog's portal has moved it into
// place, so the cursor lands where the person asked.
//
//   <Input {@attach takeFocus(autofocus)} … />

type Schedule = (run: () => void) => () => void

/** The next frame, or — where there is no window (a test) — the next task. */
const nextFrame: Schedule = (run) => {
  if (typeof requestAnimationFrame === 'function') {
    const id = requestAnimationFrame(run)
    return () => cancelAnimationFrame(id)
  }
  const id = setTimeout(run, 0)
  return () => clearTimeout(id)
}

/** An attachment that focuses its element once it is in place, when `on`. A
 *  field already holding focus is left alone; an element gone before the
 *  frame (the dialog closed at once) is never focused. */
export function takeFocus(on: boolean, schedule: Schedule = nextFrame) {
  return (node: HTMLElement): void | (() => void) => {
    if (!on) return
    return schedule(() => {
      if (!node.isConnected) return
      if (typeof document !== 'undefined' && document.activeElement === node) return
      node.focus()
    })
  }
}
