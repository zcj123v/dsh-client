// @ts-nocheck -- Rust executes this JavaScript-compatible .ts source directly.
/**
 * Desktop adapter injected into node content WebViews (macOS and Windows).
 * This file intentionally stays valid JavaScript after its module exports are
 * removed, so Rust can initialize the exact tested implementation natively.
 * Because that strip only covers the installer's single exported
 * declaration (`installFileActionsBridge`), every helper below stays a plain
 * module-level function with no `export` of its own.
 *
 * The native save bridge (`root.dshDesktop.fileActions` + the official
 * ui-file-actions save override) is macOS-only: only that platform ships the
 * `save_download` command. On platforms without it the install call passes
 * `nativeSaveSupported = false`, which skips both save hooks but keeps the
 * diagnostics hooks below, so page diagnosis works everywhere while the
 * official file save stays official.
 *
 * @typedef {{url: string, name?: string, mediaType?: string, mode: 'download' | 'saveAs'}} SaveRequest
 * @typedef {{status: 'cancelled'} | {status: 'saved', path: string}} SaveOutcome
 * @typedef {{save(request: SaveRequest): Promise<SaveOutcome>, readClipboardImage(url: string): Promise<never>}} DesktopFileActions
 * @typedef {{id: string, factory?: unknown}} ModuleRegistration
 * @typedef {{load(registration: ModuleRegistration): void}} ModuleLoaderTarget
 * @typedef {{apply?: (ctx: {provide?: (name: string, value: unknown) => void}) => unknown}} ModuleExports
 * @typedef {{__TAURI_INTERNALS__?: {invoke?: (command: string, args?: unknown) => Promise<SaveOutcome>}, __ModuleLoader__?: ModuleLoaderTarget, dshDesktop?: {fileActions?: DesktopFileActions}, document?: {title: string}}} BridgeRoot
 */

let diagnosticTimer
let titleToRestore = ''
const wrappedLoaders = new WeakSet()
const wrappedRegistrations = new WeakSet()

function diagnose(root, stage) {
  if (!root.document) return
  if (diagnosticTimer !== undefined) clearTimeout(diagnosticTimer)
  if (!root.document.title.startsWith('[dsh-download] ')) titleToRestore = root.document.title
  const diagnostic = `[dsh-download] ${stage}`
  root.document.title = diagnostic
  diagnosticTimer = setTimeout(() => {
    if (root.document?.title === diagnostic) root.document.title = titleToRestore
    diagnosticTimer = undefined
  }, 50)
}

/**
 * Define `name` as an own property of `target` so a Cordis mixin accessor on
 * its prototype no longer sees the write. A plain `target[name] = fn` is
 * routed by that accessor to the shared service instance and rebinding leaks
 * to every other module; an own property shadows it for this object only.
 * @param {object} target
 * @param {string} name
 * @param {unknown} value
 */
function defineContextOverride(target, name, value) {
  try {
    Object.defineProperty(target, name, { configurable: true, enumerable: true, writable: true, value })
  } catch {
    // Frozen or exotic context: fall back to the official behavior.
  }
}

/**
 * Patch one official registration in place: its factory keeps producing the
 * official exports, but the exported `apply` reroutes `fileActions.save`.
 * The official `apply` still runs untouched (menus, icons, locale), and if the
 * official shape drifts (factory no longer returns `{apply}`, or `apply` no
 * longer provides a save-capable `fileActions`), the patch silently steps
 * aside and downloads fall back to official behavior.
 *
 * @param {ModuleRegistration} registration
 * @param {(source: {url: string, name?: string}, mode: string) => unknown} wrapSave
 */
