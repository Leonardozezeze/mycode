import { useEffect, useRef, useState } from 'react'

interface LogEntry {
  seq: number
  timeMs: number
  level: string
  target: string
  message: string
}

const LEVELS = ['全部', 'INFO', 'WARN', 'ERROR'] as const
const ALL = '全部'
const MAX_ROWS = 1000

function shortTarget(target: string) {
  const index = target.lastIndexOf('::')
  return index >= 0 ? target.slice(index + 2) : target
}

function clock(ms: number) {
  const date = new Date(ms)
  const time = [date.getHours(), date.getMinutes(), date.getSeconds()]
    .map((value) => String(value).padStart(2, '0'))
    .join(':')
  return `${time}.${String(date.getMilliseconds()).padStart(3, '0')}`
}

function save(rows: LogEntry[]) {
  const text = rows
    .map((row) => `${new Date(row.timeMs).toISOString()} ${row.level.padEnd(5)} ${shortTarget(row.target)} ${row.message}`)
    .join('\n')
  const url = URL.createObjectURL(new Blob([text + '\n'], { type: 'text/plain' }))
  const link = document.createElement('a')
  link.href = url
  link.download = `station-log-${new Date().toISOString().replace(/[:.]/g, '-')}.log`
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}

/**
 * 运行日志。
 *
 * 后端在内存里保留最近 2000 条，这里带序号增量拉取；只显示最近的 1000 条，
 * 避免每秒重绘几千行。冻结只是暂停视图，后台仍在继续收集。
 */
export function LogPanel() {
  const [entries, setEntries] = useState<LogEntry[]>([])
  const [level, setLevel] = useState<(typeof LEVELS)[number]>(ALL)
  const [target, setTarget] = useState(ALL)
  const [search, setSearch] = useState('')
  const [frozen, setFrozen] = useState<LogEntry[] | null>(null)
  const [error, setError] = useState('')
  const next = useRef<number | null>(null)
  const stick = useRef(true)
  const list = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    let closed = false
    let timer: number | undefined

    async function poll() {
      try {
        const sent = next.current
        const query = sent == null ? '?limit=1000' : `?after=${sent}&limit=500`
        const response = await fetch(`/api/logs${query}`, { cache: 'no-store' })
        if (!response.ok) throw new Error(await response.text())
        const data = await response.json() as { entries: LogEntry[]; next: number }
        if (closed) return
        // 服务重启后序号归零：丢掉旧视图，下一次从新服务的尾部重新拉。
        if (sent != null && data.next < sent) {
          next.current = null
          setEntries([])
          setFrozen(null)
          return
        }
        next.current = data.next
        setError('')
        if (data.entries.length > 0) {
          setEntries((current) => {
            const merged = [...current, ...data.entries]
            return merged.length > MAX_ROWS ? merged.slice(merged.length - MAX_ROWS) : merged
          })
        }
      } catch (cause) {
        if (!closed) setError(cause instanceof Error ? cause.message : String(cause))
      } finally {
        if (!closed) timer = window.setTimeout(poll, 1000)
      }
    }

    void poll()
    return () => {
      closed = true
      window.clearTimeout(timer)
    }
  }, [])

  const sources = [...new Set(entries.map((entry) => shortTarget(entry.target)))].sort()
  const needle = search.trim().toLowerCase()
  const filtered = entries.filter((entry) => {
    if (level !== ALL && entry.level !== level) return false
    if (target !== ALL && shortTarget(entry.target) !== target) return false
    if (needle && !`${entry.message} ${entry.target}`.toLowerCase().includes(needle)) return false
    return true
  })
  const shown = frozen ?? filtered
  const lastFrozenSeq = frozen?.at(-1)?.seq ?? 0
  const fresh = frozen ? entries.filter((entry) => entry.seq > lastFrozenSeq).length : 0

  useEffect(() => {
    if (frozen || !stick.current) return
    const element = list.current
    if (element) element.scrollTop = element.scrollHeight
  }, [entries, level, target, search, frozen])

  return (
    <section className="panel diagnostics-panel logs-panel">
      <div className="panel-head">
        <h2>运行日志</h2>
        <span className="hint">后端最近 2000 条 · 每秒刷新</span>
      </div>
      <div className="project-actions">
        <label>级别
          <select value={level} onChange={(event) => setLevel(event.target.value as typeof level)}>
            {LEVELS.map((value) => <option key={value} value={value}>{value}</option>)}
          </select>
        </label>
        <label>来源
          <select value={target} onChange={(event) => setTarget(event.target.value)}>
            <option value={ALL}>{ALL}</option>
            {sources.map((value) => <option key={value} value={value}>{value}</option>)}
          </select>
        </label>
        <label>搜索
          <input value={search} placeholder="关键字" onChange={(event) => setSearch(event.target.value)} />
        </label>
        <button type="button" aria-pressed={frozen !== null}
          onClick={() => setFrozen(frozen ? null : filtered)}>
          {frozen ? `恢复${fresh ? `（新增 ${fresh} 条）` : ''}` : '冻结视图'}
        </button>
        <button type="button" onClick={() => {
          setEntries([])
          setFrozen(null)
          setError('')
        }}>清空视图</button>
        <button type="button" disabled={shown.length === 0} onClick={() => save(shown)}>保存日志</button>
      </div>
      {error && <p role="alert">{error}</p>}
      <div className="log-list" ref={list} onScroll={(event) => {
        const element = event.currentTarget
        stick.current = element.scrollHeight - element.scrollTop - element.clientHeight < 40
      }}>
        {shown.length === 0 && <p className="hint">暂无日志。</p>}
        {shown.map((entry) => (
          <div className={`log-row log-${entry.level.toLowerCase()}`} key={entry.seq}>
            <span className="log-time">{clock(entry.timeMs)}</span>
            <span className="log-level">{entry.level}</span>
            <span className="log-target" title={entry.target}>{shortTarget(entry.target)}</span>
            <span className="log-message">{entry.message}</span>
          </div>
        ))}
      </div>
    </section>
  )
}
