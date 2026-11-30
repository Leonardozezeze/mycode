import { useEffect, useMemo, useState } from 'react'
import { useSerialStatus } from './serial'
import { parseNodeId } from './commandParameters'
import type { Hello, ProjectCommand } from './station'
import { nmtLabel } from './nmt'

const isUart = (command: ProjectCommand) => command.kind.startsWith('uart')
const isSequence = (command: ProjectCommand) => command.kind === 'sequence'

interface DeviceDirectory {
  devices: { id: string; name: string }[]
  bindings: { interface: string; node: number; device: string }[]
}

function targetFor(command: ProjectCommand) {
  if (command.kind.startsWith('sync') || isUart(command) || isSequence(command) || command.promptForNode) return null
  return Number(command.node)
}

const validTarget = (target: number | null) => target === null || Number.isInteger(target) && target >= 1 && target <= 127

function hex(value: number) {
  return value.toString(16).toUpperCase().padStart(2, '0')
}

function splitCommands(commands: ProjectCommand[]) {
  const uart: ProjectCommand[] = []
  const bus: ProjectCommand[] = []
  const promptNode: ProjectCommand[] = []
  const unassigned: ProjectCommand[] = []
  const nodes = new Map<number, ProjectCommand[]>()
  for (const command of commands) {
    const node = targetFor(command)
    if (isUart(command)) uart.push(command)
    else if (command.promptForNode) promptNode.push(command)
    else if (node === null) bus.push(command)
    else if (!validTarget(node)) unassigned.push(command)
    else {
      const list = nodes.get(node) ?? []
      list.push(command)
      nodes.set(node, list)
    }
  }
  return { uart, bus, promptNode, unassigned, nodes: [...nodes].sort(([a], [b]) => a - b) }
}

function describeOperation(command: ProjectCommand) {
  switch (command.kind) {
    case 'sequence':
      return `按顺序执行 ${command.steps?.length ?? 0} 步`
    case 'sdoRead':
      return `读 ${command.index}:${hex(command.subindex)}`
    case 'sdoWrite':
      return `写 ${command.index}:${hex(command.subindex)} = ${command.promptForValue ? '执行时输入' : command.valueText}`
    case 'nmt':
      return nmtLabel(command.nmtCommand)
    case 'rpdoSend':
      return `RPDO${command.pdoNumber + 1} [${command.fieldValues.join(', ')}]`
    case 'syncOnce':
      return '单次 SYNC'
    case 'syncStart':
      return `周期 SYNC ${command.syncPeriodMs} ms · 计数上限 ${command.syncOverflow}`
    case 'syncStop':
      return '停止周期 SYNC'
    case 'uartText':
      return `发送文本「${command.payload}」${command.appendNewline ? ' + 换行' : ''}`
    case 'uartHex':
      return `发送 HEX ${command.payload}`
  }
}

function describe(command: ProjectCommand, node: number | null) {
  const target = isUart(command) ? '控制台串口' : isSequence(command) ? 'CAN 流程'
    : command.promptForNode ? '执行时输入节点' : node === null ? '整条总线'
    : validTarget(node) ? `节点 0x${hex(node)}` : '请在模板填写目标节点'
  return `${target} · ${describeOperation(command)}`
}

function sequenceSteps(command: ProjectCommand, commands: ProjectCommand[]) {
  return (command.steps ?? []).map((id) => {
    const matches = commands.filter((item) => item.id === id)
    return matches.length === 1 ? matches[0] : undefined
  })
}

