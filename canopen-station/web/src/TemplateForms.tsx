import { useState, type FormEvent, type ReactNode } from 'react'
import type { Aggregate, FieldBinding, ValueMapping } from './station'
import { commandLabel, readCommand, TemplateCommandForm, type CommandDraft } from './TemplateCommandForm'
import { readValueMap, ValueMapFields } from './ValueMapFields'

interface Identified { id: string }

export interface SignalDraft extends Identified {
  name?: string
  key?: string
  unit?: string
  source?: string
  address?: FieldBinding
  dataType?: string | number
  scale?: number
  bias?: number
  decimals?: number
  recorded?: boolean
  visible?: boolean
  valueMap?: ValueMapping[]
}

export interface ChartDraft extends Identified {
  title?: string
  signalIds?: string[]
  autoY?: boolean
  yMin?: number
  yMax?: number
  visible?: boolean
}

export interface CardDraft extends Identified {
  title?: string
  signalId?: string
  aggregate?: Aggregate
  showUnit?: boolean
  useValueMap?: boolean
}

export interface Template {
  name?: string
  format?: number
  /** 设备库引用；目前通过原始 JSON 编辑，界面编辑留给后续。 */
  devices?: { node?: string | number; device?: string; note?: string }[]
  signals: SignalDraft[]
  charts: ChartDraft[]
  cards: CardDraft[]
  commands: CommandDraft[]
}

export const EMPTY_TEMPLATE: Template = {
  name: '',
  format: 1,
  devices: [],
  signals: [],
  charts: [],
  cards: [],
  commands: [],
}

export function parseTemplate(text: string): Template {
  const input: unknown = JSON.parse(text)
  if (!input || typeof input !== 'object' || Array.isArray(input)) throw new Error('工程 JSON 须为对象')
  const project = input as Record<string, unknown>
  for (const key of ['signals', 'charts', 'cards', 'commands']) {
    const items = project[key]
    if (items === undefined) continue
    if (!Array.isArray(items) || items.some((item) => !item || typeof item !== 'object' || Array.isArray(item))) {
      throw new Error(`工程的 ${key} 须为对象列表`)
    }
  }
  const template = { ...EMPTY_TEMPLATE, ...input } as Template
  return {
    ...template,
    signals: ensureIds(template.signals, 'signal'),
    charts: ensureIds(template.charts, 'chart').map((chart) => {
      if (chart.signalIds !== undefined && (!Array.isArray(chart.signalIds) || chart.signalIds.some((id) => typeof id !== 'string'))) {
        throw new Error('图表的 signalIds 须为信号 ID 列表')
      }
      return chart
    }),
    cards: ensureIds(template.cards, 'card'),
    commands: ensureIds(template.commands, 'command'),
  }
}

function ensureIds<T extends Identified>(items: T[], prefix: string): T[] {
  const used = new Set<string>()
  return items.map((item, index) => {
    const id = typeof item.id === 'string' && item.id.trim() ? item.id : `${prefix}-import-${index + 1}`
    if (used.has(id)) throw new Error(`重复的条目 ID：${id}`)
    used.add(id)
    return { ...item, id }
  })
}

const VALUE_TYPES = [
  [1, 'BOOLEAN', [1, 8]], [2, 'INTEGER8', [8]], [5, 'UNSIGNED8', [8]],
  [3, 'INTEGER16', [16]], [6, 'UNSIGNED16', [16]],
  [4, 'INTEGER32', [32]], [7, 'UNSIGNED32', [32]], [8, 'REAL32', [32]],
  [21, 'INTEGER64', [64]], [27, 'UNSIGNED64', [64]], [17, 'REAL64', [64]],
] as const

const AGGREGATES = [
  ['latest', '当前值'], ['average', '平均值'], ['min', '最小值'],
  ['max', '最大值'], ['delta', '峰峰值'],
] as const

const text = (data: FormData, key: string) => String(data.get(key) ?? '').trim()
const number = (data: FormData, key: string) => Number(text(data, key))
const checked = (data: FormData, key: string) => data.has(key)
const showHex = (value: number, digits = 2) => `0x${value.toString(16).toUpperCase().padStart(digits, '0')}`
const label = (signal: SignalDraft) => signal.name || signal.id

const freshId = (prefix: string, items: Identified[]) => {
  let suffix = 1
  while (items.some((item) => item.id === `${prefix}-${suffix}`)) suffix += 1
  return `${prefix}-${suffix}`
}

