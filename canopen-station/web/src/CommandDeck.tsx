import { useState } from 'react'
import { useSerialStatus } from './serial'
import type { Hello, ProjectCommand } from './station'
import { nmtLabel } from './nmt'

const isUart = (command: ProjectCommand) => command.kind.startsWith('uart')

function targetFor(command: ProjectCommand, selected: string) {
  if (command.kind.startsWith('sync') || isUart(command)) return null
  return Number(command.node) || Number(selected)
}

function hex(value: number) {
  return value.toString(16).toUpperCase().padStart(2, '0')
}

function describe(command: ProjectCommand, node: number | null) {
  const target = isUart(command) ? '控制台串口' : node === null ? '整条总线' : `节点 0x${hex(node)}`
  switch (command.kind) {
    case 'sdoRead':
      return `${target} · 读 ${command.index}:${hex(command.subindex)}`
    case 'sdoWrite':
      return `${target} · 写 ${command.index}:${hex(command.subindex)} = ${command.valueText}`
    case 'nmt':
      return `${target} · ${nmtLabel(command.nmtCommand)}`
    case 'rpdoSend':
      return `${target} · RPDO${command.pdoNumber + 1} [${command.fieldValues.join(', ')}]`
    case 'syncOnce':
      return `${target} · 单次 SYNC`
    case 'syncStart':
      return `${target} · 周期 SYNC ${command.syncPeriodMs} ms · 计数上限 ${command.syncOverflow}`
    case 'syncStop':
      return `${target} · 停止周期 SYNC`
    case 'uartText':
      return `${target} · 发送文本「${command.payload}」${command.appendNewline ? ' + 换行' : ''}`
    case 'uartHex':
      return `${target} · 发送 HEX ${command.payload}`
    default:
      return target
  }
}

export function CommandDeck({ hello, connected, node, setNode }: {
  hello: Hello | null
  connected: boolean
  node: string
  setNode: (value: string) => void
}) {
  const [pending, setPending] = useState<string | null>(null)
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null)
  // 串口状态只影响按钮可用性，5 秒轮询足够，避免和通信配置页重复枚举端口。
  const serial = useSerialStatus(5000)
  const commands = hello?.project?.commands ?? []
  const readyFor = (command: ProjectCommand) => isUart(command) ? serial?.connected === true : connected

  async function run(command: ProjectCommand) {
    if (!hello || !readyFor(command) || pending !== null) return
    const target = targetFor(command, node)
    if (target !== null && (!Number.isInteger(target) || target < 1 || target > 127)) {
      setNotice({ text: '请选择 1–127 之间的节点 ID', error: true })
      return
    }
    const confirm = command.requireConfirm || command.kind !== 'sdoRead'
    if (confirm && !window.confirm([command.label, describe(command, target), command.confirmText].filter(Boolean).join('\n'))) return
    setPending(command.id)
    setNotice(null)
    try {
      const response = await fetch('/api/commands/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: command.id, revision: hello.revision, selectedNode: target, confirmed: confirm }),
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

  return (
    <section className="panel diagnostics-panel">
      <div className="panel-head"><h2>工程快捷指令</h2></div>
      <div className="project-actions">
        <label>当前节点 <input aria-label="当前节点 ID" value={node} onChange={(event) => setNode(event.target.value)} disabled={pending !== null} /></label>
      </div>
      {commands.length === 0 && <p>当前工程没有快捷指令。</p>}
      <ul className="command-list">
        {commands.map((command, index) => (
          <li key={`${command.id}:${index}`} className="project-actions">
            <button type="button"
              title={readyFor(command) ? describe(command, targetFor(command, node))
                : isUart(command) ? '请先在「通信配置」连接串口' : '请先连接 CAN 总线'}
              disabled={!readyFor(command) || pending !== null}
              onClick={() => void run(command)}>
              {pending === command.id ? '执行中…' : command.label || command.id}
            </button>
            <span className="hint">{describe(command, targetFor(command, node))}</span>
          </li>
        ))}
      </ul>
      {notice && <p role={notice.error ? 'alert' : 'status'}>{notice.text}</p>}
    </section>
  )
}
