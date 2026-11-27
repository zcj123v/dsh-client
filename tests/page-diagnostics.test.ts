import { describe, expect, it, vi } from 'vitest'
import { installPageDiagnostics, pageSnapshotScript } from '../src/page-diagnostics'

// The injected script runs where `fetch`-less IPC is the only exit, so the
// tests drive it with a fake reporter and a fake clock-free page.
function fixture() {
  const sent: Array<Record<string, unknown>> = []
  const invoke = vi.fn((command: string, args: Record<string, unknown>) => { sent.push({ command, ...args }); return Promise.resolve(undefined) })
  const root = {
    __TAURI_INTERNALS__: { invoke },
    addEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }
  return { sent, root, invoke }
}

describe('installPageDiagnostics', () => {
  it('reports a script error with a masked message and the script basename only', () => {
    const { sent, root } = fixture()
    installPageDiagnostics(root as never)
    const handler = (root.addEventListener as ReturnType<typeof vi.fn>).mock.calls.find(c => c[0] === 'error')![1] as (e: { message: string; filename: string; lineno: number; colno: number; error?: unknown }) => void
    handler({ message: 'boom abcDEF1234567890xyz987654 at /x', filename: 'http://127.0.0.1:3080/plugins/a/b.js?rev=secret', lineno: 12, colno: 3 })
    expect(sent).toHaveLength(1)
    expect(sent[0]).toMatchObject({ command: 'report_page_error', kind: 'error', source: 'b.js', line: 12, column: 3 })
    expect(sent[0]!.message).toBe('boom <masked> at /x')
  })

  it('reports an unhandled rejection without inventing a source location', () => {
    const { sent, root } = fixture()
    installPageDiagnostics(root as never)
    const handler = (root.addEventListener as ReturnType<typeof vi.fn>).mock.calls.find(c => c[0] === 'unhandledrejection')![1] as (e: { reason: unknown }) => void
    handler({ reason: new Error('late failure') })
    handler({ reason: 'plain string reason' })
    expect(sent.map(s => s.kind)).toEqual(['rejection', 'rejection'])
    expect(sent[0]!.message).toBe('late failure')
    expect(sent[1]!.message).toBe('plain string reason')
    expect(sent[0]!.source).toBeNull()
  })

  it('caps messages and never throws when the reporter fails', () => {
    const { root, invoke } = fixture()
    installPageDiagnostics(root as never)
    invoke.mockImplementationOnce(() => Promise.reject(new Error('ipc down')))
    const handler = (root.addEventListener as ReturnType<typeof vi.fn>).mock.calls.find(c => c[0] === 'error')![1] as (e: { message: string }) => void
    expect(() => handler({ message: 'y'.repeat(2000) })).not.toThrow()
    expect(invoke.mock.calls[0]![1]).toMatchObject({ message: 'y'.repeat(400) })
  })

  it('retries on the same page when IPC was unavailable at document start', () => {
    const { root, invoke } = fixture()
    const internals = root.__TAURI_INTERNALS__
    ;(root as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = undefined
    installPageDiagnostics(root as never)
    expect(root.addEventListener).not.toHaveBeenCalled()
    root.__TAURI_INTERNALS__ = internals
    installPageDiagnostics(root as never)
    expect(root.addEventListener).toHaveBeenCalledTimes(2)
    expect(invoke).toBeDefined()
  })

  it('masks bearer credentials before they cross the IPC boundary', () => {
    const { sent, root } = fixture()
    installPageDiagnostics(root as never)
    const handler = (root.addEventListener as ReturnType<typeof vi.fn>).mock.calls.find(c => c[0] === 'unhandledrejection')![1] as (e: { reason: unknown }) => void
    handler({ reason: 'request failed: Bearer short-secret-value' })
    expect(sent[0]!.message).toBe('request failed: Bearer <masked>')
  })
})

describe('pageSnapshotScript', () => {
  it('lists registered tab kinds and boot entry ids, not their contents', async () => {
    const sent: Array<Record<string, unknown>> = []
    const fakeWindow = {
      __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => { sent.push({ command, ...args }); return Promise.resolve(undefined) } },
      __DSH_BOOT__: { entries: [{ id: '@deepseek-ai/dsh-client-ui-sidebar-documentpreview' }, { id: 'other' }] },
      __ModuleLoader__: {},
      __dshSidebarTabsForDiagnostics: { tabKinds: () => ['text', 'files'] },
      __dshDocumentPreviewState: 'apply-started',
    }
    // `return` must stay on the same line as the script: a newline after
    // `return` ends the statement and leaves the IIFE (with its `await`)
    // outside any async function.
    const run = new Function('window', `return ${pageSnapshotScript.trimStart()}`)
    await run(fakeWindow)
    expect(sent).toHaveLength(1)
    // The page reports registration order as-is; sorting and de-duplication
    // happen natively (see `normalize_snapshot`).
    expect(sent[0]).toMatchObject({
      command: 'report_page_snapshot',
      tabKinds: ['text', 'files'],
      bootEntries: ['@deepseek-ai/dsh-client-ui-sidebar-documentpreview', 'other'],
      loaderSeen: true,
      previewState: 'apply-started',
    })
    expect(JSON.stringify(sent[0])).not.toContain('entries')
  })

  it('reports snapshot IPC failures instead of returning an unexplained null', async () => {
    const sent: Array<Record<string, unknown>> = []
    const invoke = vi.fn((command: string, args: Record<string, unknown>) => {
      sent.push({ command, ...args })
      return command === 'report_page_snapshot' ? Promise.reject(new Error('snapshot ACL denied')) : Promise.resolve(undefined)
    })
    const run = new Function('window', `return ${pageSnapshotScript.trimStart()}`)
    await run({ __TAURI_INTERNALS__: { invoke } })
    expect(sent.some(item => item.command === 'report_page_error'
      && item.kind === 'error'
      && String(item.message).includes('snapshot ACL denied'))).toBe(true)  })

  it('reports an empty snapshot rather than throwing when the page exposes nothing', async () => {
    const sent: Array<Record<string, unknown>> = []
    const run = new Function('window', `return ${pageSnapshotScript.trimStart()}`)
    await run({ __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => { sent.push({ command, ...args }) } } })
    expect(sent[0]).toMatchObject({ command: 'report_page_snapshot', tabKinds: [], bootEntries: [], loaderSeen: false, previewState: 'unseen' })
  })
})
