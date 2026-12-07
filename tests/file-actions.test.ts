import { afterEach, describe, expect, it, vi } from 'vitest'
import { installFileActionsBridge } from '../src/file-actions'

const url = 'https://node.example:8443/api/file?id=artifact'

function fixture() {
  const invoke = vi.fn().mockResolvedValue({ status: 'saved', path: '/Users/test/Downloads/artifact.apk' })
  const root = { __TAURI_INTERNALS__: { invoke } }
  return { invoke, root }
}

describe('installFileActionsBridge', () => {
  afterEach(() => { vi.useRealTimers() })

  it.each(['download', 'saveAs'] as const)('forwards a %s request with only the native request fields', async mode => {
    const { invoke, root } = fixture()
    const actions = installFileActionsBridge(root)

    const result = await actions.save({
      url,
      name: 'artifact.apk',
      mediaType: 'application/vnd.android.package-archive',
      mode,
      token: 'TOKEN_SENTINEL',
      cookie: 'COOKIE_SENTINEL',
      path: '/private/choice.apk',
      read: () => Promise.reject(new Error('must not read through the page')),
    })

    expect(result).toEqual({ status: 'saved', path: '/Users/test/Downloads/artifact.apk' })
    expect(invoke).toHaveBeenCalledOnce()
    expect(invoke).toHaveBeenCalledWith('save_download', {
      request: { url, name: 'artifact.apk', mediaType: 'application/vnd.android.package-archive', mode },
    })
    const serialized = JSON.stringify(invoke.mock.calls[0])
    expect(serialized).not.toContain('TOKEN_SENTINEL')
    expect(serialized).not.toContain('COOKIE_SENTINEL')
    expect(serialized).not.toContain('/private/choice.apk')
    expect(serialized).not.toContain('read')
  })

  it('omits optional fields instead of forwarding undefined or unknown values', async () => {
    const { invoke, root } = fixture()
    const actions = installFileActionsBridge(root)

    await actions.save({ url, mode: 'download', token: 'never-forward', path: '/tmp/never' })

    expect(invoke).toHaveBeenCalledWith('save_download', { request: { url, mode: 'download' } })
  })

  it.each([
    [{ url: '', mode: 'download' }, 'empty URL'],
    [{ url: '   ', mode: 'download' }, 'blank URL'],
    [{ url: '/api/file', mode: 'download' }, 'relative URL'],
    [{ url: 'file:///tmp/artifact.apk', mode: 'download' }, 'file URL'],
    [{ url: 'blob:https://node.example/id', mode: 'download' }, 'blob URL'],
    [{ url: `${url}#access_token=FRAGMENT_SENTINEL`, mode: 'download' }, 'fragment credentials'],
    [{ url: `${url}#`, mode: 'download' }, 'empty fragment'],
    [{ url, mode: 'delete' }, 'unknown mode'],
    [{ url, mode: 'download', name: 42 }, 'non-string name'],
    [{ url, mode: 'download', mediaType: 42 }, 'non-string media type'],
  ])('rejects %s before native IPC', async request => {
    const { invoke, root } = fixture()
    const actions = installFileActionsBridge(root)

    await expect(actions.save(request)).rejects.toThrow()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('does not replace an installed bridge when initialization runs again', () => {
    const { invoke, root } = fixture()
    const first = installFileActionsBridge(root)
    const second = installFileActionsBridge(root)

    expect(second).toBe(first)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('keeps clipboard image reads explicitly unsupported', async () => {
    const { invoke, root } = fixture()
    const actions = installFileActionsBridge(root)

    await expect(actions.readClipboardImage(url)).rejects.toThrow(/unsupported/i)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('emits fixed stage titles and asynchronously restores the original title without sensitive values', async () => {
    vi.useFakeTimers()
    const titles: string[] = []
    let title = 'ORIGINAL_TITLE_SENTINEL'
    const document = {
      get title() { return title },
      set title(value: string) { titles.push(value); title = value },
    }
    const invoke = vi.fn().mockResolvedValue({ status: 'saved', path: '/Users/test/Downloads/private.apk' })
    const root = { __TAURI_INTERNALS__: { invoke }, document }
    const actions = installFileActionsBridge(root)

    await actions.save({ url: `${url}&token=URL_SENTINEL`, name: 'artifact.apk', mode: 'download', cookie: 'COOKIE_SENTINEL' })

    const stages = titles.filter(value => value.startsWith('[dsh-download] '))
    expect(stages).toEqual([
      '[dsh-download] bridge-install',
      '[dsh-download] save-request',
      '[dsh-download] save-ipc-start',
      '[dsh-download] save-ipc-saved',
    ])
    expect(document.title).toBe('[dsh-download] save-ipc-saved')
    expect(titles).toHaveLength(stages.length)
    await vi.advanceTimersByTimeAsync(50)
    expect(document.title).toBe('ORIGINAL_TITLE_SENTINEL')
    expect(titles).toHaveLength(stages.length + 1)
    expect(titles.at(-1)).toBe('ORIGINAL_TITLE_SENTINEL')
    const output = JSON.stringify(stages)
    for (const sentinel of ['URL_SENTINEL', 'COOKIE_SENTINEL', url, '/Users/test/Downloads/private.apk', 'ORIGINAL_TITLE_SENTINEL']) {
      expect(output).not.toContain(sentinel)
    }
  })

  it('distinguishes rejected URLs and remote IPC rejection without leaking error text', async () => {
    vi.useFakeTimers()
    const titles: string[] = []
    let title = 'original'
    const document = {
      get title() { return title },
      set title(value: string) { titles.push(value); title = value },
    }
    const invoke = vi.fn()
      .mockRejectedValueOnce(new Error('Command not allowed by ACL; URL_SENTINEL COOKIE_SENTINEL'))
    const root = { __TAURI_INTERNALS__: { invoke }, document }
    const actions = installFileActionsBridge(root)

    await expect(actions.save({ url: 'file:///tmp/SECRET_SENTINEL', mode: 'download' })).rejects.toThrow()
    expect(titles.filter(value => value.startsWith('[dsh-download] '))).toContain('[dsh-download] save-url-rejected')
    expect(invoke).not.toHaveBeenCalled()

    await expect(actions.save({ url, mode: 'download' })).rejects.toThrow()
    expect(titles.filter(value => value.startsWith('[dsh-download] ')).at(-1)).toBe('[dsh-download] save-ipc-acl-rejected')
    expect(document.title).toBe('[dsh-download] save-ipc-acl-rejected')
    await vi.advanceTimersByTimeAsync(50)
    expect(document.title).toBe('original')
    const output = JSON.stringify(titles.filter(value => value.startsWith('[dsh-download] ')))
    expect(output).not.toContain('URL_SENTINEL')
    expect(output).not.toContain('COOKIE_SENTINEL')
    expect(output).not.toContain('SECRET_SENTINEL')
    expect(output).not.toContain('Command not allowed')
  })

  it('reports an initialization-time missing native IPC bridge through an asynchronously restored title', () => {
    vi.useFakeTimers()
    const titles: string[] = []
    let title = 'original'
    const document = {
      get title() { return title },
      set title(value: string) { titles.push(value); title = value },
    }

    expect(() => installFileActionsBridge({ document })).toThrow('Native file actions are unavailable')
    expect(titles).toEqual(['[dsh-download] bridge-ipc-unavailable'])
    expect(document.title).toBe('[dsh-download] bridge-ipc-unavailable')
    vi.advanceTimersByTime(50)
    expect(titles).toEqual(['[dsh-download] bridge-ipc-unavailable', 'original'])
    expect(document.title).toBe('original')
  })
})

describe('installFileActionsBridge without native save (Windows)', () => {
  // `save_download` is macOS-only: with the flag false the bridge must not
  // expose root.dshDesktop.fileActions nor wrap the official ui-file-actions
  // registration, so the official save keeps running and never reaches an
  // unknown command. The diagnostics hooks and loader timing still install.
  function officialModule() {
    const officialRead = vi.fn(async () => ({ ok: true }))
    const officialSave = vi.fn(async (source: { read: () => Promise<unknown> }) => {
      await source.read()
      return { status: 'saved' }
    })
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-file-actions',
      factory: () => ({
        inject: [],
        apply(ctx: { provide: (n: string, v: unknown) => void }) {
          ctx.provide('fileActions', { canSaveAs: true, save: officialSave, copyImage: async () => {} })
        },
      }),
    }
    return { officialRead, officialSave, registration }
  }

  it('keeps the official save official and never invokes save_download', async () => {
    const { invoke, root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    const loader = { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } }
    Object.assign(root, { __ModuleLoader__: loader })

    const result = installFileActionsBridge(root, false)
    expect(result).toBeNull()
    expect((root as unknown as { dshDesktop?: unknown }).dshDesktop).toBeUndefined()

    const { officialRead, registration } = officialModule()
    loader.load(registration)
    const provided: Record<string, unknown> = {}
    const ctx = { provide: (n: string, v: unknown) => { provided[n] = v } }
    const officialExports = registered.get('@deepseek-ai/dsh-client-ui-file-actions')!.factory({}) as {
      apply: (ctx: { provide: (n: string, v: unknown) => void }) => void
    }
    officialExports.apply(ctx)
    const actions = provided.fileActions as { save: (s: unknown, m: string) => Promise<unknown>; canSaveAs: boolean }

    const source = { url: 'http://127.0.0.1:40286/api/file?path=/x.apk', name: 'x.apk', read: officialRead }
    await actions.save(source, 'download')
    expect(officialRead).toHaveBeenCalled()
    expect(invoke.mock.calls.filter(call => call[0] === 'save_download')).toHaveLength(0)
    expect(actions.canSaveAs).toBe(true)
  })

  it('still installs the diagnostics hooks through the wrapped loader', () => {
    const { root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    Object.assign(root, { __ModuleLoader__: { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } } })
    installFileActionsBridge(root, false)
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-sidebar-documentpreview',
      factory: () => ({ inject: ['sidebarRightTabs'], apply() {} }),
    }
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load(registration)
    const state = () => (root as unknown as { __dshDocumentPreviewState: string }).__dshDocumentPreviewState
    expect(state()).toBe('registered')
    const exports = registration.factory({}) as { apply: () => void }
    expect(state()).toBe('materialized')
    exports.apply()
    expect(state()).toBe('apply-returned')
  })
})

describe('official ui-file-actions module hook', () => {
  it('wraps the official file-actions factory so save skips source.read', async () => {
    const { invoke, root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    const loader = { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } }
    Object.assign(root, { __ModuleLoader__: loader })
    installFileActionsBridge(root)

    // 模拟官方包：apply 时 provide 一个会预读的 actions
    const officialRead = vi.fn(async () => { throw new Error('too-large') })
    const officialFactory = () => ({
      inject: [],
      apply(ctx: { provide: (n: string, v: unknown) => void }) {
        ctx.provide('fileActions', { canSaveAs: true, save: async () => ({ status: 'saved' }), copyImage: async () => {} })
      },
    })
    loader.load({ id: '@deepseek-ai/dsh-client-ui-file-actions', factory: officialFactory })
    const provided: Record<string, unknown> = {}
    const ctx = { provide: (n: string, v: unknown) => { provided[n] = v } }
    // 官方模块协议：factory(require) 返回 exports，之后才调 exports.apply(ctx)
    // （对照真实官方 bundle 与 dsh-client-modules 的 materialize 实现）。
    const officialExports = registered.get('@deepseek-ai/dsh-client-ui-file-actions')!.factory({}) as {
      apply: (ctx: { provide: (n: string, v: unknown) => void }) => void
    }
    officialExports.apply(ctx)
    const actions = provided.fileActions as { save: (s: unknown, m: string) => Promise<unknown>; canSaveAs: boolean }

    const source = { url: 'http://127.0.0.1:40286/api/file?path=/x.apk', name: 'x.apk', read: officialRead }
    await actions.save(source, 'download')
    expect(officialRead).not.toHaveBeenCalled()
    expect(invoke).toHaveBeenCalledWith('save_download', { request: { url: source.url, name: 'x.apk', mode: 'download' } })
    expect(actions.canSaveAs).toBe(true)
  })

  it('leaves unrelated module ids untouched', () => {
    const { root } = fixture()
    const registered = new Map<string, { id: string; factory: unknown }>()
    const loader = { load(r: { id: string; factory: unknown }) { registered.set(r.id, r) } }
    installFileActionsBridge(Object.assign(root, { __ModuleLoader__: loader }))
    const factory = () => ({ apply() {} })
    loader.load({ id: 'other-plugin', factory })
    expect(registered.get('other-plugin')!.factory).toBe(factory)
  })

  it('wraps a shared loader only once across repeated installations', () => {
    const { root } = fixture()
    const loader = { load(_r: { id: string; factory: unknown }) {} }
    Object.assign(root, { __ModuleLoader__: loader })
    installFileActionsBridge(root)
    const wrappedLoad = loader.load
    const second = fixture()
    Object.assign(second.root, { __ModuleLoader__: loader })
    installFileActionsBridge(second.root)
    expect(loader.load).toBe(wrappedLoad)
  })

  it('wraps a loader assigned after the bridge is installed', async () => {
    const { invoke, root } = fixture()
    // Document-start reality: the page installs __ModuleLoader__ only later.
    installFileActionsBridge(root)
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    const loader = { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } }
    Object.assign(root, { __ModuleLoader__: loader })

    const officialRead = vi.fn(async () => { throw new Error('too-large') })
    const officialFactory = () => ({
      inject: [],
      apply(ctx: { provide: (n: string, v: unknown) => void }) {
        ctx.provide('fileActions', { canSaveAs: true, save: async () => ({ status: 'saved' }), copyImage: async () => {} })
      },
    })
    loader.load({ id: '@deepseek-ai/dsh-client-ui-file-actions', factory: officialFactory })
    const provided: Record<string, unknown> = {}
    const ctx = { provide: (n: string, v: unknown) => { provided[n] = v } }
    const officialExports = registered.get('@deepseek-ai/dsh-client-ui-file-actions')!.factory({}) as {
      apply: (ctx: { provide: (n: string, v: unknown) => void }) => void
    }
    officialExports.apply(ctx)
    const actions = provided.fileActions as { save: (s: unknown, m: string) => Promise<unknown>; canSaveAs: boolean }

    const source = { url: 'http://127.0.0.1:40286/api/file?path=/x.apk', name: 'x.apk', read: officialRead }
    await actions.save(source, 'download')
    expect(officialRead).not.toHaveBeenCalled()
    expect(invoke).toHaveBeenCalledWith('save_download', { request: { url: source.url, name: 'x.apk', mode: 'download' } })
    expect(actions.canSaveAs).toBe(true)
  })

  it('replaces save on the official actions object so the menu closure skips source.read', async () => {
    const { invoke, root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    const loader = { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } }
    Object.assign(root, { __ModuleLoader__: loader })
    installFileActionsBridge(root)

    const officialRead = vi.fn(async () => { throw new Error('too-large') })
    const officialSave = vi.fn(async () => ({ status: 'saved' }))
    const officialCopyImage = async () => {}
    const officialFactory = () => ({
      inject: [],
      apply(ctx: { provide: (n: string, v: unknown) => void }) {
        ctx.provide('fileActions', { canSaveAs: true, save: officialSave, copyImage: officialCopyImage })
      },
    })
    loader.load({ id: '@deepseek-ai/dsh-client-ui-file-actions', factory: officialFactory })
    const provides: Array<[string, unknown]> = []
    const provided: Record<string, unknown> = {}
    const ctx = { provide: (n: string, v: unknown) => { provides.push([n, v]); provided[n] = v } }
    const officialExports = registered.get('@deepseek-ai/dsh-client-ui-file-actions')!.factory({}) as {
      apply: (ctx: { provide: (n: string, v: unknown) => void }) => void
    }
    officialExports.apply(ctx)
    // The context-menu closures hold the official actions object itself.
    const officialActions = provides.find(([name]) => name === 'fileActions')![1] as {
      save: (s: unknown, m: string) => Promise<unknown>
      canSaveAs: boolean
      copyImage: () => Promise<void>
    }

    const source = { url: 'http://127.0.0.1:40286/api/file?path=/x.apk', name: 'x.apk', read: officialRead }
    await officialActions.save(source, 'download')
    expect(officialRead).not.toHaveBeenCalled()
    expect(officialSave).not.toHaveBeenCalled()
    expect(invoke).toHaveBeenCalledWith('save_download', { request: { url: source.url, name: 'x.apk', mode: 'download' } })
    expect(officialActions.canSaveAs).toBe(true)
    expect(officialActions.copyImage).toBe(officialCopyImage)
  })

  it('forwards session status to native without writing to the context', () => {
    const { invoke, root } = fixture()
    const listeners: Array<{ event: string; cb: (id: string, running: boolean) => void }> = []
    Object.assign(root, { __ModuleLoader__: { load() {} } })
    installFileActionsBridge(root)
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-session',
      factory: () => ({ inject: ['remote'], apply() {} }),
    }
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load(registration)
    const exports = registration.factory({}) as { apply: (ctx: unknown) => void }
    // Any property write on the context is a regression: the last hook that
    // did that rebound Cordis' shared provide and killed file preview.
    const writes: string[] = []
    const ctx = new Proxy({
      remote: { $on(event: string, cb: (id: string, running: boolean) => void) { listeners.push({ event, cb }); return () => {} } },
    }, {
      set(target, prop, value) { writes.push(String(prop)); return Reflect.set(target, prop, value) },
      defineProperty(target, prop, descriptor) { writes.push(String(prop)); return Reflect.defineProperty(target, prop, descriptor) },
    })
    exports.apply(ctx)
    expect(writes).toEqual([])
    expect(listeners.map(l => l.event)).toEqual(['api-session/error'])
  })

  // --- session notifications -------------------------------------------------
  // The hook reads `uiSession.sessionStatus` (a Map<SessionId, SessionStatus>)
  // after the official apply created the service, diffs consecutive snapshots
  // and reports one native event per meaningful transition.
  type Status = { running?: boolean; pendingInteraction?: unknown; completionUnread?: boolean }
  function sessionHook() {
    const { invoke, root } = fixture()
    Object.assign(root, { __ModuleLoader__: { load() {} } })
    // The page is in view and focused by default; tests flip it to background.
    Object.assign(root, { document: { title: '', hidden: false, hasFocus: () => true } })
    installFileActionsBridge(root)
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-session',
      factory: () => ({ inject: ['remote'], apply() {} }),
    }
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load(registration)
    const exports = registration.factory({}) as { apply: (ctx: unknown) => void }
    let snapshot = new Map<string, Status>()
    let change: (() => void) | undefined
    const remoteListeners: Array<{ event: string; cb: (...args: unknown[]) => void }> = []
    const ctx = new Proxy({
      uiSession: {
        sessionStatus: {
          getSnapshot: () => snapshot,
          subscribe(listener: () => void) { change = listener; return () => {} },
        },
      },
      remote: { $on(event: string, cb: (...args: unknown[]) => void) { remoteListeners.push({ event, cb }); return () => {} } },
    }, {
      set() { throw new Error('hook must not write to the context') },
      defineProperty() { throw new Error('hook must not define properties on the context') },
    })
    exports.apply(ctx)
    const set = (id: string, status: Status) => { snapshot = new Map(snapshot).set(id, status); change?.() }
    const reports = () => invoke.mock.calls.filter(c => c[0] === 'notify_session_event').map(c => c[1])
    const hide = () => { (root.document as { hidden: boolean }).hidden = true }
    return { set, reports, remoteListeners, hide }
  }

  it('reports a background session that finished running', () => {
    const h = sessionHook()
    h.set('s1', { running: true, completionUnread: false })
    h.set('s1', { running: false, completionUnread: true })
    expect(h.reports()).toEqual([{ sessionId: 's1', kind: 'completed' }])
  })

  it('does not report the session the user is looking at', () => {
    const h = sessionHook()
    h.set('s1', { running: true, completionUnread: false })
    // completionUnread stays false: this is the main view, the user sees it.
    h.set('s1', { running: false, completionUnread: false })
    expect(h.reports()).toEqual([])
  })

  it('reports a pending interaction only while the page is not in view', () => {
    const h = sessionHook()
    h.set('s1', { running: true, pendingInteraction: undefined })
    h.set('s1', { running: true, pendingInteraction: { kind: 'approval' } })
    expect(h.reports()).toEqual([])
    h.hide()
    h.set('s2', { running: true, pendingInteraction: { kind: 'question' } })
    expect(h.reports()).toEqual([{ sessionId: 's2', kind: 'action-required' }])
  })

  it('reports a session error from the remote error event', () => {
    const h = sessionHook()
    const error = h.remoteListeners.find(l => l.event === 'api-session/error')
    expect(error).toBeDefined()
    error!.cb('s9', { message: 'boom' })
    expect(h.reports()).toEqual([{ sessionId: 's9', kind: 'failed' }])
  })

  it('reports each transition once and ignores unrelated snapshot churn', () => {
    const h = sessionHook()
    h.set('s1', { running: true, completionUnread: false })
    h.set('s1', { running: false, completionUnread: true })
    h.set('s1', { running: false, completionUnread: true })
    h.set('s2', { running: true })
    h.set('s2', { running: true })
    expect(h.reports()).toEqual([{ sessionId: 's1', kind: 'completed' }])
  })

  it('tracks documentpreview registration, factory and apply without changing its exports', () => {
    const { root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    Object.assign(root, { __ModuleLoader__: { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } } })
    installFileActionsBridge(root)
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-sidebar-documentpreview',
      factory: () => ({ inject: ['sidebarRightTabs'], apply() {} }),
    }
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load(registration)
    const state = () => (root as unknown as { __dshDocumentPreviewState: string }).__dshDocumentPreviewState
    expect(state()).toBe('registered')
    const exports = registration.factory({}) as { apply: () => void }
    expect(state()).toBe('materialized')
    exports.apply()
    expect(state()).toBe('apply-returned')
  })

  it('reports documentpreview apply errors before rethrowing them', () => {
    const { invoke, root } = fixture()
    Object.assign(root, { __ModuleLoader__: { load() {} } })
    installFileActionsBridge(root)
    const registration = {
      id: '@deepseek-ai/dsh-client-ui-sidebar-documentpreview',
      factory: () => ({ apply() { throw new Error('preview boom') } }),
    }
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load(registration)
    const exports = registration.factory({}) as { apply: () => void }
    expect(() => exports.apply()).toThrow('preview boom')
    expect((root as unknown as { __dshDocumentPreviewState: string }).__dshDocumentPreviewState).toBe('apply-threw')
    expect(invoke).toHaveBeenCalledWith('report_page_error', expect.objectContaining({
      kind: 'error', message: expect.stringContaining('preview boom'),
    }))
  })

  it('exposes registered sidebar tab kinds for diagnostics without replacing the service', () => {
    const { root } = fixture()
    const registered = new Map<string, { factory: (require: unknown) => unknown }>()
    Object.assign(root, { __ModuleLoader__: { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } } })
    installFileActionsBridge(root)
    const registry = {
      entries: () => [{ id: 'files-provider', kind: 'files' }, { id: 'preview-provider', kind: 'text' }],
    }
    registered.set('@deepseek-ai/dsh-client-ui-sidebar-right', {
      factory: () => ({
        apply(ctx: { provide: (name: string, value: unknown) => void }) { ctx.provide('sidebarRightTabs', registry) },
      }),
    })
    // Route through the wrapped loader exactly as the page's module system does.
    ;(root as unknown as { __ModuleLoader__: { load: (record: unknown) => void } }).__ModuleLoader__.load({
      id: '@deepseek-ai/dsh-client-ui-sidebar-right',
      factory: registered.get('@deepseek-ai/dsh-client-ui-sidebar-right')!.factory,
    })
    const provided: Record<string, unknown> = {}
    const exports = registered.get('@deepseek-ai/dsh-client-ui-sidebar-right')!.factory({}) as {
      apply: (ctx: { provide: (name: string, value: unknown) => void }) => void
    }
    exports.apply({ provide: (name, value) => { provided[name] = value } })

    expect(provided.sidebarRightTabs).toBe(registry)
    expect((root as unknown as { __dshSidebarTabsForDiagnostics: { tabKinds: () => string[] } })
      .__dshSidebarTabsForDiagnostics.tabKinds()).toEqual(['files', 'text'])
  })

  it('keeps wrapping registrations after the loader replaces its load function', async () => {
    const { invoke, root } = fixture()
    const registered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    const loader = { load(record: { id: string; factory: unknown }) { registered.set(record.id, record as never) } }
    Object.assign(root, { __ModuleLoader__: loader })
    installFileActionsBridge(root)

    const makeOfficialFactory = () => () => ({
      inject: [],
      apply(ctx: { provide: (n: string, v: unknown) => void }) {
        ctx.provide('fileActions', { canSaveAs: true, save: async () => ({ status: 'saved' }), copyImage: async () => {} })
      },
    })
    // 初始注册进入队列态 load（官方 bundle 在 HTML 解析期注册）。
    const queueRegistration = { id: '@deepseek-ai/dsh-client-ui-file-actions', factory: makeOfficialFactory() }
    loader.load(queueRegistration)
    // 模块系统 create() 时整体重赋 target.load（live 态）并重放队列里的注册。
    const liveRegistered = new Map<string, { id: string; factory: (require: unknown) => unknown }>()
    loader.load = function liveLoad(record: { id: string; factory: unknown }) { liveRegistered.set(record.id, record as never) }
    loader.load(queueRegistration)
    // 之后新到的注册（如 HMR 重新加载官方 bundle）只经过 live 态 load，也必须被包装。
    const liveRegistration = { id: '@deepseek-ai/dsh-client-ui-file-actions', factory: makeOfficialFactory() }
    loader.load(liveRegistration)

    const materialize = (record: { factory: (require: unknown) => unknown }) => {
      const provides: Array<[string, unknown]> = []
      const provided: Record<string, unknown> = {}
      // Cordis semantics: registering the same service name twice throws.
      const ctx = {
        provide: (n: string, v: unknown) => {
          if (n in provided) throw new Error(`service "${n}" has been registered`)
          provides.push([n, v]); provided[n] = v
        },
      }
      const officialExports = record.factory({}) as {
        apply: (ctx: { provide: (n: string, v: unknown) => void }) => void
      }
      officialExports.apply(ctx)
      return { provides, provided }
    }
    // The hook reroutes `save` in place on the official object, so the
    // service is provided exactly once (the official call). A second provide
    // would throw in Cordis and take down the whole page boot.
    expect(materialize(liveRegistered.get('@deepseek-ai/dsh-client-ui-file-actions')!).provides
      .filter(([name]) => name === 'fileActions')).toHaveLength(1)
    const { provides, provided } = materialize(liveRegistration)
    expect(provides.filter(([name]) => name === 'fileActions')).toHaveLength(1)
    const actions = provided.fileActions as { save: (s: unknown, m: string) => Promise<unknown>; canSaveAs: boolean }

    const officialRead = vi.fn(async () => { throw new Error('too-large') })
    const source = { url: 'http://127.0.0.1:40286/api/file?path=/x.apk', name: 'x.apk', read: officialRead }
    await actions.save(source, 'download')
    expect(officialRead).not.toHaveBeenCalled()
    expect(invoke).toHaveBeenCalledWith('save_download', { request: { url: source.url, name: 'x.apk', mode: 'download' } })
  })
})
