// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { NodeDiagnosticsButton } from '../src/NodeDiagnostics'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
afterEach(cleanup)

const payload = {
  errors: [{ kind: 'error', message: 'preview failed', source: 'client.js', line: 42, column: 3 }],
  snapshot: {
    tabKinds: ['files', 'text'],
    bootEntries: ['@deepseek-ai/dsh-client-ui-sidebar-documentpreview'],
    loaderSeen: true,
  },
}

it('loads diagnostics on demand and highlights whether file preview is registered', async () => {
  vi.mocked(invoke).mockResolvedValue(payload)
  render(<NodeDiagnosticsButton id="node-1" name="Mac Mini" />)
  expect(invoke).not.toHaveBeenCalled()
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '诊断' })) })
  expect(invoke).toHaveBeenCalledWith('node_diagnostics', { id: 'node-1' })
  expect(screen.getByText('文件预览：已注册')).toBeDefined()
  expect(screen.getAllByText(/preview failed/).length).toBeGreaterThan(0)
  expect(screen.getAllByText(/client.js:42:3/).length).toBeGreaterThan(0)
  expect(screen.getAllByText(/sidebar-documentpreview/).length).toBeGreaterThan(0)
})

it('makes a missing text previewer and an empty error log explicit', async () => {
  vi.mocked(invoke).mockResolvedValue({ errors: [], snapshot: { tabKinds: ['files'], bootEntries: [], loaderSeen: true } })
  render(<NodeDiagnosticsButton id="node-2" name="Mac Mini" />)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '诊断' })) })
  expect(screen.getByText('文件预览：未注册')).toBeDefined()
  expect(screen.getByText('没有捕获到页面脚本错误')).toBeDefined()
})

it('shows a native error without dumping it into the node list', async () => {
  vi.mocked(invoke).mockRejectedValue(new Error('backend unavailable'))
  render(<NodeDiagnosticsButton id="node-3" name="Mac Mini" />)
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '诊断' })) })
  expect(screen.getByRole('alert').textContent).toContain('backend unavailable')
  fireEvent.click(screen.getByRole('button', { name: '关闭诊断' }))
  expect(screen.queryByRole('alert')).toBeNull()
})
