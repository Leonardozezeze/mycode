import { useEffect, useState, type FormEvent } from 'react'

interface Interface {
  name: string
  up: boolean
  virtualCan: boolean
  fd: boolean
  bitrate: number | null
  busState: string | null
}

interface LinkStatus {
  interface: string | null
  frames: number
  lastFrameMs: number
  interfaces: Interface[]
  editable: boolean
  bitrateEditable: boolean
}

const COMMON_BITRATES = [10_000, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000]

const BUS_STATES: Record<string, string> = {
  'error-active': '错误主动', 'error-warning': '错误警告',
  'error-passive': '错误被动', 'bus-off': '总线关闭（Bus-off）',
  stopped: '停止', sleeping: '休眠',
}

export function CanSettings() {
  const [status, setStatus] = useState<LinkStatus | null>(null)
  const [picked, setPicked] = useState<string | null>(null)
  const [busy, setBusy] = useState('')
  const [networkError, setNetworkError] = useState('')
  const [operationError, setOperationError] = useState('')
  const [notice, setNotice] = useState('')
  const active = status?.interfaces.find((item) => item.name === status.interface)
  const pickedName = picked ?? status?.interface ?? status?.interfaces.find((item) => item.up)?.name ?? status?.interfaces[0]?.name ?? ''
  const selected = status?.interfaces.find((item) => item.name === pickedName)
  const canEdit = status?.editable && !busy && !networkError

  useEffect(() => {
    if (busy) return
    const controller = new AbortController()
    let timer: number | undefined
    async function refresh() {
      try {
        const response = await fetch('/api/can', { cache: 'no-store', signal: controller.signal })
        if (!response.ok) throw new Error(`无法读取 CAN 接口（HTTP ${response.status}）`)
        const data = await response.json() as LinkStatus
        if (!controller.signal.aborted) {
          setStatus(data)
          setNetworkError('')
        }
      } catch (error) {
        if (!controller.signal.aborted) setNetworkError(error instanceof Error ? error.message : String(error))
      } finally {
        if (!controller.signal.aborted) timer = window.setTimeout(refresh, 1000)
      }
    }
    void refresh()
    return () => {
      controller.abort()
      window.clearTimeout(timer)
    }
  }, [busy])

  async function update(message: string, action: () => Promise<string>) {
    setBusy(message)
    setOperationError('')
    setNotice('')
    try {
      setNotice(await action())
    } catch (error) {
      setOperationError(error instanceof Error ? error.message : String(error))
    } finally {
      setBusy('')
    }
  }

  async function put(path: string, body: object) {
    const response = await fetch(path, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    })
    if (!response.ok) throw new Error(await response.text())
    return response
  }

  function change(name: string | null) {
    return update('正在切换 CAN 连接…', async () => {
      await put('/api/can', { interface: name })
      return name ? `已连接 ${name}` : '已断开 CAN'
    })
  }

  function applyBitrate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!selected || !status?.bitrateEditable || !canEdit || status.interface === selected.name) return
    const bitrate = Number(new FormData(event.currentTarget).get('bitrate'))
    const rate = `${bitrate.toLocaleString()} bit/s`
    const detail = selected.up ? '\nLinux 会短暂关闭并重新启用此接口。' : ''
    if (!window.confirm(`将 ${selected.name} 的波特率设为 ${rate}？${detail}`)) return
    void update('正在设置波特率…', async () => {
      const response = await put('/api/can/bitrate', { interface: selected.name, bitrate, confirmed: true })
      const result = await response.json() as { interface: string; bitrate: number | null; up: boolean }
      const actual = result.bitrate === null ? '驱动未报告实际波特率' : `${result.bitrate.toLocaleString()} bit/s`
      return `${result.interface} · ${actual} · ${result.up ? '接口已启用' : '接口保持停用'}`
    })
  }

  const connection = !status?.interface ? '未连接'
    : !active ? '接口已移除'
    : !active.up ? '接口已停用'
    : '已连接'

  return (
    <section className="panel diagnostics-panel">
      <div className="panel-head"><h2>CAN 通信配置</h2></div>
      <div className="project-actions">
        <label>SocketCAN 接口 <select value={selected?.name ?? ''} disabled={Boolean(busy) || !status?.editable}
          onChange={(event) => setPicked(event.target.value)}>
          <option value="" disabled>选择接口</option>
          {status?.interfaces.map((item) => (
            <option key={item.name} value={item.name}>{item.name} · {item.virtualCan ? '虚拟 CAN' : 'CAN'}{item.up ? '' : ' · 未启用'}</option>
          ))}
        </select></label>
        <button type="button" disabled={!canEdit || !selected?.up} onClick={() => selected && void change(selected.name)}>
          {status?.interface === selected?.name && selected ? '重新连接' : '连接'}
        </button>
        <button type="button" disabled={!canEdit || !status?.interface} onClick={() => void change(null)}>断开 CAN</button>
      </div>
      {busy && <p role="status">{busy}</p>}
      {notice && !busy && <p role="status">{notice}</p>}
      {(operationError || networkError) && <p role="alert">{operationError || networkError}</p>}
      {!status && !networkError && <p role="status">正在读取 CAN 接口…</p>}
      {status && <>
        <dl className="can-status-list">
          <div><dt>连接状态</dt><dd>{connection}{status.interface && ` · ${status.interface}`}</dd></div>
          <div><dt>实际波特率</dt><dd>{active?.bitrate ? `${active.bitrate.toLocaleString()} bit/s` : active?.virtualCan ? '虚拟接口' : '—'}</dd></div>
          <div><dt>总线状态</dt><dd>{active?.busState ? BUS_STATES[active.busState] ?? active.busState : '—'}</dd></div>
          <div><dt>接收标准数据帧</dt><dd>{status.frames.toLocaleString()}</dd></div>
          <div><dt>最近收帧</dt><dd>{status.lastFrameMs ? new Date(status.lastFrameMs).toLocaleTimeString() : '尚未收到数据'}</dd></div>
        </dl>
        {selected && !selected.virtualCan && !selected.fd && (
          <form className="project-actions can-bitrate-form" key={`${selected.name}:${selected.bitrate}`} onSubmit={applyBitrate}>
            <label>波特率（bit/s） <input type="number" name="bitrate" min="1" max="1000000"
              list="can-common-bitrates" required defaultValue={selected.bitrate ?? 500_000}
              disabled={!canEdit || !status.bitrateEditable || active?.name === selected.name} /></label>
            <datalist id="can-common-bitrates">
              {COMMON_BITRATES.map((value) => <option value={value} key={value} />)}
            </datalist>
            <button type="submit" disabled={!canEdit || !status.bitrateEditable || active?.name === selected.name}>应用波特率</button>
          </form>
        )}
        {selected?.virtualCan && <p className="hint">虚拟 CAN 接口无需配置波特率。</p>}
        {selected?.fd && <p className="hint">CAN FD 接口参数由 Linux 配置。</p>}
        {selected && !selected.virtualCan && !selected.fd && status.editable && !status.bitrateEditable &&
          <p className="hint">修改波特率需采集服务拥有 CAP_NET_ADMIN。</p>}
        {selected && !selected.virtualCan && !selected.fd && active?.name === selected.name &&
          <p className="hint">请先断开正在采集的接口，再修改波特率。</p>}
        {status.interfaces.length === 0 && <p>未发现 SocketCAN 接口。</p>}
        {!!selected && !selected.up && <p>请在 Linux 启用该接口后连接。</p>}
        {!status.editable && <p>当前服务允许查看接口状态。切换连接需通过本机监听的服务。</p>}
      </>}
    </section>
  )
}
