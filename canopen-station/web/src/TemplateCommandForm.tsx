import { useState, type FormEvent } from 'react'
import { ActionButton, Checkbox } from './Controls'
import type { ProjectCommand } from './station'
import { NMT_MODES } from './nmt'

type Kind = ProjectCommand['kind']
export type CommandDraft = Partial<ProjectCommand> & { id: string }

const KINDS = {
  sdoRead: 'SDO 读取',
  sdoWrite: 'SDO 写入',
  nmt: '单节点 NMT',
  rpdoSend: '发送 RPDO',
  syncOnce: '单次 SYNC',
  syncStart: '启动周期 SYNC',
  syncStop: '停止周期 SYNC',
  uartText: 'UART 文本',
  uartHex: 'UART 十六进制',
  sequence: '组合指令（按顺序执行）',
} satisfies Record<Kind, string>

const formText = (data: FormData, key: string) => String(data.get(key) ?? '').trim()
const hex = (value: number, width: number) => `0x${value.toString(16).toUpperCase().padStart(width, '0')}`
const isSdo = (kind: Kind) => kind === 'sdoRead' || kind === 'sdoWrite'
const isSync = (kind: Kind) => kind === 'syncOnce' || kind === 'syncStart' || kind === 'syncStop'
const isUart = (kind: Kind) => kind === 'uartText' || kind === 'uartHex'
const isSequence = (kind: Kind) => kind === 'sequence'
const hasNodeTarget = (kind: Kind) => !isSync(kind) && !isUart(kind) && !isSequence(kind)

function integer(text: string, min: number, max: number, label: string) {
  if (!/^(?:\d+|0x[\da-f]+)$/i.test(text)) throw new Error(`${label}请输入整数`)
  const value = Number(text)
  if (!Number.isInteger(value) || value < min || value > max) throw new Error(`${label}需在 ${min}–${max} 之间`)
  return value
}

export function commandLabel(command: CommandDraft) {
  return KINDS[command.kind ?? 'sdoRead']
}

export function readCommand(
  data: FormData,
  id: string,
  previous?: CommandDraft,
  availableCommands: CommandDraft[] = [],
): CommandDraft {
  const kind = formText(data, 'kind') as Kind
  const label = formText(data, 'label')
  if (!label) throw new Error('请填写指令名称')
  if (!Object.hasOwn(KINDS, kind)) throw new Error('请选择指令类型')
  const command: CommandDraft = {
    ...previous, id, label, kind,
    requireConfirm: kind !== 'sdoRead' || data.has('requireConfirm'),
    confirmText: formText(data, 'confirmText'),
    promptForNode: hasNodeTarget(kind) && data.has('promptForNode'),
    promptForValue: kind === 'sdoWrite' && data.has('promptForValue'),
  }
  if (hasNodeTarget(kind)) {
    command.node = command.promptForNode
      ? hex(0, 2)
      : hex(integer(formText(data, 'commandNode'), 1, 127, '节点 ID'), 2)
  }
  if (isSdo(kind)) {
    const index = formText(data, 'commandIndex')
    if (!/^(?:0x)?[\da-f]{1,4}$/i.test(index)) throw new Error('Index 请输入十六进制，例如 0x1000')
    command.index = hex(Number.parseInt(index.replace(/^0x/i, ''), 16), 4)
    command.subindex = integer(formText(data, 'commandSubindex'), 0, 255, 'Subindex')
  }
  if (kind === 'sdoWrite') {
    command.valueText = command.promptForValue ? '' : formText(data, 'valueText')
    if (!command.promptForValue && !command.valueText) throw new Error('请填写 SDO 写入值')
  }
  if (kind === 'nmt') {
    command.nmtCommand = Number(formText(data, 'nmtCommand'))
    if (!NMT_MODES.some(([code]) => code === command.nmtCommand)) throw new Error('请选择 NMT 操作')
  }
  if (kind === 'rpdoSend') {
    command.pdoNumber = integer(formText(data, 'pdoNumber'), 1, 4, 'RPDO 编号') - 1
    const values = formText(data, 'fieldValues').split(/[\n,，]+/).map((value) => value.trim()).filter(Boolean)
    if (!values.length || values.length > 64 || values.some((value) =>
      !/^(?:\d+|0x[\da-f]+)$/i.test(value) || BigInt(value) > 0xFFFF_FFFF_FFFF_FFFFn
    )) throw new Error('RPDO 字段需为 1–64 个非负整数，使用逗号或换行分隔')
    command.fieldValues = values
  }
  if (kind === 'syncStart') {
    command.syncPeriodMs = integer(formText(data, 'syncPeriodMs'), 1, 0xFFFF_FFFF, 'SYNC 周期')
    const overflow = integer(formText(data, 'syncOverflow'), 0, 240, '计数上限')
    if (overflow === 1) throw new Error('计数上限需为 0 或 2–240')
    command.syncOverflow = overflow
  }
  if (isUart(kind)) {
    const payload = formText(data, 'payload')
    if (!payload) throw new Error(kind === 'uartHex' ? '请填写 HEX 数据' : '请填写 UART 文本')
    if (kind === 'uartHex') {
      const compact = payload.replace(/[\s,]/g, '')
      if (!/^[\da-f]+$/i.test(compact)) throw new Error('HEX 数据只能包含十六进制字符、空格或逗号')
      if (compact.length % 2 !== 0) throw new Error('HEX 数据需为偶数个十六进制字符，例如 AA 55 01')
    }
    command.payload = payload
    command.appendNewline = kind === 'uartText' && data.has('appendNewline')
  }
  command.steps = isSequence(kind) ? data.getAll('sequenceStep').map(String) : []
  const updatedCommands = [...availableCommands.filter((item) => item.id !== id), command]
  validateSequences(updatedCommands)
  return command
}