function wrapRegistration(registration, wrapSave) {
  const officialFactory = registration.factory
  registration.factory = function (require) {
    const exports = officialFactory.call(this, require)
    if (!exports || typeof exports !== 'object' || typeof exports.apply !== 'function') return exports
    const officialApply = exports.apply
    exports.apply = function (ctx) {
      const officialProvide = ctx && typeof ctx === 'object' && typeof ctx.provide === 'function' ? ctx.provide : undefined
      if (officialProvide === undefined) return officialApply.call(this, ctx)
      let officialActions = null
      // Observe without assigning: `ctx.provide = fn` goes through Cordis'
      // mixin accessor and lands on the SHARED ReflectService, rebinding
      // every later module's provide to this fiber. An own property on this
      // context shadows the accessor and leaves the shared service alone.
      defineContextOverride(ctx, 'provide', function (name, value) {
        if (name === 'fileActions') officialActions = value
        return officialProvide.call(this, name, value)
      })
      const result = officialApply.call(this, ctx)
      if (officialActions && typeof officialActions === 'object' && typeof officialActions.save === 'function') {
        // The official `apply` hands the very same object to the context-menu
        // closures, so replacing `save` in place reroutes the real download
        // entry; everything else on the official object stays untouched.
        // Do NOT provide the service a second time — Cordis rejects a
        // duplicate service registration and the whole page boot fails.
        officialActions.save = wrapSave
      }
      return result
    }
    return exports
  }
}

/**
 * Turn session status transitions into native notifications.
 *
 * Read-only by construction: the hook subscribes to the observable the
 * official `ui-session` apply just created (`ctx.uiSession.sessionStatus`,
 * a Map<SessionId, {running, pendingInteraction, completionUnread}>) and to
 * the `api-session/error` remote event. Nothing is written to the context.
 *
 * Three transitions are worth a notification:
 * - `completed`: running true → false with `completionUnread`, which the
 *   official service sets only for a session outside the main view, so the
 *   session the user is watching never notifies.
 * - `action-required`: a pending interaction appears while this page is not
 *   in view (`document.hidden` or unfocused); in view the user already sees it.
 * - `failed`: the remote `api-session/error` event.
 *
 * A session that appears for the first time has no "before" and is skipped.
 * @param {ModuleRegistration} registration
 * @param {BridgeRoot} root
 */
function wrapSessionRegistration(registration, root) {
  const officialFactory = registration.factory
  registration.factory = function (require) {
    const exports = officialFactory.call(this, require)
    if (!exports || typeof exports !== 'object' || typeof exports.apply !== 'function') return exports
    const officialApply = exports.apply
    exports.apply = function (ctx) {
      const result = officialApply.call(this, ctx)
      const report = root.__TAURI_INTERNALS__?.invoke
      if (typeof report !== 'function') return result
      const send = payload => { Promise.resolve(report('notify_session_event', payload)).catch(() => {}) }
      try {
        const status = ctx && ctx.uiSession && ctx.uiSession.sessionStatus
        if (status && typeof status.subscribe === 'function' && typeof status.getSnapshot === 'function') {
          let previous = status.getSnapshot()
          status.subscribe(() => {
            const next = status.getSnapshot()
            for (const [sessionId, after] of next) {
              const before = previous.get(sessionId)
              if (!before) {
                // A session seen for the first time has no "before" to
                // compare running state, but may already be waiting on the
                // user, which the background user must not miss.
                if (after.pendingInteraction !== undefined && pageNotInView(root)) {
                  send({ sessionId, kind: 'action-required' })
                }
                continue
              }
              if (before.running === true && after.running === false && after.completionUnread) {
                send({ sessionId, kind: 'completed' })
              } else if (before.pendingInteraction === undefined && after.pendingInteraction !== undefined
                && pageNotInView(root)) {
                send({ sessionId, kind: 'action-required' })
              }
            }
            previous = next
          })
        }
        const remote = ctx && ctx.remote
        if (remote && typeof remote.$on === 'function') {
          remote.$on('api-session/error', sessionId => {
            if (typeof sessionId === 'string') send({ sessionId, kind: 'failed' })
          })
        }
      } catch {
        // Notification is best-effort and must never break the official apply.
      }
      return result
    }
    return exports
  }
}

