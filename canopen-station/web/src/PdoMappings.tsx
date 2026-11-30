import { useEffect, useMemo, useState } from 'react'
import type { ObjectEntry } from './ObjectDictionary'
import { PDO_TYPES } from './pdoTypes'
import type { FieldBinding, Project } from './station'

export interface PdoMapping {
  rawCobId: number
  fields: { index: number; subindex: number; offset: number; bits: number }[]
  watch?: { cobId: number; afterFrames: number }
}

export interface MappingView extends PdoMapping {
  node: number
  pdo: number
  direction: 'tpdo' | 'rpdo'
  generation?: number
}

interface WatchMapping {
  cobId: number
  afterFrames: number
  fields: { offset: number; bits: number; dataType?: number }[]
}

interface Observation {
  frames: number
  timeMs: number
  stale: boolean
  payload: number[]
  matchesLength: boolean
  fields: { raw: string; value: string | null }[]
}

const hex = (value: number, width = 2) => value.toString(16).toUpperCase().padStart(width, '0')
const address = (field: PdoMapping['fields'][number]) => `0x${hex(field.index, 4)}:${hex(field.subindex)}`
const fieldKey = (mapping: MappingView, field: PdoMapping['fields'][number]) => `${mapping.pdo}:${field.offset}:${address(field)}`

