import { useEffect, useMemo, useState } from 'react'
import { ActionButton } from './Controls'
import type { Project } from './station'
import { EMPTY_TEMPLATE, parseTemplate, TemplateForms, type Selection, type Template } from './TemplateForms'

interface TemplateEntry {
  id: string
  name: string
  signals: number
  charts: number
  commands: number
  valid: boolean
  error?: string
  active: boolean
  default: boolean
}

interface DeviceEntry {
  id: string
  name: string
  eds?: string | null
  objects?: number | null
  edsError?: string
}

interface TemplateDraft {
  id: string | null
  saved: Template | null
  project: Template
}

function deviceLabel(device: DeviceEntry) {
  if (!device.eds) return `${device.name}（无 EDS）`
  if (device.edsError) return `${device.name}（EDS 解析失败）`
  if (device.objects != null) return `${device.name}（${device.objects} 对象）`
  return device.name
}

export function ProjectEditor({ visible, connectedAt, active, selection, onSelect }: {
  visible: boolean
  connectedAt: number | null
  active: Project | null | undefined
  selection: Selection | null
  onSelect: (selection: Selection | null) => void
}) {
  const [draft, setDraft] = useState<TemplateDraft | null>(null)
  const [json, setJson] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [feedback, setFeedback] = useState<{ message: string; error: boolean } | null>(null)
  const [templates, setTemplates] = useState<TemplateEntry[]>([])
  const [templateError, setTemplateError] = useState('')
  const [libraryBusy, setLibraryBusy] = useState(false)
  const [deviceOptions, setDeviceOptions] = useState<DeviceEntry[]>([])
  const [addNode, setAddNode] = useState('')
  const [addDevice, setAddDevice] = useState('')
  const [addNote, setAddNote] = useState('')
  const project = draft?.project ?? active ?? EMPTY_TEMPLATE
  const selectedId = draft?.id
  const deviceRefs = project.devices ?? []
  const selected = templates.find((entry) => entry.id === selectedId) ?? null
  const hasDefault = templates.some((entry) => entry.default)
  const dirty = useMemo(() => draft !== null && draft.project !== draft.saved &&
    JSON.stringify(draft.project) !== JSON.stringify(draft.saved), [draft])
  const rawJsonDirty = useMemo(() => json !== null && json !== JSON.stringify(project, null, 2), [json, project])
  const unfinished = json !== null || selection !== null
  const warnBeforeLeaving = dirty || rawJsonDirty || selection !== null

  useEffect(() => {
    if (!warnBeforeLeaving) return
    function beforeUnload(event: BeforeUnloadEvent) {
      event.preventDefault()
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', beforeUnload)
    return () => window.removeEventListener('beforeunload', beforeUnload)
  }, [warnBeforeLeaving])

  async function fetchTemplates(signal?: AbortSignal) {
    const response = await fetch('/api/templates', { cache: 'no-store', signal })
    if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
    const items = await response.json() as TemplateEntry[]
    if (!signal?.aborted) {
      setTemplates(items)
      setTemplateError('')
    }
    return items
  }

  async function loadTemplates() {
    setLibraryBusy(true)
    try {
      await fetchTemplates()
    } catch (cause) {
      setTemplateError(`读取模板库失败（${cause instanceof Error ? cause.message : String(cause)}）`)
    } finally {
      setLibraryBusy(false)
    }
  }

  async function readTemplate(id: string, signal?: AbortSignal) {
    const response = await fetch(`/api/templates/${encodeURIComponent(id)}`, { cache: 'no-store', signal })
    if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
    return parseTemplate(JSON.stringify(await response.json()))
  }

  async function loadTemplate(id: string) {
    const next = await readTemplate(id)
    setLoaded(id, next)
  }

  async function loadDevices(signal?: AbortSignal) {
    try {
      const response = await fetch('/api/devices', { cache: 'no-store', signal })
      if (!response.ok) throw new Error(await response.text())
      const data = await response.json() as { devices: DeviceEntry[] }
      if (signal?.aborted) return
      setDeviceOptions(data.devices)
      setAddDevice((current) => current && data.devices.some((item) => item.id === current)
        ? current
        : data.devices[0]?.id ?? '')
    } catch (cause) {
      if (!signal?.aborted) {
        setFeedback({ message: cause instanceof Error ? cause.message : String(cause), error: true })
      }
    }
  }

  useEffect(() => {
    if (!visible) return
    const controller = new AbortController()
    const { signal } = controller
    void (async () => {
      setLibraryBusy(true)
      void loadDevices(signal)
      try {
        const items = await fetchTemplates(signal)
        const running = items.find((entry) => entry.active)
        if (!signal.aborted && running && !draft) {
          const next = await readTemplate(running.id, signal)
          if (!signal.aborted) {
            setDraft((current) => current ?? { id: running.id, saved: next, project: next })
          }
        }
      } catch (cause) {
        if (!signal.aborted) {
          setTemplateError(`读取模板库失败（${cause instanceof Error ? cause.message : String(cause)}）`)
        }
      } finally {
        if (!signal.aborted) setLibraryBusy(false)
      }
    })()
    return () => controller.abort()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible, connectedAt])

  async function run(action: () => Promise<void>) {
    setBusy(true)
    setFeedback(null)
    try {
      await action()
    } catch (error) {
      setFeedback({ message: error instanceof Error ? error.message : String(error), error: true })
    } finally {
      setBusy(false)
    }
  }

  function setLoaded(id: string, next: Template) {
    setDraft({ id, saved: next, project: next })
    setJson(null)
    onSelect(null)
  }

  function updateDraft(next: Template) {
    setDraft((current) => ({ id: current?.id ?? null, saved: current?.saved ?? null, project: next }))
    setFeedback(null)
  }

  function confirmDiscard() {
    return !warnBeforeLeaving || window.confirm('当前编辑内容还未保存，确定放弃修改？')
  }

  async function selectTemplate(entry: TemplateEntry) {
    if (!entry.valid || entry.id === selectedId) return
    if (!confirmDiscard()) return
    await run(async () => {
      await loadTemplate(entry.id)
      setFeedback(null)
    })
  }

  async function createBlank() {
    const name = window.prompt('新模板名称（保存为 <名称>.json）')
    if (!name?.trim() || !confirmDiscard()) return
    await run(async () => {
      const response = await fetch('/api/templates', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: name.trim() }),
      })
      if (!response.ok) throw new Error(await response.text())
      const result = await response.json() as { id: string }
      await loadTemplates()
      await loadTemplate(result.id)
      setFeedback({ message: `已创建模板 ${result.id}`, error: false })
    })
  }

  async function importTemplate(file: File) {
    let parsed: Template
    try {
      parsed = parseTemplate(await file.text())
    } catch (cause) {
      setFeedback({ message: cause instanceof Error ? cause.message : String(cause), error: true })
      return
    }
    const suggested = (parsed.name || file.name.replace(/\.json$/i, '')).trim()
    const name = window.prompt('导入为新模板，请输入名称', suggested)
    if (!name?.trim() || !confirmDiscard()) return
    await run(async () => {
      const response = await fetch('/api/templates', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: name.trim(), project: parsed }),
      })
      if (!response.ok) throw new Error(await response.text())
      const result = await response.json() as { id: string }
      await loadTemplates()
      await loadTemplate(result.id)
      setFeedback({ message: `已导入模板 ${result.id}`, error: false })
    })
  }

  async function deviceWarning() {
    try {
      const response = await fetch('/api/project/devices/status', { cache: 'no-store' })
      if (!response.ok) return ''
      const data = await response.json() as { devices: { node: number; status: string }[] }
      const issues = data.devices.filter(
        (item) => item.status !== 'ok' && item.status !== 'confirmed'
      )
      if (issues.length === 0) return ''
      const labels: Record<string, string> = {
        offline: '未连接',
        mismatch: '身份不符',
        unknown: '身份无法确认',
        missing: '设备库缺少',
      }
      return `；设备提醒：${issues
        .map((item) => `0x${item.node.toString(16).toUpperCase()}: ${labels[item.status] ?? item.status}`)
        .join('，')}`
    } catch {
      return ''
    }
  }

  async function saveSelected() {
    if (!selected || !dirty || unfinished) return
    await run(async () => {
      const response = await fetch(`/api/templates/${encodeURIComponent(selected.id)}`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(project),
      })
      if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
      setDraft({ id: selected.id, saved: project, project })
      await loadTemplates()
      setFeedback({ message: `已保存模板 ${selected.id}`, error: false })
    })
  }

  async function applySelected() {
    if (!selected || dirty || unfinished) return
    if (!window.confirm(`将已保存的模板「${selected.id}」应用到工作台？`)) return
    await run(async () => {
      const response = await fetch(`/api/templates/${encodeURIComponent(selected.id)}/apply`, { method: 'POST' })
      if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
      setLoaded(selected.id, parseTemplate(JSON.stringify(await response.json())))
      await loadTemplates()
      setFeedback({ message: `已应用模板 ${selected.id}${await deviceWarning()}`, error: false })
    })
  }

  async function setDefaultSelected() {
    if (!selected) return
    if (!window.confirm(`把「${selected.name || selected.id}」设为下次启动的默认模板？`)) return
    await run(async () => {
      const response = await fetch(`/api/templates/${encodeURIComponent(selected.id)}/default`, { method: 'POST' })
      if (!response.ok) throw new Error(await response.text())
      await loadTemplates()
      setFeedback({ message: `默认模板已设为 ${selected.id}`, error: false })
    })
  }

  function exportSelected() {
    if (!selected) return
    window.location.assign(`/api/templates/${encodeURIComponent(selected.id)}/export`)
  }

  function updateDeviceRefs(next: NonNullable<Template['devices']>) {
    updateDraft({ ...project, devices: next } as Template)
  }

  function addDeviceRef() {
    const match = /^0x([\da-f]{1,2})$/i.exec(addNode.trim())
    if (!match) {
      setFeedback({ message: '节点 ID 需写成 0x 开头的十六进制，例如 0x10', error: true })
      return
    }
    const node = Number.parseInt(match[1], 16)
    if (node < 1 || node > 127) {
      setFeedback({ message: '节点 ID 需在 0x01–0x7F', error: true })
      return
    }
    if (!addDevice) {
      setFeedback({ message: '请选择设备库里的设备', error: true })
      return
    }
    const duplicate = deviceRefs.some((ref) => {
      const text = String(ref.node ?? '')
      const value = /^0x/i.test(text) ? Number.parseInt(text.slice(2), 16) : Number(text)
      return value === node
    })
    if (duplicate) {
      setFeedback({ message: `节点 0x${node.toString(16).toUpperCase()} 已在模板设备里`, error: true })
      return
    }
    const text = `0x${node.toString(16).toUpperCase().padStart(2, '0')}`
    updateDeviceRefs([...deviceRefs, { node: text, device: addDevice, note: addNote.trim() }])
    setAddNode('')
    setAddNote('')
  }

  async function deleteSelected() {
    if (!selected) return
    const warnings = [
      selected.active ? '该模板正在使用：删除后运行中的工程不受影响，但模板文件会消失。' : '',
      selected.default ? '该模板是默认模板：删除后会清除默认模板指针。' : '',
    ].filter(Boolean).join('\n')
    if (!window.confirm(
      `删除模板「${selected.name || selected.id}」？此操作不可恢复。` +
      (warnings ? `\n${warnings}` : '')
    )) return
    await run(async () => {
      const response = await fetch(`/api/templates/${encodeURIComponent(selected.id)}`, { method: 'DELETE' })
      if (!response.ok) throw new Error(await response.text())
      setDraft(null)
      setJson(null)
      onSelect(null)
      await loadTemplates()
      setFeedback({ message: `已删除模板 ${selected.id}`, error: false })
    })
  }

  return (
    <section className="panel project-editor">
      <div className="panel-head"><h2>工程模板</h2></div>
      <div className="project-actions">
        <ActionButton icon="add" disabled={busy} onClick={() => void createBlank()}>新建空白模板</ActionButton>
        <ActionButton icon="save" disabled={busy || !selected || !dirty || unfinished} onClick={() => void saveSelected()}>保存模板</ActionButton>
        <ActionButton tone="primary" disabled={busy || !selected || dirty || unfinished} onClick={() => void applySelected()}>应用此模板</ActionButton>
        <button type="button" disabled={busy || !selected} onClick={() => void setDefaultSelected()}>设为默认模板</button>
        <ActionButton icon="download" disabled={busy || !selected} onClick={exportSelected}>导出此模板</ActionButton>
        <ActionButton tone="danger" disabled={busy || !selected} onClick={() => void deleteSelected()}>删除此模板</ActionButton>
      </div>
      <p className="hint">
        「保存模板」写入选中的文件。「应用此模板」将已保存的模板切换到工作台运行。
      </p>
      {(dirty || rawJsonDirty) && <p role="status">未保存修改{unfinished ? '，请先完成当前编辑' : ''}</p>}
      {unfinished && !dirty && !rawJsonDirty && <p className="hint">完成当前编辑后可保存或应用模板。</p>}
      {feedback && <p role={feedback.error ? 'alert' : 'status'}>{feedback.message}</p>}

      <div className="template-library">
        <div className="template-library-head">
          <h3>模板库</h3>
          <span className="hint">{hasDefault ? '选择模板后使用上方按钮' : '尚未设置默认模板'}</span>
          <label className="template-import">
            导入模板（JSON 格式）
            <input type="file" accept=".json,application/json" disabled={busy || libraryBusy}
              onChange={(event) => {
                const file = event.currentTarget.files?.[0]
                event.currentTarget.value = ''
                if (file) void importTemplate(file)
              }} />
          </label>
          <ActionButton icon="refresh" disabled={libraryBusy} onClick={() => void loadTemplates()}>
            {libraryBusy ? '读取中…' : '刷新'}
          </ActionButton>
        </div>
        {templateError && <p role="alert">{templateError}</p>}
        {!hasDefault && templates.length > 0 && (
          <p role="alert">未设置默认模板：选择模板后点「设为默认模板」，下次启动会加载它。</p>
        )}
        {!libraryBusy && !templateError && templates.length === 0 && (
          <p className="hint">模板目录里没有 JSON 文件，先新建或导入。</p>
        )}
        {templates.length > 0 && (
          <table>
            <thead><tr><th aria-label="选择" /><th>文件</th><th>名称</th><th>内容</th><th>标记</th></tr></thead>
            <tbody>{templates.map((entry) => (
              <tr key={entry.id} className={entry.id === selectedId ? 'selected' : ''}>
                <td>
                  <input type="radio" name="template" aria-label={`选择 ${entry.id}`}
                    checked={entry.id === selectedId} disabled={busy || libraryBusy || !entry.valid}
                    onChange={() => void selectTemplate(entry)} />
                </td>
                <td><code>{entry.id}</code></td>
                <td>{entry.valid ? entry.name || '未命名' : <span className="hint">{entry.error}</span>}</td>
                <td>{entry.valid
                  ? `${entry.signals} 信号 · ${entry.charts} 图 · ${entry.commands} 指令`
                  : '—'}</td>
                <td>
                  {entry.default && <span className="tag">默认</span>}
                  {entry.active && <span className="tag">使用中</span>}
                </td>
              </tr>
            ))}</tbody>
          </table>
        )}
      </div>

      <div className="template-library template-devices">
        <div className="template-library-head">
          <h3>模板设备</h3>
          <span className="hint">应用模板时同步到设备库绑定</span>
          <button type="button" disabled={busy} onClick={() => void loadDevices()}>刷新设备</button>
        </div>
        {deviceOptions.length === 0 && (
          <p className="hint">设备库为空；先在「CANopen 控制台」存入设备库或更新 EDS。</p>
        )}
        {deviceRefs.length > 0 && (
          <table>
            <thead><tr><th>节点</th><th>设备</th><th>备注</th><th>操作</th></tr></thead>
            <tbody>{deviceRefs.map((ref, index) => {
              const deviceId = String(ref.device ?? '')
              const exists = deviceOptions.some((item) => item.id === deviceId)
              return (
                <tr key={`${deviceId}:${index}`}>
                  <td>
                    <input className="template-node-input" value={String(ref.node ?? '')} disabled={busy}
                      onChange={(event) => updateDeviceRefs(deviceRefs.map((item, i) =>
                        i === index ? { ...item, node: event.target.value } : item))} />
                  </td>
                  <td>
                    <select value={deviceId} disabled={busy}
                      onChange={(event) => updateDeviceRefs(deviceRefs.map((item, i) =>
                        i === index ? { ...item, device: event.target.value } : item))}>
                      {!exists && <option value={deviceId}>{deviceId || '（空）'}（设备库中不存在）</option>}
                      {deviceOptions.map((item) => <option key={item.id} value={item.id}>{deviceLabel(item)}</option>)}
                    </select>
                  </td>
                  <td>
                    <input value={ref.note ?? ''} disabled={busy}
                      onChange={(event) => updateDeviceRefs(deviceRefs.map((item, i) =>
                        i === index ? { ...item, note: event.target.value } : item))} />
                  </td>
                  <td>
                    <button type="button" disabled={busy}
                      onClick={() => updateDeviceRefs(deviceRefs.filter((_, i) => i !== index))}>移除</button>
                  </td>
                </tr>
              )
            })}</tbody>
          </table>
        )}
        <div className="project-actions">
          <label>节点 <input className="template-node-input" value={addNode} placeholder="0x10"
            disabled={busy} onChange={(event) => setAddNode(event.target.value)} /></label>
          <label>设备
            <select value={addDevice} disabled={busy || deviceOptions.length === 0}
              onChange={(event) => setAddDevice(event.target.value)}>
              <option value="" disabled>选择设备</option>
              {deviceOptions.map((item) => <option key={item.id} value={item.id}>{deviceLabel(item)}</option>)}
            </select>
          </label>
          <label>备注 <input value={addNote} disabled={busy}
            onChange={(event) => setAddNote(event.target.value)} /></label>
          <button type="button" disabled={busy || !addDevice || !addNode.trim()} onClick={addDeviceRef}>添加设备</button>
        </div>
      </div>

      <TemplateForms
        project={project}
        selection={selection}
        onSelect={onSelect}
        onChange={updateDraft}
        busy={busy || json !== null}
      />
      <div className="template-json">
        {json === null ? (
          <button type="button" disabled={busy || !!selection} onClick={() => setJson(JSON.stringify(project, null, 2))}>
            编辑原始 JSON
          </button>
        ) : (
          <>
            <textarea aria-label="工程 JSON" spellCheck={false} value={json} disabled={busy}
              onChange={(event) => setJson(event.target.value)} />
            <div className="project-actions">
              <button type="button" disabled={busy} onClick={() => void run(async () => {
                updateDraft(parseTemplate(json))
                setJson(null)
              })}>更新草稿</button>
              <button type="button" disabled={busy} onClick={() => { setJson(null); setFeedback(null) }}>取消 JSON 编辑</button>
            </div>
          </>
        )}
      </div>
    </section>
  )
}