/** Whether the page is hidden or unfocused, i.e. the user would miss an event. */
function pageNotInView(root) {
  const doc = root && root.document
  if (!doc) return true
  try {
    return Boolean(doc.hidden) || !(typeof doc.hasFocus === 'function' && doc.hasFocus())
  } catch {
    return true
  }
}

/**
 * Record only the document preview module's lifecycle stage and surface an
 * `apply` failure that the module system would otherwise swallow. Nothing
 * here observes or replaces `provide`: an earlier version reassigned
 * `ctx.provide`, which Cordis routes to the SHARED ReflectService and which
 * rebound every later module's provide to the preview fiber — the actual
 * cause of the file preview going dead. This wrapper only reads and reports.
 */
function wrapPreviewRegistration(registration, root) {
  root.__dshDocumentPreviewState = 'registered'
  root.__dshDocumentPreviewRevision = typeof registration.rev === 'string' ? registration.rev : ''
  const officialFactory = registration.factory
  registration.factory = function (require) {
    const exports = officialFactory.call(this, require)
    root.__dshDocumentPreviewState = 'materialized'
    if (!exports || typeof exports !== 'object' || typeof exports.apply !== 'function') return exports
    const officialApply = exports.apply
    exports.apply = function (ctx) {
      root.__dshDocumentPreviewState = 'apply-started'
      try {
        const result = officialApply.call(this, ctx)
        root.__dshDocumentPreviewState = 'apply-returned'
        return result
      } catch (error) {
        root.__dshDocumentPreviewState = 'apply-threw'
        try {
          const raw = error instanceof Error ? error.message : String(error)
          const stack = error instanceof Error && typeof error.stack === 'string' ? error.stack : ''
          const location = stack.match(/(https?:\/\/[^\s)]+):(\d+):(\d+)/)
          const mask = typeof root.__dshMaskDiagnosticMessage === 'function'
            ? root.__dshMaskDiagnosticMessage
            : value => String(value).slice(0, 400)
          Promise.resolve(root.__TAURI_INTERNALS__?.invoke('report_page_error', {
            kind: 'error', message: mask('documentpreview apply: ' + raw),
            source: location?.[1] ?? null,
            line: location?.[2] ? Number(location[2]) : null,
            column: location?.[3] ? Number(location[3]) : null,
          })).catch(() => {})
        } catch {}
        throw error
      }
    }
    return exports
  }
}

/**
 * Expose the sidebar registry's public type list for the diagnostics panel.
 * The official registry object and its single `provide` call pass through
 * unchanged; only a read-only facade is placed on the page root.
 */
function wrapSidebarRegistration(registration, root) {
  const officialFactory = registration.factory
  registration.factory = function (require) {
    const exports = officialFactory.call(this, require)
    if (!exports || typeof exports !== 'object' || typeof exports.apply !== 'function') return exports
    const officialApply = exports.apply
    exports.apply = function (ctx) {
      const officialProvide = ctx && typeof ctx === 'object' && typeof ctx.provide === 'function' ? ctx.provide : undefined
      if (officialProvide === undefined) return officialApply.call(this, ctx)
      defineContextOverride(ctx, 'provide', function (name, value) {
        if (name === 'sidebarRightTabs' && value && typeof value.entries === 'function') {
          root.__dshSidebarTabsForDiagnostics = {
            tabKinds() {
              try { return value.entries().map(entry => entry.kind).filter(kind => typeof kind === 'string') } catch { return [] }
            },
          }
        }
        return officialProvide.call(this, name, value)
      })
      return officialApply.call(this, ctx)
    }
    return exports
  }
}

/**
 * Wrap one `load` function so target registrations get patched on the way in.
 * Registrations already patched once pass through unchanged, so a record that
 * the page's module system re-feeds through a later `load` (its `create()`
 * drains the queue through the freshly assigned live loader) is not wrapped
 * twice.
 *
 * @param {(registration: ModuleRegistration) => void} load
 * @param {string} targetId
 * @param {(source: {url: string, name?: string}, mode: string) => unknown} wrapSave
 */
