import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

type PageError = {
  kind: string
  message: string
  source: string | null
  line: number | null
  column: number | null
}

type NodeDiagnostics = {
  errors: PageError[]
  snapshot: null | {
    tabKinds: string[]
    bootEntries: string[]
    loaderSeen: boolean
    previewState?: string
    previewRevision?: string
    previewBootRevision?: string
    previewProvideState?: string
  }
}

/** Read-only, on-demand diagnostics for one already opened node page. */
export function NodeDiagnosticsButton({ id, name }: { id: string; name: string }) {
  const [open, setOpen] = useState(false)
  const [busy, setBusy] = useState(false)
  const [data, setData] = useState<NodeDiagnostics | null>(null)
  const [error, setError] = useState('')
  const [copied, setCopied] = useState(false)

  async function load() {
    setBusy(true)
    setError('')
    setCopied(false)
    try {
      setData(await invoke<NodeDiagnostics>('node_diagnostics', { id }))
    } catch (reason) {
      setData(null)
      setError(reason instanceof Error ? reason.message : String(reason))
    } finally {
      setBusy(false)
    }
  }

  async function toggle() {
    if (open) { setOpen(false); return }
    setOpen(true)
    await load()
  }

  async function copy() {
    if (!data) return
    try {
      await navigator.clipboard.writeText(JSON.stringify(data, null, 2))
      setCopied(true)
    } catch {
      setError('无法访问系统剪贴板，请手动选择下方 JSON 复制')
    }
  }

  return <div className="node-diagnostics">
    <button type="button" className="link-button" aria-expanded={open} onClick={() => void toggle()}>诊断</button>
    {open && <section className="diagnostics-panel" aria-label={`${name} 页面诊断`}>
      <div className="diagnostics-actions">
        <button type="button" onClick={() => void load()} disabled={busy}>{busy ? '读取中…' : '刷新'}</button>
        <button type="button" onClick={() => void copy()} disabled={!data}>{copied ? '已复制' : '复制 JSON'}</button>
        <button type="button" onClick={() => setOpen(false)}>关闭诊断</button>
      </div>
      {error && <p role="alert">{error}</p>}
      {data && <>
        <p><strong>文件预览：{data.snapshot?.tabKinds.includes('text') ? '已注册' : '未注册'}</strong></p>
        {data.snapshot?.previewState && <p>预览模块阶段：{data.snapshot.previewState}</p>}
        {data.snapshot?.previewProvideState && <p>预览服务读取：{data.snapshot.previewProvideState}</p>}
        {(data.snapshot?.previewRevision || data.snapshot?.previewBootRevision) && <p>
          预览修订：加载 {data.snapshot.previewRevision || '未知'} / 启动 {data.snapshot.previewBootRevision || '未知'}
        </p>}
        <p>已注册标签页类型：{data.snapshot?.tabKinds.join('、') || '（无快照）'}</p>
        <p>模块加载器：{data.snapshot?.loaderSeen ? '已发现' : '未发现'}；启动模块 {data.snapshot?.bootEntries.length ?? 0} 个</p>
        {data.snapshot && <details>
          <summary>启动模块清单</summary>
          <ul className="diagnostics-modules">{data.snapshot.bootEntries.map(entry => <li key={entry}>{entry}</li>)}</ul>
        </details>}
        <h4>页面脚本错误（{data.errors.length}）</h4>
        {data.errors.length === 0 ? <p>没有捕获到页面脚本错误</p> : <ul className="diagnostics-errors">
          {data.errors.map((item, index) => <li key={`${item.kind}-${index}`}>
            <strong>{item.kind}</strong> {item.message}
            {item.source && <small> {item.source}{item.line === null ? '' : `:${item.line}`}{item.column === null ? '' : `:${item.column}`}</small>}
          </li>)}
        </ul>}
        <details>
          <summary>原始 JSON</summary>
          <textarea readOnly rows={10} value={JSON.stringify(data, null, 2)} aria-label="诊断 JSON" />
        </details>
      </>}
    </section>}
  </div>
}