function validateSequences(commands: CommandDraft[]) {
  for (const sequence of commands.filter((item) => item.kind === 'sequence')) {
    const steps = sequence.steps ?? []
    if (steps.length < 2 || steps.length > 32) throw new Error('组合指令需要 2–32 个步骤')
    if (new Set(steps).size !== steps.length) throw new Error('组合指令不能重复添加同一条指令')
    for (const stepId of steps) {
      const matches = commands.filter((item) => item.id === stepId)
      if (matches.length !== 1) throw new Error(`组合指令引用的指令不存在或 ID 重复：${stepId}`)
      const step = matches[0]
      if (step.kind === 'sequence' || step.kind?.startsWith('uart') || step.promptForNode || step.promptForValue) {
        throw new Error('组合指令只能包含单条 CAN 指令')
      }
    }
  }
}

export function TemplateCommandForm({ command, commands, onSubmit, onCancel }: {
  command?: CommandDraft
  commands: CommandDraft[]
  onSubmit: (event: FormEvent<HTMLFormElement>) => void
  onCancel: () => void
}) {
  const [kind, setKind] = useState<Kind>(command?.kind ?? 'sdoRead')
  const [promptForNode, setPromptForNode] = useState(command?.promptForNode ?? false)
  const [promptForValue, setPromptForValue] = useState(command?.promptForValue ?? false)
  const [steps, setSteps] = useState(command?.steps ?? [])
  const [stepToAdd, setStepToAdd] = useState('')
  const nodeTarget = hasNodeTarget(kind)
  const sequenceCommands = commands.filter((item) => item.id !== command?.id
    && item.kind !== 'sequence' && !item.kind?.startsWith('uart')
    && !item.promptForNode && !item.promptForValue)
  return (
    <form className="template-form" onSubmit={onSubmit}>
      <h3>{command ? '编辑快捷指令' : '新建快捷指令'}</h3>
      <label>指令名称 <input name="label" required defaultValue={command?.label ?? ''} /></label>
      <label>类型 <select name="kind" value={kind} onChange={(event) => {
        const next = event.target.value as Kind
        setKind(next)
        if (!hasNodeTarget(next)) setPromptForNode(false)
        if (next !== 'sdoWrite') setPromptForValue(false)
      }}>
        {Object.entries(KINDS).map(([value, title]) => <option key={value} value={value}>{title}</option>)}
      </select></label>
      {nodeTarget && <>
        <Checkbox name="promptForNode" checked={promptForNode} onChange={(event) => setPromptForNode(event.target.checked)}>
          执行时输入节点 ID
        </Checkbox>
        {promptForNode
          ? <p className="hint">每次执行时输入节点 ID，可复用到不同设备。</p>
          : <label>目标节点 ID <input name="commandNode" required defaultValue={Number(command?.node) ? command?.node : ''} placeholder="例如 0x10" /></label>}
      </>}
      {isSdo(kind) && <>
        <label>Index <input name="commandIndex" required defaultValue={command?.index ?? '0x1000'} /></label>
        <label>Subindex <input name="commandSubindex" required defaultValue={command?.subindex ?? 0} /></label>
      </>}
      {kind === 'sdoWrite' && <>
        <Checkbox name="promptForValue" checked={promptForValue} onChange={(event) => setPromptForValue(event.target.checked)}>
          执行时输入写入值
        </Checkbox>
        {promptForValue
          ? <p className="hint">每次执行时输入写入值；已知对象类型会按设备字典校验，未知类型需输入 1–4 字节 HEX。</p>
          : <label>写入值 <input name="valueText" required defaultValue={command?.valueText ?? ''} placeholder="未知类型时填字节，如 96 00" /></label>}
      </>}
      {kind === 'nmt' && <label>NMT 操作 <select name="nmtCommand" defaultValue={command?.nmtCommand || 1}>
        {NMT_MODES.map(([code, title]) => <option key={code} value={code}>{title}</option>)}
      </select></label>}
      {kind === 'rpdoSend' && <>
        <label>RPDO <select name="pdoNumber" defaultValue={(command?.pdoNumber ?? 0) + 1}>
          {[1, 2, 3, 4].map((value) => <option key={value}>{value}</option>)}
        </select></label>
        <label>字段值 <input name="fieldValues" required defaultValue={command?.fieldValues?.join(', ') ?? ''} placeholder="按映射顺序，例如 0x42, 150" /></label>
      </>}
      {kind === 'syncStart' && <>
        <label>周期（毫秒） <input type="number" name="syncPeriodMs" min="1" max="4294967295" required defaultValue={command?.syncPeriodMs ?? 100} /></label>
        <label>计数上限 <input type="number" name="syncOverflow" min="0" max="240" required defaultValue={command?.syncOverflow ?? 0} /></label>
      </>}
      {isUart(kind) && <>
        <label>{kind === 'uartHex' ? 'HEX 数据' : '文本内容'}
          <input name="payload" required defaultValue={command?.payload ?? ''}
            placeholder={kind === 'uartHex' ? '例如 AA 55 01' : '例如 automode on'} />
        </label>
        {kind === 'uartText' && (
          <Checkbox name="appendNewline" defaultChecked={command?.appendNewline !== false}>末尾追加换行</Checkbox>
        )}
      </>}
      {isSequence(kind) && (
        <div className="sequence-builder">
          <p className="hint">按顺序执行 2–32 条固定参数 CAN 指令；遇到失败会立即停止，不会自动回滚已完成步骤。</p>
          <div className="sequence-add">
            <label>添加 CAN 指令
              <select value={stepToAdd} onChange={(event) => setStepToAdd(event.target.value)}>
                <option value="">选择指令</option>
                {sequenceCommands.filter((item) => !steps.includes(item.id)).map((item) => (
                  <option key={item.id} value={item.id}>{item.label} · {commandLabel(item)}</option>
                ))}
              </select>
            </label>
            <button type="button" disabled={!stepToAdd || steps.length >= 32} onClick={() => {
              setSteps((current) => [...current, stepToAdd])
              setStepToAdd('')
            }}>添加步骤</button>
          </div>
          {steps.length === 0 ? <p className="hint">尚未添加步骤。</p> : (
            <ol className="sequence-steps">
              {steps.map((stepId, index) => {
                const step = commands.find((item) => item.id === stepId)
                return (
                  <li key={`${stepId}-${index}`}>
                    <input type="hidden" name="sequenceStep" value={stepId} />
                    <span>{index + 1}. {step ? `${step.label} · ${commandLabel(step)}` : `未知指令 (${stepId})`}</span>
                    <div className="sequence-step-actions">
                      <button type="button" disabled={index === 0} onClick={() => setSteps((current) => {
                        const next = [...current]
                        const previous = next[index - 1]
                        next[index - 1] = next[index]
                        next[index] = previous
                        return next
                      })}>上移</button>
                      <button type="button" disabled={index === steps.length - 1} onClick={() => setSteps((current) => {
                        const next = [...current]
                        const following = next[index + 1]
                        next[index + 1] = next[index]
                        next[index] = following
                        return next
                      })}>下移</button>
                      <button type="button" onClick={() => setSteps((current) => current.filter((_, position) => position !== index))}>移除</button>
                    </div>
                  </li>
                )
              })}
            </ol>
          )}
        </div>
      )}
      <Checkbox key={kind} name="requireConfirm" defaultChecked={kind !== 'sdoRead' || command?.requireConfirm === true}
        disabled={kind !== 'sdoRead'}>执行前确认</Checkbox>
      <label>确认提示 <input name="confirmText" defaultValue={command?.confirmText ?? ''} /></label>
      <div className="project-actions">
        <ActionButton type="submit" tone="primary">存入草稿</ActionButton>
        <button type="button" onClick={onCancel}>取消</button>
      </div>
    </form>
  )
}