export function CommandDeck({ hello, connected }: {
  hello: Hello | null
  connected: boolean
}) {
  const [pending, setPending] = useState<string | null>(null)
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null)
  const [directory, setDirectory] = useState<DeviceDirectory | null>(null)
  // 串口状态只影响按钮可用性，5 秒轮询足够，避免和通信配置页重复枚举端口。
  const serial = useSerialStatus(5000)
  const project = hello?.project
  const interfaceName = hello?.interface
  const groups = useMemo(() => splitCommands(project?.commands ?? []), [project])
  const hasNodeCommands = groups.nodes.length > 0
  const hasCanCommands = hasNodeCommands || groups.bus.length > 0 || groups.promptNode.length > 0
    || groups.unassigned.length > 0
  const readyFor = (command: ProjectCommand) => isUart(command) ? serial?.connected === true : connected

  useEffect(() => {
    if (!hasNodeCommands) return
    const controller = new AbortController()
    void fetch('/api/devices', { cache: 'no-store', signal: controller.signal })
      .then(async (response) => {
        if (!response.ok) return
        const data = await response.json() as DeviceDirectory
        if (!controller.signal.aborted) setDirectory(data)
      })
      .catch(() => { /* 启动时先用模板里的设备引用。 */ })
    return () => controller.abort()
  }, [hasNodeCommands, interfaceName, connected])

  const deviceNames = new Map(directory?.devices.map((device) => [device.id, device.name]))
  const nodeDevices = new Map(directory?.bindings
    .filter((binding) => binding.interface === interfaceName)
    .map((binding) => [binding.node, binding.device]))
  for (const device of project?.devices ?? []) nodeDevices.set(Number(device.node), device.device)

  async function run(command: ProjectCommand) {
    if (!hello || !readyFor(command) || pending !== null) return
    const target = targetFor(command)
    const steps = isSequence(command) ? sequenceSteps(command, project?.commands ?? []) : []
    if (isSequence(command) && (
      steps.length < 2 || steps.length > 32 || steps.some((step) =>
        !step || isSequence(step) || isUart(step) || step.promptForNode || step.promptForValue
          || !validTarget(targetFor(step)))
    )) return
    if (!isSequence(command) && !validTarget(target)) return
    let nodeOverride: number | undefined
    if (command.promptForNode) {
      const input = window.prompt(`${command.label}\n请输入目标节点 ID（1–127，可填十进制或 0x 十六进制）`)
      if (input === null) return
      nodeOverride = parseNodeId(input) ?? undefined
      if (nodeOverride === undefined) {
        setNotice({ text: '节点 ID 必须是 1–127 的整数，可使用十进制或 0x 十六进制。', error: true })
        return
      }
    }
    let valueOverride: string | undefined
    if (command.promptForValue) {
      const input = window.prompt(`${command.label}\n请输入 SDO 写入值（按对象类型填数值；类型未知时填 1–4 字节 HEX，如 AA 55）`)
      if (input === null) return
      valueOverride = input.trim()
      if (!valueOverride) {
        setNotice({ text: 'SDO 写入值不能为空。', error: true })
        return
      }
    }
    const executionCommand: ProjectCommand = {
      ...command,
      node: nodeOverride === undefined ? command.node : `0x${hex(nodeOverride)}`,
      valueText: valueOverride ?? command.valueText,
      promptForNode: false,
      promptForValue: false,
    }
    const executionTarget = nodeOverride ?? target
    const confirm = command.requireConfirm || command.kind !== 'sdoRead'
    const confirmation = isSequence(command)
      ? [command.label, '即将按顺序执行以下步骤：', ...steps.flatMap((step, index) =>
        step ? [`${index + 1}. ${step.label} · ${describe(step, targetFor(step))}`, step.confirmText] : []),
        command.confirmText]
      : [command.label, describe(executionCommand, executionTarget), command.confirmText]
    if (confirm && !window.confirm(confirmation.filter(Boolean).join('\n'))) return
    setPending(command.id)
    setNotice(null)
    try {
      const response = await fetch('/api/commands/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          id: command.id, revision: hello.revision, confirmed: confirm,
          node: nodeOverride, valueText: valueOverride,
        }),
      })
      if (!response.ok) throw new Error(await response.text())
      const result = await response.json() as { message: string; raw?: number[] }
      const raw = result.raw?.map(hex).join(' ')
      setNotice({ text: `${command.label} · ${result.message}${raw ? ` · ${raw}` : ''}`, error: false })
    } catch (err) {
      setNotice({ text: `${command.label} · ${err instanceof Error ? err.message : String(err)}`, error: true })
    } finally {
      setPending(null)
    }
  }

  function renderCommands(commands: ProjectCommand[]) {
    return <ul className="command-list">
      {commands.map((command, index) => {
        const target = targetFor(command)
        const steps = isSequence(command) ? sequenceSteps(command, project?.commands ?? []) : []
        const valid = isSequence(command)
          ? steps.length >= 2 && steps.length <= 32 && !steps.some((step) =>
            !step || isSequence(step) || isUart(step) || step.promptForNode || step.promptForValue
              || !validTarget(targetFor(step)))
          : validTarget(target)
        const ready = readyFor(command)
        return (
          <li key={`${command.id}:${index}`} className="project-actions">
            <button type="button"
              title={!valid || ready ? describe(command, target)
                : isUart(command) ? '请先在「通信配置」连接串口' : '请先连接 CAN 总线'}
              disabled={!valid || !ready || pending !== null}
              onClick={() => void run(command)}>
              {pending === command.id ? '执行中…' : command.label || command.id}
            </button>
            <span className="hint">{isSequence(command)
              ? `组合流程 · ${steps.length} 步`
              : describeOperation(command)}</span>
          </li>
        )
      })}
    </ul>
  }

  return (
    <section className="panel">
      <div className="panel-head"><h2>工程快捷指令</h2></div>
      {!hasCanCommands && groups.uart.length === 0 && <p>当前工程没有快捷指令。</p>}
      <div className="command-sections">
        {hasCanCommands && (
          <section className="command-section" aria-labelledby="can-command-heading">
            <h3 id="can-command-heading">
              CANopen 指令
              <span className={`command-connection${connected ? ' is-ready' : ''}`} role="status">
                {connected ? 'CAN 已连接' : 'CAN 未连接 · 请前往「通信配置」连接'}
              </span>
            </h3>
            {groups.nodes.map(([node, commands]) => {
              const device = nodeDevices.get(node)
              const name = device ? deviceNames.get(device)?.trim() || device : ''
              return (
                <section className="command-group" key={node}>
                  <h4>节点 <code>0x{hex(node)}</code>{name && <span>{name}</span>}</h4>
                  {renderCommands(commands)}
                </section>
              )
            })}
            {groups.bus.length > 0 && (
              <section className="command-group">
                <h4>总线级指令</h4>
                {renderCommands(groups.bus)}
              </section>
            )}
            {groups.promptNode.length > 0 && (
              <section className="command-group">
                <h4>通用指令</h4>
                <p className="hint">执行时输入节点 ID，可用于不同节点。</p>
                {renderCommands(groups.promptNode)}
              </section>
            )}
            {groups.unassigned.length > 0 && (
              <section className="command-group">
                <h4>未指定节点</h4>
                <p className="hint">这些指令尚未指定有效节点；在工程模板中启用“执行时输入节点 ID”即可用于不同节点。</p>
                {renderCommands(groups.unassigned)}
              </section>
            )}
          </section>
        )}
        {groups.uart.length > 0 && (
          <section className="command-section" aria-labelledby="uart-command-heading">
            <h3 id="uart-command-heading">
              UART 指令
              <span className={`command-connection${serial?.connected ? ' is-ready' : ''}`} role="status">
                {serial === null ? '正在检查串口连接…'
                  : serial.connected ? '串口已连接' : '串口未连接 · 请前往「通信配置」连接'}
              </span>
            </h3>
            <div className="command-group">{renderCommands(groups.uart)}</div>
          </section>
        )}
      </div>
      {notice && <p role={notice.error ? 'alert' : 'status'}>{notice.text}</p>}
    </section>
  )
}
