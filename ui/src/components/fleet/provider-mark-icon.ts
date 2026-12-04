import { createRawSnippet, mount, unmount, type Snippet } from 'svelte'
import ProviderMark from './ProviderMark.svelte'

// ComboOption.icon is a zero-arg snippet; bridge a <ProviderMark> into one
// (createRawSnippet renders a shell, the component mounts inside it). One
// bridge for every picker that lists providers, so each draws the same mark.
export const markIcon = (provider: string, name?: string): Snippet =>
  createRawSnippet(() => ({
    render: () => '<span style="display:contents"></span>',
    setup(target) {
      const mark = mount(ProviderMark, { target, props: { provider, name } })
      return () => unmount(mark)
    },
  }))
