import { flushSync, mount, unmount, type Component } from 'svelte'
import { afterEach } from 'vitest'

let app: Record<string, unknown> | undefined

afterEach(() => {
  if (app) unmount(app)
  app = undefined
  document.body.innerHTML = ''
})

export function show<P extends Record<string, unknown>>(page: Component<P>, props: P) {
  app = mount(page, { target: document.body, props })
}

export async function settle() {
  for (let i = 0; i < 8; i++) await Promise.resolve()
  flushSync()
}

/** The control whose label reads `name`. */
export function control(name: string): HTMLInputElement {
  const label = [...document.querySelectorAll('label')].find((l) => l.textContent?.includes(name))
  const input = label?.querySelector('input, select') ?? (label?.htmlFor ? document.getElementById(label.htmlFor) : null)
  if (!input) throw new Error(`no control labelled ${name}`)
  return input as HTMLInputElement
}

export function button(name: string): HTMLButtonElement | undefined {
  return [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === name)
}

export function text(): string {
  return document.body.textContent ?? ''
}
