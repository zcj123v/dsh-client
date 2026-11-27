// @ts-nocheck -- Rust injects this JavaScript-compatible .ts source into node WebViews.
/**
 * Page-side half of the node diagnostics: forward script errors and
 * unhandled rejections to the native ring buffer, and take a snapshot of
 * which sidebar tab types and boot entries the page actually has.
 *
 * Only the error message, script basename and line/column leave the page.
 * The native side masks token-shaped runs and bounds every list.
 *
 * @typedef {{invoke?: (command: string, args?: unknown) => Promise<unknown>}} DiagRoot
 * @typedef {{addEventListener?: (type: string, fn: (event: unknown) => void) => void}} DiagEvents
 */

/**
 * Describe a rejection reason without stringifying arbitrary objects whole.
 * @param {unknown} reason
 * @returns {string}
 */
function describeReason(reason) {
  if (reason instanceof Error) return reason.message
  if (typeof reason === 'string') return reason
  if (reason && typeof reason === 'object' && 'message' in reason && typeof reason.message === 'string') return reason.message
  return Object.prototype.toString.call(reason)
}

/**
 * Minimize data before it crosses IPC. Rust repeats this check independently.
 * @param {unknown} raw
 */
function maskMessage(raw) {
  return String(raw)
    .replace(/\b(Bearer\s+)[^\s]+/gi, '$1<masked>')
    .replace(/((?:token|api[_-]?key|authorization)=)[^&\s]+/gi, '$1<masked>')
    .replace(/[A-Za-z0-9._-]{24,}/g, run => /[A-Za-z]/.test(run) && /\d/.test(run) ? '<masked>' : run)
    .slice(0, 400)
}

/** Keep only a script's basename; query strings can carry credentials. */
function scriptBasename(source) {
  if (typeof source !== 'string') return null
  const name = source.split(/[?#]/, 1)[0].split('/').pop()
  return name ? name.slice(0, 120) : null
}

/**
 * Install the two listeners once per page. The guard lives on the page
 * object rather than in a module variable, so a page that is re-injected
 * (for example after a reload) is handled correctly and a second, different
 * root in a test is not silently skipped.
 * @param {DiagRoot & DiagEvents} root
 */
export function installPageDiagnostics(root) {
  if (!root || root.__dshPageDiagnosticsInstalled) return
  const invoke = root.__TAURI_INTERNALS__?.invoke
  if (typeof invoke !== 'function') return
  root.__dshPageDiagnosticsInstalled = true
  root.__dshMaskDiagnosticMessage = maskMessage
  const send = (args) => {
    try { Promise.resolve(invoke('report_page_error', args)).catch(() => {}) } catch {}
  }
  root.addEventListener('error', event => {
    const detail = event && typeof event === 'object' ? event : {}
    send({
      kind: 'error',
      message: maskMessage(detail.message ?? ''),
      source: scriptBasename(detail.filename),
      line: typeof detail.lineno === 'number' ? detail.lineno : null,
      column: typeof detail.colno === 'number' ? detail.colno : null,
    })
  })
  root.addEventListener('unhandledrejection', event => {
    const reason = event && typeof event === 'object' ? event.reason : undefined
    send({ kind: 'rejection', message: maskMessage(describeReason(reason)), source: null, line: null, column: null })
  })
}

/**
 * A self-contained script the native side evaluates after page load. Written
 * as a function body string so it survives `eval` without module syntax.
 * The tab-kind list is read from the hook the client installs on the sidebar
 * registry; when that hook is absent the list is simply empty.
 */
export const pageSnapshotScript = `
(async () => {
  const stage = (name) => {
    try {
      const doc = window.document
      if (!doc) return
      const previous = doc.title
      const diagnostic = '[dsh-download] ' + name
      doc.title = diagnostic
      setTimeout(() => { if (doc.title === diagnostic) doc.title = previous }, 50)
    } catch {}
  }
  stage('snapshot-eval-start')
  const send = async (args) => {
    const invoke = window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke
    if (typeof invoke !== 'function') return
    try {
      stage('snapshot-ipc-start')
      await invoke('report_page_snapshot', args)
      stage('snapshot-ipc-sent')
    } catch (error) {
      stage('snapshot-ipc-error')
      try {
        const message = error && typeof error === 'object' && 'message' in error ? error.message : error
        await invoke('report_page_error', {
          kind: 'error', message: 'snapshot IPC failed: ' + String(message).slice(0, 400),
          source: null, line: null, column: null,
        })
      } catch {}
    }
  }
  const kinds = []
  try {
    const tabs = window.__dshSidebarTabsForDiagnostics
    if (tabs && typeof tabs.tabKinds === 'function') kinds.push(...tabs.tabKinds())
  } catch {}
  const entries = []
  let previewBootRevision = ''
  try {
    for (const entry of (window.__DSH_BOOT__ && window.__DSH_BOOT__.entries) || []) {
      if (entry && typeof entry.id === 'string') entries.push(entry.id)
      if (entry && entry.id === '@deepseek-ai/dsh-client-ui-sidebar-documentpreview' && typeof entry.rev === 'string') {
        previewBootRevision = entry.rev
      }
    }
  } catch {}
  await send({
    tabKinds: kinds,
    bootEntries: entries,
    loaderSeen: Boolean(window.__ModuleLoader__),
    previewState: typeof window.__dshDocumentPreviewState === 'string' ? window.__dshDocumentPreviewState : 'unseen',
    previewRevision: typeof window.__dshDocumentPreviewRevision === 'string' ? window.__dshDocumentPreviewRevision : '',
    previewBootRevision,
    previewProvideState: typeof window.__dshDocumentPreviewProvideState === 'string' ? window.__dshDocumentPreviewProvideState : 'not-observed',
  })
})()
`