export function PdoMappings({ mappings, revision, entries, project, onBind }: {
  mappings: MappingView[]
  revision: number | undefined
  entries: ObjectEntry[]
  project: Project | null | undefined
  onBind: (field: FieldBinding) => void
}) {
  const [overrides, setOverrides] = useState<Record<string, string>>({})
  const [live, setLive] = useState<{ body: string; observations?: (Observation | null)[]; error?: string } | null>(null)
  const { cards, body } = useMemo(() => {
    const watches: WatchMapping[] = []
    const cards = mappings.map((mapping) => {
      const fields = mapping.fields.map((field) => {
        const key = fieldKey(mapping, field)
        const entry = entries.find((item) => item.index === field.index && item.subindex === field.subindex)
        const edsType = entry?.dataType != null && PDO_TYPES[entry.dataType]?.widths.includes(field.bits)
          ? entry.dataType : undefined
        const override = overrides[key] ?? 'auto'
        const dataType = override === 'auto' ? edsType : override === 'raw' ? undefined : Number(override)
        return { ...field, key, name: entry?.name, edsType, override, dataType }
      })
      let watchIndex: number | undefined
      if (mapping.watch) {
        watchIndex = watches.length
        watches.push({ ...mapping.watch, fields: fields.map(({ offset, bits, dataType }) => ({ offset, bits, dataType })) })
      }
      return { mapping, fields, watchIndex }
    })
    return { cards, body: revision === undefined || !watches.length ? '' : JSON.stringify({ revision, mappings: watches }) }
  }, [mappings, revision, entries, overrides])

  useEffect(() => {
    if (!body) return
    const controller = new AbortController()
    let timer: number | undefined
    async function poll() {
      try {
        const response = await fetch('/api/canopen/tpdo/live', {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body, signal: controller.signal,
        })
        if (!response.ok) throw new Error((await response.text()) || `HTTP ${response.status}`)
        const observations = await response.json() as (Observation | null)[]
        if (!controller.signal.aborted) setLive({ body, observations })
      } catch (cause) {
        if (!controller.signal.aborted) setLive({ body, error: cause instanceof Error ? cause.message : String(cause) })
      } finally {
        if (!controller.signal.aborted) timer = window.setTimeout(poll, 300)
      }
    }
    void poll()
    return () => { controller.abort(); window.clearTimeout(timer) }
  }, [body])

  const current = live?.body === body ? live : null
  return (
    <div className="diagnostics-mappings">
      {current?.error && <p role="alert">{current.error}</p>}
      {cards.map(({ mapping, fields, watchIndex }) => {
        const isTpdo = mapping.direction === 'tpdo'
        const disabled = (mapping.rawCobId & 0x80000000) !== 0
        const extended = (mapping.rawCobId & 0x20000000) !== 0
        const frameId = mapping.rawCobId & (extended ? 0x1fffffff : 0x7ff)
        const standard = !extended && (mapping.rawCobId & 0x1ffff800) === 0
        const expectedId = mapping.pdo >= 1 && mapping.pdo <= 4 ? 0x180 + 0x100 * (mapping.pdo - 1) + mapping.node : null
        const canBind = isTpdo && !disabled && standard && frameId === expectedId
        const bound = isTpdo ? project?.signals.filter((signal) =>
          signal.source === 'canopenTpdo' && signal.address?.node === mapping.node && signal.address?.pdo === mapping.pdo - 1
        ) ?? [] : []
        const differentFields = bound.filter((signal) => !fields.some((field) =>
            field.index === Number(signal.address?.index) && field.subindex === signal.address?.subindex &&
            field.offset === signal.address?.offset && field.bits === signal.address?.bits
        ))
        const watchUnavailable = disabled ? '设备已禁用此 TPDO（bit 31 已置位）。'
          : extended ? '此 TPDO 使用 29 位扩展帧，当前监视支持 11 位标准帧。'
          : !standard ? '设备返回的标准帧 COB-ID 参数无效。'
          : '后端未返回实时监视信息，请确认后端版本后重新读取映射。'
        const frame = watchIndex === undefined ? null : current?.observations?.[watchIndex]
        return (
          <div className="diagnostics-mapping" key={`${mapping.direction}-${mapping.pdo}`}>
            <p>节点 0x{hex(mapping.node)} · {mapping.direction.toUpperCase()}{mapping.pdo} · COB-ID 对象{' '}
              <code>0x{hex(mapping.rawCobId, 8)}</code> · 帧 ID <code>0x{hex(frameId, extended ? 8 : 3)}</code></p>
            {isTpdo && (watchIndex === undefined
              ? <p className="hint">{watchUnavailable}</p>
              : frame
                ? <p>收到 {frame.frames.toLocaleString()} 帧 · {new Date(frame.timeMs).toLocaleTimeString()}
                    {frame.stale ? ' · 上次数据已过期' : ''} · <code>{frame.payload.map((value) => hex(value)).join(' ') || '空帧'}</code>
                    {!frame.matchesLength && ' · 长度与映射不符'}</p>
                : !current?.error && <p className="hint">等待收到读取映射后的第一帧 TPDO…</p>)}
            {isTpdo && !disabled && standard && !canBind && <p className="hint">{expectedId === null
              ? '模板采集支持 TPDO1–4 的预定义帧 ID。'
              : <>模板采集此 TPDO 使用预定义帧 ID <code>0x{hex(expectedId, 3)}</code>，与设备不同。</>}</p>}
            {bound.length > 0 && <p>{differentFields.length === 0 ? '当前模板字段与设备映射一致'
              : `设备映射中找不到以下模板信号的对象地址及位段组合 · ${differentFields.map((signal) => signal.name || signal.id).join('、')}`}</p>}
            <div className="diagnostics-mapping-table" role="region" aria-label={`${mapping.direction.toUpperCase()}${mapping.pdo} 映射字段`} tabIndex={0}>
              <table>
                <thead><tr><th>对象</th><th>位偏移</th><th>位宽</th>
                  {watchIndex !== undefined && <><th>解析类型</th><th>原始值</th><th>解析值</th></>}
                  {isTpdo && <th>模板</th>}</tr></thead>
                <tbody>{fields.map((field, index) => <tr key={field.key}>
                  <td><code>{address(field)}</code>{field.name && ` ${field.name}`}</td><td>{field.offset}</td><td>{field.bits}</td>
                  {watchIndex !== undefined && <>
                    <td><select aria-label={`${address(field)} 解析类型`} value={field.override}
                      onChange={(event) => setOverrides({ ...overrides, [field.key]: event.currentTarget.value })}>
                      <option value="auto">自动{field.edsType == null ? '' : ` · ${PDO_TYPES[field.edsType].name}`}</option>
                      <option value="raw">原始值</option>
                      {Object.entries(PDO_TYPES).filter(([, type]) => type.widths.includes(field.bits))
                        .map(([value, type]) => <option key={value} value={value}>{type.name}</option>)}
                    </select></td>
                    <td><code>{frame?.fields[index]?.raw ?? '—'}</code></td><td>{frame?.fields[index]?.value ?? '—'}</td>
                  </>}
                  {isTpdo && <td><button type="button" disabled={!canBind} onClick={() => onBind({
                    node: mapping.node, pdo: mapping.pdo - 1, index: `0x${hex(field.index, 4)}`,
                    subindex: field.subindex, offset: field.offset, bits: field.bits,
                  })}>添加为信号</button></td>}
                </tr>)}</tbody>
              </table>
            </div>
          </div>
        )
      })}
    </div>
  )
}
