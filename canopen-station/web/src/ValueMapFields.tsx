import { useRef, useState } from 'react'
import type { ValueMapping } from './station'

export function readValueMap(data: FormData): ValueMapping[] {
  const codes = data.getAll('mapValue').map(String)
  const labels = data.getAll('mapText').map((value) => String(value).trim())
  const colors = data.getAll('mapColor').map((value) => String(value).trim())
  const seen = new Set<number>()
  return codes.map((code, index) => {
    const value = Number(code)
    const text = labels[index]
    const color = colors[index]
    if (!code.trim() || !Number.isFinite(value) || !text) throw new Error('请为每行状态填写有效数值和显示文字')
    if (seen.has(value)) throw new Error(`状态码 ${value} 重复`)
    if (color && !CSS.supports('color', color)) throw new Error(`无效的颜色：${color}`)
    seen.add(value)
    // 生成的类型里 color 是必填 string（Rust 侧空串会省略，读出来就是 undefined），
    // 这里统一补成空串，界面上仍然当“未设置颜色”处理。
    return { value, text, color: color ?? '' }
  })
}

export function ValueMapFields({ mappings }: { mappings: ValueMapping[] }) {
  const [rows, setRows] = useState<(Omit<ValueMapping, 'value'> & { id: number; value?: number })[]>(
    () => mappings.map((entry, id) => ({ ...entry, id })),
  )
  const nextId = useRef(mappings.length)
  return (
    <div className="template-value-map">
      <div className="project-actions">
        <strong>状态码映射</strong>
        <button type="button" onClick={() => {
          const id = nextId.current++
          setRows([...rows, { id, value: undefined, text: '', color: '' }])
        }}>添加状态映射</button>
      </div>
      {rows.map((row) => (
        <div className="project-actions template-map-row" key={row.id}>
          <label>状态值 <input name="mapValue" type="number" step="any" required defaultValue={row.value} /></label>
          <label>显示文字 <input name="mapText" required defaultValue={row.text} /></label>
          <label>颜色 <input name="mapColor" defaultValue={row.color ?? ''} placeholder="如 #46A758，可留空" /></label>
          <button type="button" onClick={() => setRows(rows.filter((candidate) => candidate.id !== row.id))}>删除映射</button>
        </div>
      ))}
    </div>
  )
}
