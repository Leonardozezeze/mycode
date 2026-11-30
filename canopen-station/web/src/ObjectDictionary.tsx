import { useRef, useState } from 'react'
import { ActionButton } from './Controls'

export interface ObjectEntry {
  index: number
  subindex: number
  name: string
  dataType?: number | null
  access: string
}

export interface DictionaryDevice {
  id: string
  name: string
  eds?: string | null
}

const ACCESS_LABELS: Record<string, string> = {
  ro: '只读', const: '只读', wo: '只写', rw: '读写',
}

export function accessLabel(access: string) {
  return ACCESS_LABELS[access] ?? (access || '访问属性未描述')
}

const common = [
  [0x1000, 0, '设备类型', 7, 'const'],
  [0x1001, 0, '错误寄存器', 5, 'ro'],
  [0x1003, 0, '错误历史条目数', 5, 'rw'],
  [0x1005, 0, 'SYNC COB-ID', 7, 'rw'],
  [0x1006, 0, 'SYNC 周期', 7, 'rw'],
  [0x1007, 0, '同步窗口', 7, 'rw'],
  [0x1008, 0, '设备名称', 9, 'const'],
  [0x1012, 0, 'TIME COB-ID', 7, 'rw'],
  [0x1014, 0, 'EMCY COB-ID', 7, 'rw'],
  [0x1015, 0, 'EMCY 禁止时间', 6, 'rw'],
  [0x1016, 0, '心跳消费者条目数', 5, 'ro'],
  [0x1017, 0, '生产者心跳时间', 6, 'rw'],
  [0x1018, 0, '身份对象条目数', 5, 'ro'],
  [0x1018, 1, '厂商 ID', 7, 'ro'],
  [0x1018, 2, '产品代码', 7, 'ro'],
  [0x1018, 3, '修订号', 7, 'ro'],
  [0x1018, 4, '序列号', 7, 'ro'],
] as const

const standard: ObjectEntry[] = common.map(([index, subindex, name, dataType, access]) =>
  ({ index, subindex, name, dataType, access }))

const key = (index: number, subindex: number) => index * 256 + subindex
const hex = (value: number, width: number) => value.toString(16).toUpperCase().padStart(width, '0')

/** 标准对象打底，EDS 条目覆盖同地址项。 */
export function mergeDictionary(eds: ObjectEntry[] | undefined) {
  if (!eds || eds.length === 0) return standard
  const entries = new Map(standard.map((entry) => [key(entry.index, entry.subindex), entry]))
  for (const entry of eds) entries.set(key(entry.index, entry.subindex), entry)
  return [...entries.values()].sort((a, b) => key(a.index, a.subindex) - key(b.index, b.subindex))
}

export function ObjectDictionary({ entries, device, busy, importEnabled, error, notice, selected, onUpdate, onUnbind, onPick }: {
  entries: ObjectEntry[]
  device: DictionaryDevice | null
  busy: boolean
  importEnabled: boolean
  error?: string
  notice?: string
  selected?: Pick<ObjectEntry, 'index' | 'subindex'>
  onUpdate: (file: File) => void
  onUnbind: () => void
  onPick: (entry: ObjectEntry) => void
}) {
  const [filter, setFilter] = useState('')
  const [limit, setLimit] = useState(100)
  const edsInput = useRef<HTMLInputElement>(null)
  const query = filter.trim().toLowerCase()
  const rows = entries.filter((entry) => {
    const address = `${hex(entry.index, 4)}:${hex(entry.subindex, 2)}`.toLowerCase()
    return address.includes(query.replace(/^0x/, '')) || entry.name.toLowerCase().includes(query)
  })

  return (
    <section className="object-dictionary" aria-labelledby="object-dictionary-heading">
      <header className="dictionary-header">
        <div>
          <h3 id="object-dictionary-heading">对象字典</h3>
          <p className="hint">
            {device ? `${device.name} · ${device.eds ?? '尚未设置 EDS'}` : '标准对象 · 当前节点未绑定设备'}
          </p>
        </div>
        <div className="dictionary-actions">
          <ActionButton icon="upload" disabled={!importEnabled || busy} onClick={() => edsInput.current?.click()}>更新 EDS</ActionButton>
          {device && <ActionButton disabled={busy} onClick={onUnbind}>解除绑定</ActionButton>}
        </div>
      </header>
      <input ref={edsInput} type="file" accept=".eds" disabled={!importEnabled || busy} hidden
        onChange={(event) => {
          const file = event.currentTarget.files?.[0]
          event.currentTarget.value = ''
          if (file) onUpdate(file)
        }} />
      {error && <p role="alert">{error}</p>}
      {notice && <p className="hint">{notice}</p>}
      <input className="dictionary-search" type="search" aria-label="搜索对象" value={filter} placeholder="按索引或名称搜索"
        onChange={(event) => { setFilter(event.target.value); setLimit(100) }} />
      {rows.length > 0 ? (
        <div className="object-dictionary-table" role="region" aria-label="字典对象列表" tabIndex={0}>
          <table>
            <thead><tr><th>地址</th><th>对象</th><th>访问</th><th>操作</th></tr></thead>
            <tbody>{rows.slice(0, limit).map((entry) => {
              const active = selected?.index === entry.index && selected.subindex === entry.subindex
              return (
                <tr key={key(entry.index, entry.subindex)} className={active ? 'selected' : undefined}>
                  <td><code>0x{hex(entry.index, 4)}:{hex(entry.subindex, 2)}</code></td>
                  <td className="object-name">{entry.name}{entry.dataType != null && (
                    <small className="hint">类型 0x{hex(entry.dataType, 4)}</small>
                  )}</td>
                  <td><span className="object-access">{entry.access ? accessLabel(entry.access) : '—'}</span></td>
                  <td><ActionButton aria-label={`选用对象 ${entry.name}`} aria-pressed={active}
                    disabled={busy} onClick={() => onPick(entry)}>{active ? '已选' : '选用'}</ActionButton></td>
                </tr>
              )
            })}</tbody>
          </table>
        </div>
      ) : <p>没有匹配的对象。</p>}
      {limit < rows.length && <button type="button" onClick={() => setLimit(limit + 100)}>显示更多对象</button>}
    </section>
  )
}
