import { useEffect, useState, type FormEvent } from 'react'
import { Chart } from './Chart'
import { ActionButton } from './Controls'
import { parseHistoryRange, type TimeRange } from './historyRange'

interface Session {
  id: string
  project: string
  columns: string[]
  startedMs: number
  duration: number
  samples: number
  size: number
  active: boolean
}

function formatSize(bytes: number) {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`
  return `${bytes} B`
}

interface View {
  rows: { time: number; values: (number | null)[] }[]
  sourceRows: number
  gaps?: [number, number][][]
}

const COLORS = ['#4aa3ff', '#ffb454', '#5fd38d', '#f26d78', '#b48ef2', '#4fd1c5']

async function read<T>(url: string, signal: AbortSignal): Promise<T> {
  const response = await fetch(url, { signal, cache: 'no-store' })
  if (!response.ok) throw new Error(await response.text())
  return response.json() as Promise<T>
}

export function History() {
  const [sessions, setSessions] = useState<Session[]>([])
  const [id, setId] = useState('')
  const [refresh, setRefresh] = useState(0)
  const [range, setRange] = useState<TimeRange>([0, 0])
  const [rangeVersion, setRangeVersion] = useState(0)
  const [rangeError, setRangeError] = useState('')
  const [result, setResult] = useState<{ key: string; view: View } | null>(null)
  const [listError, setListError] = useState('')
  const [loadError, setLoadError] = useState<{ key: string; message: string } | null>(null)
  const [listing, setListing] = useState(true)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null)
  const session = sessions.find((candidate) => candidate.id === id)
  const query = session ? `/api/sessions/${encodeURIComponent(session.id)}` : ''
  const params = new URLSearchParams({ from: String(range[0]), to: String(range[1]) })
  const viewUrl = session ? `${query}/view?${params}` : ''
  const requestKey = `${refresh}:${rangeVersion}:${viewUrl}`
  const view = result?.key === requestKey ? result.view : null
  const error = loadError?.key === requestKey ? loadError.message : ''
  const loading = Boolean(session && !view && !error)

  useEffect(() => {
    const controller = new AbortController()
    read<Session[]>('/api/sessions', controller.signal).then((items) => {
      if (controller.signal.aborted) return
      setSessions(items)
      setListing(false)
    }, (err: Error) => {
      if (controller.signal.aborted) return
      setListError(err.message)
      setListing(false)
    })
    return () => controller.abort()
  }, [refresh])

  useEffect(() => {
    if (!viewUrl) return
    const controller = new AbortController()
    read<View>(viewUrl, controller.signal).then((data) => {
      if (!controller.signal.aborted) setResult({ key: requestKey, view: data })
    }, (err: Error) => {
      if (!controller.signal.aborted) setLoadError({ key: requestKey, message: err.message })
    })
    return () => controller.abort()
  }, [viewUrl, requestKey])

  function showRange(next: TimeRange) {
    setRange(next)
    setRangeError('')
    setRangeVersion((value) => value + 1)
  }

  function select(nextId: string) {
    const next = sessions.find((item) => item.id === nextId)
    setId(nextId)
    showRange([0, next?.duration ?? 0])
  }

  function pan(direction: number) {
    if (!session) return
    const width = range[1] - range[0]
    const from = Math.max(0, Math.min(session.duration - width, range[0] + direction * width * 0.5))
    showRange([from, Math.min(session.duration, from + width)])
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!session) return
    const data = new FormData(event.currentTarget)
    try {
      showRange(parseHistoryRange(String(data.get('from') ?? ''), String(data.get('to') ?? ''), session.duration))
    } catch (cause) {
      setRangeError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  async function cleanup() {
    const total = sessions.reduce((sum, item) => sum + item.size, 0)
    if (!window.confirm(
      `将删除 ${sessions.length} 个历史会话（共 ${formatSize(total)}）。\n` +
      '正在录制的会话会保留；此操作不可恢复，确定继续？'
    )) return
    setBusy(true)
    setNotice(null)
    try {
      const response = await fetch('/api/sessions', { method: 'DELETE' })
      if (!response.ok) throw new Error(await response.text())
      const result = await response.json() as { deleted: number; failed: string[]; skipped: string | null }
      setId('')
      showRange([0, 0])
      setListing(true)
      setRefresh((value) => value + 1)
      setNotice({
        text: `已删除 ${result.deleted} 个会话` +
          (result.skipped ? `，保留正在录制的 ${result.skipped}` : '') +
          (result.failed.length ? `；${result.failed.length} 个删除失败` : ''),
        error: result.failed.length > 0,
      })
    } catch (cause) {
      setNotice({ text: cause instanceof Error ? cause.message : String(cause), error: true })
    } finally {
      setBusy(false)
    }
  }

  function exportCurrent() {
    if (!session) return
    // 服务端带 Content-Disposition: attachment，浏览器按下载处理，不会离开页面。
    window.location.assign(`/api/sessions/${encodeURIComponent(session.id)}/export`)
  }

  async function removeSession(sessionId: string) {
    if (!window.confirm(`删除会话 ${sessionId}？此操作不可恢复。`)) return
    setBusy(true)
    setNotice(null)
    try {
      const response = await fetch(`/api/sessions/${encodeURIComponent(sessionId)}`, { method: 'DELETE' })
      if (!response.ok) throw new Error(await response.text())
      if (sessionId === id) {
        setId('')
        showRange([0, 0])
      }
      setListing(true)
      setRefresh((value) => value + 1)
      setNotice({ text: `已删除 ${sessionId}`, error: false })
    } catch (cause) {
      setNotice({ text: cause instanceof Error ? cause.message : String(cause), error: true })
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="panel history">
      <div className="project-actions">
        <label>
          录制会话{' '}
          <select value={id} onChange={(event) => select(event.currentTarget.value)}>
            <option value="">选择会话</option>
            {sessions.map((item) => (
              <option key={item.id} value={item.id}>
                {item.project} · {new Date(item.startedMs).toLocaleString()} · {item.columns.length} 路
                {item.active ? ' · 录制中' : ''}
              </option>
            ))}
          </select>
        </label>
        <ActionButton icon="refresh" disabled={listing} onClick={() => {
          setListError('')
          setListing(true)
          setRefresh((value) => value + 1)
        }}>刷新列表</ActionButton>
        <ActionButton icon="download" disabled={!session || busy} onClick={exportCurrent}>导出会话（zip）</ActionButton>
        <ActionButton tone="danger" disabled={!session || busy || session.active}
          onClick={() => session && void removeSession(session.id)}>删除当前会话</ActionButton>
        <ActionButton tone="danger" disabled={listing || busy || sessions.length === 0}
          onClick={() => void cleanup()}>清理历史会话…</ActionButton>
      </div>
      {listError && <p role="alert">{listError}</p>}
      {notice && <p role={notice.error ? 'alert' : 'status'}>{notice.text}</p>}
      {listing && <p role="status">正在读取会话列表…</p>}
      {!listing && !listError && sessions.length === 0 && <p>暂无录制会话。</p>}
      {session && (
        <>
          <p className="hint">
            {session.samples.toLocaleString()} 条采样 · {session.duration.toFixed(2)} 秒 · {formatSize(session.size)}
            {session.active ? ' · 录制中' : ''} · 拖选波形可放大
          </p>
          <form className="project-actions" onSubmit={submit} onChange={() => setRangeError('')}
            noValidate key={`${id}:${rangeVersion}`}>
            <label>起点（秒） <input type="number" name="from" required min="0" max={session.duration} step="any" defaultValue={range[0]} /></label>
            <label>终点（秒） <input type="number" name="to" required min="0" max={session.duration} step="any" defaultValue={range[1]} /></label>
            <ActionButton type="submit" tone="primary">查看区间</ActionButton>
            <button type="button" disabled={range[0] <= 0 || range[0] === range[1]} onClick={() => pan(-1)}>向前</button>
            <button type="button" disabled={range[1] >= session.duration || range[0] === range[1]} onClick={() => pan(1)}>向后</button>
            <button type="button" onClick={() => showRange([0, session.duration])}>全段</button>
            <a className="control-link" href={`${query}/csv?${params}`}>导出区间 CSV</a>
          </form>
          {rangeError && <p role="alert">{rangeError}</p>}
          {loading && <p role="status">正在加载波形…</p>}
          {error && <p role="alert">{error}</p>}
          {view && (
            <>
              <p className="hint">显示 {view.rows.length.toLocaleString()} / {view.sourceRows.toLocaleString()} 条采样</p>
              {view.rows.length > 0 ? (
                <Chart
                  curves={session.columns.map((label, index) => ({ id: `${session.id}:${index}`, label, color: COLORS[index % COLORS.length] }))}
                  xs={view.rows.map((row) => row.time)}
                  ys={session.columns.map((_, index) => view.rows.map((row) => row.values[index]))}
                  historyGaps={view.gaps}
                  timeRange={range}
                  onSelectRange={(from, to) => showRange([Math.max(0, from), Math.min(session.duration, to)])}
                  height={420}
                />
              ) : <p>此区间没有采样。</p>}
            </>
          )}
        </>
      )}
    </section>
  )
}
