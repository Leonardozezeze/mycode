import { useEffect, useState } from 'react'
import { ActionButton, Checkbox } from './Controls'
import { useSerialStatus } from './serial'

const COMMON_BAUDS = [9_600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 921_600]

// 主板自带的调试/系统串口：数量多、平常不用，默认从列表里藏掉。
// USB 转串口（ttyUSB/ttyACM）和厂商驱动（ttyCH343USB 等）不受影响。
const SYSTEM_TTY = /^\/dev\/tty(?:S|AMA|PS)\d+$/

export function SerialSettings() {
  const status = useSerialStatus(1000)
  const [picked, setPicked] = useState('')
  const [baud, setBaud] = useState(115_200)
  const [hideSystem, setHideSystem] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')

  const ports = (status?.ports ?? []).filter((entry) => !hideSystem || !SYSTEM_TTY.test(entry.path))
  const hidden = (status?.ports.length ?? 0) - ports.length
  // 当前已连接的串口即使被“屏蔽系统串口”过滤掉，也要留在下拉框里，否则显示成空。
  const options = status?.port && !ports.some((entry) => entry.path === status.port)
    ? [{ path: status.port, description: '当前连接' }, ...ports]
    : ports
  const path = picked || status?.port || ports[0]?.path || ''
  const editable = status?.editable ?? false

  // 打开页面时跟随服务端已连接的波特率，避免显示成默认值。
  useEffect(() => {
    if (status?.baud) setBaud(status.baud)
  }, [status?.baud])

  async function apply(port: string | null, rate: number) {
    setBusy(true)
    setError('')
    setNotice('')
    try {
      const response = await fetch('/api/serial', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ port, baud: rate }),
      })
      if (!response.ok) throw new Error(await response.text())
      setNotice(port ? `已连接 ${port} · ${rate} bit/s` : '已断开 UART')
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  const connection = status?.connected
    ? `已连接${status.port ? ` · ${status.port}` : ''}`
    : '未连接'

  return (
    <section className="panel diagnostics-panel">
      <div className="panel-head"><h2>UART 配置</h2></div>
      <div className="project-actions">
        <label>串口
          <select value={path} disabled={busy || !editable}
            onChange={(event) => setPicked(event.target.value)}>
            {options.length === 0 && <option value="">未检测到串口</option>}
            {options.map((entry) => (
              <option key={entry.path} value={entry.path}>{entry.path} · {entry.description}</option>
            ))}
          </select>
        </label>
        <label>波特率
          <select value={baud} disabled={busy || !editable} onChange={(event) => setBaud(Number(event.target.value))}>
            {[...new Set([...COMMON_BAUDS, baud, status?.baud ?? 115_200])].sort((a, b) => a - b).map((value) => (
              <option key={value} value={value}>{value.toLocaleString()}</option>
            ))}
          </select>
        </label>
        <Checkbox checked={hideSystem} onChange={(event) => setHideSystem(event.target.checked)}>
          自动屏蔽系统 tty 串口
        </Checkbox>
        <ActionButton tone="primary" disabled={busy || !editable || !path}
          onClick={() => void apply(path, baud)}>
          {status?.connected ? '重新连接' : '连接'}
        </ActionButton>
        <button type="button" disabled={busy || !editable || !status?.connected}
          onClick={() => void apply(null, baud)}>断开 UART</button>
      </div>
      {busy && <p role="status">正在切换 UART 连接…</p>}
      {notice && !busy && <p role="status">{notice}</p>}
      {error && <p role="alert">{error}</p>}
      <dl className="can-status-list">
        <div><dt>连接状态</dt><dd>{connection}</dd></div>
        <div><dt>波特率</dt><dd>{status?.baud ? `${status.baud.toLocaleString()} bit/s · 8N1` : '—'}</dd></div>
      </dl>
      {status && options.length === 0 &&
        <p>{hidden > 0 ? `未检测到可用串口，已自动屏蔽 ${hidden} 个系统串口；取消勾选可查看。` : '未检测到串口，请检查设备是否已插入。'}</p>}
      {hidden > 0 && <p className="hint">已自动屏蔽 {hidden} 个系统 tty 串口。</p>}
      {status && !status.editable && <p>当前服务允许查看 UART 状态。切换连接需通过本机监听的服务。</p>}
      <p className="hint">
        工程快捷指令中的「UART 文本 / UART 十六进制」通过这里的串口发送；
        使用 CLI 启动时也可以用 <code>--serial /dev/ttyUSB0 --baud 115200</code> 直接连接。
      </p>
    </section>
  )
}