function wrapLoadFunction(load, targetId, wrapSave, root) {
  return function (registration) {
    if (wrappedRegistrations.has(registration)
      || !registration || typeof registration !== 'object'
      || typeof registration.factory !== 'function') {
      return load.call(this, registration)
    }
    if (registration.id === targetId) {
      wrappedRegistrations.add(registration)
      wrapRegistration(registration, wrapSave)
    } else if (registration.id === '@deepseek-ai/dsh-client-ui-sidebar-right') {
      wrappedRegistrations.add(registration)
      wrapSidebarRegistration(registration, root)
    } else if (registration.id === '@deepseek-ai/dsh-client-ui-sidebar-documentpreview') {
      wrappedRegistrations.add(registration)
      wrapPreviewRegistration(registration, root)
    } else if (registration.id === '@deepseek-ai/dsh-client-ui-session') {
      wrappedRegistrations.add(registration)
      wrapSessionRegistration(registration, root)
    }
    return load.call(this, registration)
  }
}

/**
 * Wrap a page's module loader object. The `load` property becomes an accessor
 * whose getter returns the wrapped function and whose setter re-wraps whatever
 * function the page assigns later: the module system's `create()` replaces
 * `target.load` wholesale when it switches from queue mode to live mode, and
 * registrations arriving after that must still be patched. Frozen loaders fall
 * back to a plain wrapped `load`, or to official behavior when even that
 * cannot stick.
 *
 * @param {ModuleLoaderTarget} loader
 * @param {string} targetId
 * @param {(source: {url: string, name?: string}, mode: string) => unknown} wrapSave
 */
function wrapModuleLoader(loader, targetId, wrapSave, root) {
  if (!loader || typeof loader !== 'object' || wrappedLoaders.has(loader)) return
  const load = loader.load
  if (typeof load !== 'function') return
  wrappedLoaders.add(loader)
  const wrapped = wrapLoadFunction(load, targetId, wrapSave, root)
  let current = wrapped
  try {
    Object.defineProperty(loader, 'load', {
      configurable: true,
      enumerable: true,
      get() { return current },
      set(value) { current = typeof value === 'function' ? wrapLoadFunction(value, targetId, wrapSave, root) : value },
    })
  } catch {
    try { loader.load = wrapped } catch { /* frozen loader: official behavior stands */ }
  }
}

/**
 * Hook `root.__ModuleLoader__` itself. The initialization script runs at
 * document start, before the page's inline script installs the module loader
 * facade, so a plain read would always miss it: the property becomes an
 * accessor that wraps whatever loader object the page assigns later, before
 * the page's own `load` calls run. A loader that already exists at install
 * time is wrapped directly. The page still owns the property — values are
 * stored and returned verbatim, only their `load` gets wrapped.
 *
 * @param {BridgeRoot} root
 * @param {string} targetId
 * @param {(source: {url: string, name?: string}, mode: string) => unknown} wrapSave
 */
function hookModuleLoaderProperty(root, targetId, wrapSave) {
  if (!root || typeof root !== 'object') return
  const existing = root.__ModuleLoader__
  try {
    let loader = existing
    Object.defineProperty(root, '__ModuleLoader__', {
      configurable: true,
      enumerable: true,
      get() { return loader },
      set(value) {
        loader = value
        if (value && typeof value === 'object') wrapModuleLoader(value, targetId, wrapSave, root)
      },
    })
  } catch {
    // The property cannot be trapped (frozen or exotic root): wrap what exists.
  }
  if (existing && typeof existing === 'object') wrapModuleLoader(existing, targetId, wrapSave, root)
}

