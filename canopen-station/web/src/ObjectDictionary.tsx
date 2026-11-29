import { useState } from 'react'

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

export function ObjectDictionary({ entries, device, busy, importEnabled, error, notice, onUpdate, onUnbind, onPick }: {
  entries: ObjectEntry[]
  device: DictionaryDevice | null
  busy: boolean
  importEnabled: boolean
  error?: string
  notice?: string
  onUpdate: (file: File) => void
  onUnbind: () => void
  onPick: (entry: ObjectEntry) => void
}) {
  const [filter, setFilter] = useState('')
  const [limit, setLimit] = useState(100)
  const query = filter.trim().toLowerCase()
  const rows = entries.filter((entry) => {
    const address = `${hex(entry.index, 4)}:${hex(entry.subindex, 2)}`.toLowerCase()
    return address.includes(query.replace(/^0x/, '')) || entry.name.toLowerCase().includes(query)
  })

  return (
    <section className="panel">
      <div className="panel-head"><h2>对象字典</h2></div>
      <div className="project-actions">
        <label>更新 EDS <input type="file" accept=".eds" disabled={!importEnabled || busy}
          onChange={(event) => {
            const file = event.currentTarget.files?.[0]
            event.currentTarget.value = ''
            if (file) onUpdate(file)
          }} /></label>
        <label>搜索对象 <input type="search" value={filter} placeholder="索引或名称"
          onChange={(event) => { setFilter(event.target.value); setLimit(100) }} /></label>
        {device && <button type="button" disabled={busy} onClick={onUnbind}>解除绑定</button>}
      </div>
      {error && <p role="alert">{error}</p>}
      <p className="hint">
        {device
          ? `${device.name} · ${device.eds ?? '尚未设置 EDS'}`
          : '当前节点未绑定设备；更新 EDS 会新建设备档案并绑定'}
      </p>
      {notice && <p className="hint">{notice}</p>}
      {rows.length > 0 ? (
        <table>
          <thead><tr><th>地址</th><th>名称</th><th>类型码</th><th>访问</th><th>操作</th></tr></thead>
          <tbody>{rows.slice(0, limit).map((entry) => <tr key={key(entry.index, entry.subindex)}>
            <td><code>0x{hex(entry.index, 4)}:{hex(entry.subindex, 2)}</code></td>
            <td>{entry.name}</td><td>{entry.dataType == null ? '—' : `0x${hex(entry.dataType, 4)}`}</td>
            <td>{entry.access || '—'}</td>
            <td><button type="button" disabled={busy} onClick={() => onPick(entry)}>选用对象</button></td>
          </tr>)}</tbody>
        </table>
      ) : <p>没有匹配的对象。</p>}
      {limit < rows.length && <button type="button" onClick={() => setLimit(limit + 100)}>显示更多对象</button>}
    </section>
  )
}
