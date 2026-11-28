import { describe, expect, it } from 'vitest'
import { createRequire } from 'node:module'
import { existsSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'
import { installFileActionsBridge } from '../src/file-actions'

// The real Cordis is not a client dependency; it ships inside the DSH
// runtime. These tests load it read-only from the installed runtime so the
// hooks are exercised against the exact service semantics the page uses.
// When it is absent the tests are skipped loudly rather than silently green.
const CORDIS_CANDIDATES = [
  process.env.DSH_CORDIS_LIB,
  join(homedir(), '.local/share/dsh-fleet/runtime/lib/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai/cordis/lib/index.js'),
].filter((candidate): candidate is string => typeof candidate === 'string')
const cordisLib = CORDIS_CANDIDATES.find(candidate => existsSync(candidate))
type CordisModule = { Context: new () => { plugin(module: { name: string; inject?: string[]; apply(ctx: any): void }): void } }
const loadCordis = () => createRequire(import.meta.url)(cordisLib!) as CordisModule

const SIDEBAR_ID = '@deepseek-ai/dsh-client-ui-sidebar-right'
const PREVIEW_ID = '@deepseek-ai/dsh-client-ui-sidebar-documentpreview'
type Registration = { id: string; factory: (require: unknown) => unknown; rev?: string }

/**
 * Reproduce the page's real ordering: the initialization script runs at
 * document start and installs the loader accessor BEFORE the page's inline
 * script assigns `window.__ModuleLoader__`. Assigning afterwards is what
 * triggers the wrap; a plain object present from the start would not.
 */
function makePage() {
  const registered = new Map<string, Registration>()
  const root = {
    __TAURI_INTERNALS__: { invoke: () => Promise.resolve(undefined) },
  } as unknown as Window & typeof globalThis
  installFileActionsBridge(root)
  Object.assign(root, {
    __ModuleLoader__: { load(record: Registration) { registered.set(record.id, record) } },
  })
  return { root, registered }
}

/** The official shapes: the sidebar is an inject dependency of documentpreview. */
function officialLikeModules() {
  return new Map<string, Registration>([
    [SIDEBAR_ID, {
      id: SIDEBAR_ID,
      factory: () => ({
        inject: [],
        apply(ctx: { reflect: { provide(name: string, value: unknown): void } }) {
          ctx.reflect.provide('sidebarRightTabs', { entries: () => [] })
        },
      }),
    }],
    [PREVIEW_ID, {
      id: PREVIEW_ID,
      factory: () => ({
        inject: ['sidebarRightTabs'],
        apply(ctx: { reflect: { provide(name: string, value: unknown): void }; documentPreviews?: unknown }) {
          const previews = { register: () => () => {} }
          ctx.reflect.provide('documentPreviews', previews)
          // The line that threw in the client: a service the plugin just
          // provided must be readable on its own context.
          if (ctx.documentPreviews !== previews) throw new Error('documentPreviews not readable on its own context')
        },
      }),
    }],
  ])
}

/** Cordis activates a plugin on a later tick; wait for it. */
const settle = () => new Promise<void>(resolve => setTimeout(resolve, 40))

function materialize(root: Window, registration: Registration) {
  ;(root as unknown as { __ModuleLoader__: { load(record: Registration): void } }).__ModuleLoader__.load(registration)
  return registration.factory({}) as { inject?: string[]; apply(ctx: unknown): void }
}

describe.skipIf(!cordisLib)('hooks against the real Cordis runtime', () => {
  it('lets documentpreview read back the service it provides, after the sidebar hook ran', async () => {
    const { Context } = loadCordis()
    const ctx = new Context()
    const { root } = makePage()
    for (const id of [SIDEBAR_ID, PREVIEW_ID]) {
      const plugin = materialize(root, officialLikeModules().get(id)!)
      ctx.plugin({ name: id, inject: plugin.inject ?? [], apply: plugin.apply })
    }
    await settle()
    expect(root.__dshDocumentPreviewState).toBe('apply-returned')
  })

  it('does not leak a wrapped provide onto an unrelated sibling module', async () => {
    const { Context } = loadCordis()
    const ctx = new Context()
    const { root } = makePage()
    for (const id of [SIDEBAR_ID, PREVIEW_ID]) {
      const plugin = materialize(root, officialLikeModules().get(id)!)
      ctx.plugin({ name: id, inject: plugin.inject ?? [], apply: plugin.apply })
    }
    await settle()
    // A module the client never wraps must still own its own provide: the
    // hook may observe calls, not redirect them onto another fiber.
    const bystander: string[] = []
    ctx.plugin({ name: 'bystander', inject: [], apply(pluginCtx: { reflect: { provide(name: string, value: unknown): void }; bystander?: unknown }) {
      pluginCtx.reflect.provide('bystanderService', { ok: true })
      bystander.push(pluginCtx.bystanderService?.ok === true ? 'own' : 'foreign')
    } })
    await settle()
    expect(bystander).toEqual(['own'])
  })
})