/**
 * @param {BridgeRoot} root
 * @param {boolean} [nativeSaveSupported=true] whether the Rust side has the
 *   macOS-only `save_download` command (the Rust generator passes
 *   `cfg!(target_os = "macos")`).
 * @returns {DesktopFileActions | null} the bridge, or null on platforms
 *   without native save.
 */
export function installFileActionsBridge(root, nativeSaveSupported = true) {
  if (!nativeSaveSupported) {
    // No native save command exists here: exposing `root.dshDesktop.fileActions`
    // or wrapping the official ui-file-actions registration would reroute every
    // page save into an unknown command. The official save stays official while
    // the diagnostics hooks keep running. targetId null never matches a module
    // id, so the file-actions registration passes through unwrapped and only
    // the sidebar / documentpreview / session hooks wrap.
    hookModuleLoaderProperty(root, null, null)
    return null
  }
  if (root.dshDesktop?.fileActions) {
    diagnose(root, 'bridge-existing')
    return root.dshDesktop.fileActions
  }
  const invoke = root.__TAURI_INTERNALS__?.invoke
  if (typeof invoke !== 'function') {
    diagnose(root, 'bridge-ipc-unavailable')
    throw new Error('Native file actions are unavailable')
  }
  diagnose(root, 'bridge-install')

  /** @type {DesktopFileActions} */
  const actions = {
    async save(request) {
      diagnose(root, 'save-request')
      if (!request || typeof request !== 'object' || Array.isArray(request)) {
        diagnose(root, 'save-request-rejected')
        throw new Error('Invalid file save request')
      }
      const value = /** @type {Record<string, unknown>} */ (request)
      if (typeof value.url !== 'string' || !value.url.trim()) {
        diagnose(root, 'save-url-rejected')
        throw new Error('Invalid file URL')
      }
      let source
      try {
        source = new URL(value.url)
      } catch {
        diagnose(root, 'save-url-rejected')
        throw new Error('Invalid file URL')
      }
      if (!['http:', 'https:'].includes(source.protocol) || source.username || source.password || value.url.includes('#')) {
        diagnose(root, 'save-url-rejected')
        throw new Error('Unsupported file URL')
      }
      if (value.mode !== 'download' && value.mode !== 'saveAs') {
        diagnose(root, 'save-mode-rejected')
        throw new Error('Invalid save mode')
      }
      if (value.name !== undefined && typeof value.name !== 'string') {
        diagnose(root, 'save-field-rejected')
        throw new Error('Invalid file name')
      }
      if (value.mediaType !== undefined && typeof value.mediaType !== 'string') {
        diagnose(root, 'save-field-rejected')
        throw new Error('Invalid media type')
      }

      const clean = {
        url: value.url,
        mode: value.mode,
        ...(value.name === undefined ? {} : { name: value.name }),
        ...(value.mediaType === undefined ? {} : { mediaType: value.mediaType }),
      }
      diagnose(root, 'save-ipc-start')
      try {
        const outcome = await invoke('save_download', { request: clean })
        if (outcome?.status === 'saved') diagnose(root, 'save-ipc-saved')
        else if (outcome?.status === 'cancelled') diagnose(root, 'save-ipc-cancelled')
        else diagnose(root, 'save-ipc-invalid')
        return outcome
      } catch (error) {
        const message = error instanceof Error ? error.message : typeof error === 'string' ? error : ''
        const aclRejected = /not allowed by ACL|not allowed on (?:origin|window|webview)/i.test(message)
        diagnose(root, aclRejected ? 'save-ipc-acl-rejected' : 'save-ipc-error')
        throw error
      }
    },
    async readClipboardImage() {
      throw new Error('readClipboardImage is unsupported')
    },
  }
  hookModuleLoaderProperty(
    root,
    '@deepseek-ai/dsh-client-ui-file-actions',
    (source, mode) => actions.save({ url: source.url, name: source.name, mode }),
  )
  root.dshDesktop = { ...(root.dshDesktop || {}), fileActions: actions }
  return actions
}