function upsert<T extends Identified>(items: T[], item: T) {
  return items.some((old) => old.id === item.id) ? items.map((old) => old.id === item.id ? item : old) : [...items, item]
}

export type Selection = { kind: 'signal' | 'chart' | 'card' | 'command'; id?: string; field?: FieldBinding }

export function TemplateForms({ project, selection, onSelect, onChange, busy }: {
  project: Template
  selection: Selection | null
  onSelect: (selection: Selection | null) => void
  onChange: (project: Template) => void
  busy: boolean
}) {
  const [error, setError] = useState('')
  const signal = project.signals.find((item) => item.id === selection?.id)
  const chart = project.charts.find((item) => item.id === selection?.id)
  const card = project.cards.find((item) => item.id === selection?.id)
  const command = project.commands.find((item) => item.id === selection?.id)
  const recorded = project.signals.filter((item) => item.recorded !== false)
  function select(value: Selection | null) {
    setError('')
    onSelect(value)
  }
  function save(next: Template) {
    onChange(next)
    select(null)
  }
  function remove(kind: Selection['kind'], id: string) {
    if (kind === 'signal') {
      save({
        ...project,
        signals: project.signals.filter((item) => item.id !== id),
        charts: project.charts.map((item) => ({ ...item, signalIds: item.signalIds?.filter((bound) => bound !== id) })),
        cards: project.cards.filter((item) => item.signalId !== id),
      })
    } else if (kind === 'chart') {
      save({ ...project, charts: project.charts.filter((item) => item.id !== id) })
    } else if (kind === 'card') {
      save({ ...project, cards: project.cards.filter((item) => item.id !== id) })
    } else {
      save({ ...project, commands: project.commands.filter((item) => item.id !== id) })
    }
  }
  function renderItems<T extends Identified>(kind: Selection['kind'], items: T[], describe: (item: T) => ReactNode) {
    return <ul className="template-items">{items.map((item) => (
      <li key={item.id}>
        <span>{describe(item)}</span>
        <button type="button" onClick={() => select({ kind, id: item.id })}>编辑</button>
        <button type="button" onClick={() => {
          const message = kind === 'signal' ? '删除信号及其图表绑定和关联状态卡？' : '删除此项？'
          if (window.confirm(message)) remove(kind, item.id)
        }}>删除</button>
      </li>
    ))}</ul>
  }
  function submit(event: FormEvent<HTMLFormElement>, update: (data: FormData) => void) {
    event.preventDefault()
    setError('')
    try {
      update(new FormData(event.currentTarget))
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  return (
    <fieldset className="template-forms" disabled={busy}>
      <label>工程名 <input value={project.name ?? ''} onChange={(event) => onChange({ ...project, name: event.target.value })} /></label>
      <div className="template-sections">
        <section>
          <h3>信号</h3>
          <button type="button" onClick={() => select({ kind: 'signal' })}>新建信号</button>
          {renderItems('signal', project.signals, (item) => (
            <>{label(item)}{item.address?.index && <> · <code>{item.address.index}:{showHex(item.address.subindex ?? 0).slice(2)}</code></>}</>
          ))}
        </section>
        <section>
          <h3>图表</h3>
          <button type="button" disabled={!recorded.length} onClick={() => select({ kind: 'chart' })}>新建图表</button>
          {renderItems('chart', project.charts, (item) => item.title || item.id)}
        </section>
        <section>
          <h3>状态卡</h3>
          <button type="button" disabled={!recorded.length} onClick={() => select({ kind: 'card' })}>新建状态卡</button>
          {renderItems('card', project.cards, (item) => item.title || project.signals.find((candidate) => candidate.id === item.signalId)?.name || item.id)}
        </section>
        <section>
          <h3>快捷指令</h3>
          <button type="button" onClick={() => select({ kind: 'command' })}>新建快捷指令</button>
          {renderItems('command', project.commands, (item) => `${item.label || item.id} · ${commandLabel(item)}`)}
        </section>
      </div>
      {selection?.kind === 'signal' && (
        <SignalForm key={selection.id ?? JSON.stringify(selection.field ?? null)} signal={signal} field={selection.field}
          onCancel={() => select(null)} onSubmit={(event) => submit(event, (data) => {
            const name = text(data, 'name')
            if (!name) throw new Error('请填写信号名称')
            const id = signal?.id ?? freshId('signal', project.signals)
            const common = { ...signal, id, name, unit: text(data, 'unit'), key: text(data, 'key'),
              scale: number(data, 'scale'), bias: number(data, 'bias'), decimals: number(data, 'decimals'),
              valueMap: readValueMap(data) }
            if (signal && signal.source !== 'canopenTpdo') {
              save({ ...project, signals: upsert(project.signals, common) })
              return
            }
            const bits = number(data, 'bits')
            const offset = number(data, 'offset')
            const type = number(data, 'dataType')
            const rawIndex = text(data, 'index')
            const indexText = rawIndex.startsWith('0x') || rawIndex.startsWith('0X') ? rawIndex : `0x${rawIndex}`
            if (!/^0x[\da-f]{1,4}$/i.test(indexText)) throw new Error('Index 请使用十六进制，例如 0x2000')
            if (offset + bits > 64) throw new Error('位偏移与位宽超出经典 CAN 的 64 位载荷')
            if (!VALUE_TYPES.some(([code, , widths]) => code === type && (widths as readonly number[]).includes(bits))) {
              throw new Error('请选择与位宽匹配的 CANopen 类型')
            }
            const address = { ...signal?.address, node: number(data, 'node'), pdo: number(data, 'pdo') - 1,
              index: showHex(Number(indexText), 4), subindex: number(data, 'subindex'), offset, bits }
            save({ ...project, signals: upsert(project.signals, { ...common, source: 'canopenTpdo',
              address, dataType: showHex(type, 4) }) })
          })} />
      )}
      {selection?.kind === 'chart' && (
        <form className="template-form" key={selection.id ?? 'new-chart'} onSubmit={(event) => submit(event, (data) => {
          const signalIds = data.getAll('signals').map(String)
          const autoY = checked(data, 'autoY')
          const yMin = number(data, 'yMin'), yMax = number(data, 'yMax')
          if (!signalIds.length) throw new Error('图表至少绑定一路信号')
          if (!autoY && yMin >= yMax) throw new Error('Y 轴上限必须大于下限')
          const ordered = [...chart?.signalIds ?? []].filter((id) => signalIds.includes(id))
          for (const id of signalIds) if (!ordered.includes(id)) ordered.push(id)
          save({ ...project, charts: upsert(project.charts, { ...chart, id: chart?.id ?? freshId('chart', project.charts),
            title: text(data, 'title'), signalIds: ordered, autoY, yMin, yMax, visible: checked(data, 'visible') }) })
        })}>
          <h3>{chart ? '编辑图表' : '新建图表'}</h3>
          <label>图表标题 <input name="title" defaultValue={chart?.title ?? ''} /></label>
          <div className="template-options" role="group" aria-label="绑定信号">
            {recorded.map((item) => <label key={item.id}><input type="checkbox" name="signals" value={item.id} defaultChecked={chart?.signalIds?.includes(item.id) ?? recorded.length === 1} /> {label(item)}</label>)}
          </div>
          <label><input type="checkbox" name="autoY" defaultChecked={chart?.autoY !== false} /> 自动 Y 轴</label>
          <label>Y 轴下限 <input name="yMin" type="number" step="any" required defaultValue={chart?.yMin ?? 0} /></label>
          <label>Y 轴上限 <input name="yMax" type="number" step="any" required defaultValue={chart?.yMax ?? 1} /></label>
          <label><input type="checkbox" name="visible" defaultChecked={chart?.visible !== false} /> 显示图表</label>
          <FormActions onCancel={() => select(null)} />
        </form>
      )}
      {selection?.kind === 'card' && (
        <form className="template-form" key={selection.id ?? 'new-card'} onSubmit={(event) => submit(event, (data) => {
          const signalId = text(data, 'signal')
          if (!recorded.some((item) => item.id === signalId)) throw new Error('请选择绑定信号')
          save({ ...project, cards: upsert(project.cards, { ...card, id: card?.id ?? freshId('card', project.cards),
            title: text(data, 'title'), signalId, aggregate: text(data, 'aggregate') as Aggregate,
            showUnit: checked(data, 'showUnit'), useValueMap: checked(data, 'useValueMap') }) })
        })}>
          <h3>{card ? '编辑状态卡' : '新建状态卡'}</h3>
          <label>状态卡标题 <input name="title" defaultValue={card?.title ?? ''} placeholder="默认显示信号名称" /></label>
          <label>绑定信号 <select name="signal" defaultValue={card?.signalId ?? recorded[0]?.id} required>
            {recorded.map((item) => <option key={item.id} value={item.id}>{label(item)}</option>)}
          </select></label>
          <label>统计 <select name="aggregate" defaultValue={card?.aggregate ?? 'latest'}>
            {AGGREGATES.map(([value, name]) => <option value={value} key={value}>{name}</option>)}
          </select></label>
          <label><input type="checkbox" name="showUnit" defaultChecked={card?.showUnit !== false} /> 显示单位</label>
          <label><input type="checkbox" name="useValueMap" defaultChecked={card?.useValueMap !== false} /> 使用状态码映射</label>
          <FormActions onCancel={() => select(null)} />
        </form>
      )}
      {selection?.kind === 'command' && (
        <TemplateCommandForm key={selection.id ?? 'new-command'} command={command} onCancel={() => select(null)}
          onSubmit={(event) => submit(event, (data) => {
            const id = command?.id ?? freshId('command', project.commands)
            save({ ...project, commands: upsert(project.commands, readCommand(data, id, command)) })
          })} />
      )}
      {error && <p role="alert">{error}</p>}
    </fieldset>
  )
}

function FormActions({ onCancel }: { onCancel: () => void }) {
  return <div className="project-actions"><button type="submit">存入草稿</button><button type="button" onClick={onCancel}>取消</button></div>
}

function SignalForm({ signal, field, onSubmit, onCancel }: {
  signal?: SignalDraft
  field?: FieldBinding
  onSubmit: (event: FormEvent<HTMLFormElement>) => void
  onCancel: () => void
}) {
  const address = field ?? signal?.address
  const [bits, setBits] = useState(address?.bits ?? 32)
  const tpdo = !signal || signal.source === 'canopenTpdo'
  return (
    <form className="template-form" onSubmit={onSubmit}>
      <h3>{signal ? '编辑信号' : '新建 TPDO 信号'}</h3>
      <label>信号名称 <input name="name" defaultValue={signal?.name ?? ''} required /></label>
      <label>单位 <input name="unit" defaultValue={signal?.unit ?? ''} /></label>
      <label>归档列名 <input name="key" defaultValue={signal?.key ?? ''} placeholder="默认使用信号 ID" /></label>
      {tpdo && <>
        <label>节点 ID（十进制） <input name="node" type="number" min="1" max="127" required defaultValue={address?.node ?? 16} /></label>
        <label>TPDO <select name="pdo" defaultValue={(address?.pdo ?? 0) + 1}>{[1, 2, 3, 4].map((value) => <option key={value}>{value}</option>)}</select></label>
        <label>Index <input name="index" defaultValue={address?.index == null ? '0x2000' : showHex(Number(address.index), 4)} required /></label>
        <label>Subindex <input name="subindex" type="number" min="0" max="255" required defaultValue={address?.subindex ?? 0} /></label>
        <label>位偏移 <input name="offset" type="number" min="0" max="63" required defaultValue={address?.offset ?? 0} /></label>
        <label>位宽 <select name="bits" value={bits} onChange={(event) => setBits(Number(event.target.value))}>
          {[...new Set([1, 8, 16, 32, 64, bits])].sort((a, b) => a - b).map((value) => <option key={value}>{value}</option>)}
        </select></label>
        <label>数据类型 <select name="dataType" key={bits} required defaultValue={bits === (address?.bits ?? 32) ? Number(signal?.dataType) || '' : ''}>
          <option value="">请选择类型</option>
          {VALUE_TYPES.filter(([, , widths]) => (widths as readonly number[]).includes(bits)).map(([code, name]) => <option key={code} value={code}>{name}</option>)}
        </select></label>
      </>}
      <label>倍率 <input name="scale" type="number" step="any" required defaultValue={signal?.scale ?? 1} /></label>
      <label>偏置 <input name="bias" type="number" step="any" required defaultValue={signal?.bias ?? 0} /></label>
      <label>小数位 <input name="decimals" type="number" min="0" max="20" required defaultValue={signal?.decimals ?? 2} /></label>
      <ValueMapFields mappings={Array.isArray(signal?.valueMap) ? signal.valueMap : []} />
      <FormActions onCancel={onCancel} />
    </form>
  )
}
