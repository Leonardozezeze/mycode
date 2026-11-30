import { useEffect, useState } from 'react'
import { mergeDictionary, type ObjectEntry } from './ObjectDictionary'
import { PDO_TYPES } from './pdoTypes'

interface Mapping {
  rawCobId: number
  fields: { index: number; subindex: number; offset: number; bits: number }[]
}

interface Frame {
  cobId: number
  payload: number[]
}

interface SyncStatus {
  running: boolean
  periodMs: number | null
  overflow: number | null
  reason: string | null
}

const hex = (value: number, width = 2) => value.toString(16).toUpperCase().padStart(width, '0')
const address = ({ index, subindex }: Mapping['fields'][number]) => `0x${hex(index, 4)}:${hex(subindex)}`
const describeFrame = ({ cobId, payload }: Frame) =>
  `COB-ID 0x${hex(cobId, 3)} · ${payload.length} 字节 · ${payload.map((value) => hex(value)).join(' ')}`

async function post<T>(path: string, body: unknown): Promise<T> {
  const response = await fetch(`/api/canopen/${path}`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  })
  if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
  return response.json() as Promise<T>
}

export function CanControls({ canInterface, revision, node, operational, busy, setBusy }: {
  canInterface: string | null
  revision: number | undefined
  node: number
  operational: boolean
  busy: boolean
  setBusy: (busy: boolean) => void
}) {
  const [pdo, setPdo] = useState('1')
  const [mapping, setMapping] = useState<Mapping | null>(null)
  const [dictionary, setDictionary] = useState<ObjectEntry[]>([])
  const [values, setValues] = useState<string[]>([])
  const [preview, setPreview] = useState<Frame | null>(null)
  const [period, setPeriod] = useState('100')
  const [overflow, setOverflow] = useState('0')
  const [sync, setSync] = useState<SyncStatus | null>(null)
  const [syncRefresh, setSyncRefresh] = useState(0)
  const [statusError, setStatusError] = useState('')
  const [result, setResult] = useState<{ text: string; error: boolean } | null>(null)
  const ready = canInterface !== null && revision !== undefined
  const hasNode = Number.isInteger(node) && node >= 1 && node <= 127
  const number = Number(pdo)
  const fields = mapping?.fields.map((field) => {
    const entry = dictionary.find((item) => item.index === field.index && item.subindex === field.subindex)
    const type = entry?.dataType != null ? PDO_TYPES[entry.dataType] : undefined
    const typed = type?.widths.includes(field.bits) ? type : undefined
    return { ...field, name: entry?.name, typeName: typed?.name, dataType: typed ? entry?.dataType : undefined }
  }) ?? []
  const frameRequest = { node, pdo: number, revision, mapping,
    values: fields.map((field, index) => ({ text: values[index], dataType: field.dataType })) }
  const canPreview = ready && hasNode && fields.length > 0 && values.every((value) => value.trim())

  useEffect(() => {
    const abort = new AbortController()
    let timer: number | undefined
    async function refresh() {
      try {
        const response = await fetch('/api/canopen/sync', { cache: 'no-store', signal: abort.signal })
        if (response.status === 409) return
        if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
        const status = await response.json() as SyncStatus
        if (!abort.signal.aborted) {
          setSync(status)
          setStatusError('')
        }
      } catch (cause) {
        if (!abort.signal.aborted) setStatusError(`读取 SYNC 状态失败：${String(cause)}`)
      } finally {
        if (!abort.signal.aborted) timer = window.setTimeout(refresh, 750)
      }
    }
    void refresh()
    return () => { abort.abort(); window.clearTimeout(timer) }
  }, [syncRefresh])

  async function run(action: () => Promise<void>) {
    setBusy(true)
    setResult(null)
    try {
      await action()
    } catch (cause) {
      setResult({ text: cause instanceof Error ? cause.message : String(cause), error: true })
    } finally {
      setBusy(false)
    }
  }

  function readMapping() {
    setMapping(null)
    setPreview(null)
    void run(async () => {
      const next = await post<Mapping>('rpdo', { node, pdo: number })
      let entries: ObjectEntry[] = []
      try {
        const response = await fetch(`/api/canopen/node/dictionary?node=${node}`, { cache: 'no-store' })
        if (response.ok) entries = (await response.json() as { entries: ObjectEntry[] }).entries
      } catch {
        // 映射本身仍可用，可按原始位值填写。
      }
      setDictionary(mergeDictionary(entries))
      setValues(next.fields.map(() => ''))
      setMapping(next)
    })
  }

  function sendRpdo() {
    if (!preview || !canInterface || !operational) return
    if (!window.confirm(`${canInterface} · 节点 0x${hex(node)} · 发送 RPDO${number}\n${describeFrame(preview)}？`)) return
    void run(async () => {
      const response = await post<{ message: string }>('rpdo/send', { ...frameRequest, preview, confirmed: true })
      setResult({ text: response.message, error: false })
    })
  }

  function controlSync(action: 'once' | 'start' | 'stop') {
    if (!ready || !canInterface) return
    const periodMs = Number(period)
    const count = Number(overflow)
    const description = action === 'once' ? '发送单次 SYNC（0x080 · 0 字节）'
      : action === 'stop' ? '停止周期 SYNC'
      : `启动周期 SYNC · ${periodMs} ms · ${count ? `计数上限 ${count}` : '空帧'}`
    if (!window.confirm(`${canInterface} · ${description}？`)) return
    void run(async () => {
      const response = await post<{ message: string }>('sync', { action, periodMs, overflow: count, revision, confirmed: true })
      if (action === 'start') setSync({ running: true, periodMs, overflow: count, reason: null })
      if (action === 'stop') setSync({ running: false, periodMs: null, overflow: null, reason: null })
      setSyncRefresh((value) => value + 1)
      setResult({ text: response.message, error: false })
    })
  }

  const validPeriod = Number.isInteger(Number(period)) && Number(period) >= 1 && Number(period) <= 60_000
  const count = Number(overflow)
  const validCount = overflow.trim() !== '' && Number.isInteger(count) && (count === 0 || (count >= 2 && count <= 240))
  return (
    <section className="panel diagnostics-panel">
      <div className="panel-head"><h2>RPDO / SYNC</h2></div>
      <div className="project-actions">
        <label>RPDO 编号 <input className="template-node-input" type="number" min="1" max="512" step="1" value={pdo}
          disabled={busy} onChange={(event) => { setPdo(event.currentTarget.value); setMapping(null); setPreview(null); setResult(null) }} /></label>
        <button type="button" disabled={!ready || !hasNode || busy || !Number.isInteger(number) || number < 1 || number > 512}
          onClick={readMapping}>读取 RPDO 映射</button>
        {hasNode && <span className="hint">节点 0x{hex(node)}{operational ? '' : ' · 发送需要运行状态和有效心跳'}</span>}
      </div>
      {mapping && (fields.length === 0 ? <p className="hint">该 RPDO 未配置映射字段。</p> : <>
        <table>
          <thead><tr><th>对象</th><th>位宽</th><th>类型</th><th>发送值</th></tr></thead>
          <tbody>{fields.map((field, index) => <tr key={field.offset}>
            <td><code>{address(field)}</code>{field.name && ` ${field.name}`}</td><td>{field.bits}</td>
            <td>{field.typeName ?? '原始位值'}</td>
            <td><input aria-label={`${address(field)} 发送值`} className="sdo-write-value" value={values[index]}
              placeholder={field.typeName ? '数值或 0x…' : '0x…'} disabled={busy} onChange={(event) => {
                const text = event.currentTarget.value
                setValues((current) => current.map((value, slot) => slot === index ? text : value))
                setPreview(null)
                setResult(null)
              }} /></td>
          </tr>)}</tbody>
        </table>
        <div className="project-actions">
          <button type="button" disabled={busy || !canPreview} onClick={() => void run(async () => {
            setPreview(await post<Frame>('rpdo/preview', frameRequest))
          })}>预览 RPDO</button>
          <button type="button" disabled={busy || !ready || !operational || !preview} onClick={sendRpdo}>发送 RPDO</button>
          {preview && <code>{describeFrame(preview)}</code>}
        </div>
      </>)}
      <div className="project-actions diagnostics-pdo">
        <button type="button" disabled={!ready || busy || sync?.running} onClick={() => controlSync('once')}>发送单次 SYNC</button>
        <label>周期（ms） <input className="template-node-input" type="number" min="1" max="60000" step="1" value={period}
          disabled={busy || sync?.running} onChange={(event) => setPeriod(event.currentTarget.value)} /></label>
        <label>计数上限 <input className="template-node-input" type="number" min="0" max="240" step="1" value={overflow}
          disabled={busy || sync?.running} onChange={(event) => setOverflow(event.currentTarget.value)} /></label>
        <button type="button" disabled={!ready || busy || sync?.running || !validPeriod || !validCount}
          onClick={() => controlSync('start')}>启动周期 SYNC</button>
        <button type="button" disabled={!ready || busy || !sync?.running} onClick={() => controlSync('stop')}>停止周期 SYNC</button>
      </div>
      <p className="hint">计数上限填 0 发送空帧，填 2–240 启用计数器。</p>
      {sync?.running && <p role="status">周期 SYNC 运行中 · {sync.periodMs} ms · {sync.overflow ? `计数上限 ${sync.overflow}` : '空帧'}</p>}
      {sync?.reason && <p role="alert">{sync.reason}</p>}
      {statusError && <p role="alert">{statusError}</p>}
      {result && <p role={result.error ? 'alert' : 'status'}>{result.text}</p>}
    </section>
  )
}
