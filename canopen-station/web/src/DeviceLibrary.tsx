import { useEffect, useRef, useState } from 'react'
import { ActionButton } from './Controls'

interface Device {
  id: string
  name: string
  vendorName?: string
  productName?: string
  vendorId?: number
  productCode?: number
  revision?: number
  deviceType?: number
  eds?: string
  note: string
  objects?: number | null
  edsError?: string
}

interface Binding {
  interface: string
  node: number
  device: string
  note: string
  confirmed: boolean
}

interface Library {
  devices: Device[]
  bindings: Binding[]
}

interface NetworkNode {
  node: number
  generation: number
  state: string
  online: boolean
  vendorId?: number
  productCode?: number
}

interface Network {
  interface: string | null
  nodes: NetworkNode[]
}

interface DetectedDevice {
  name: string | null
  deviceType: number | null
  deviceId?: string
  deviceName?: string
}

const hex = (value: number, width = 2) => value.toString(16).toUpperCase().padStart(width, '0')

/** 0x 前缀按十六进制，其余按十进制；返回 null 表示非法。 */
function parseNode(text: string) {
  const value = text.trim()
  const node = /^0x/i.test(value) ? Number.parseInt(value.slice(2), 16) : Number(value)
  return Number.isInteger(node) && node >= 1 && node <= 127 ? node : null
}

function identity(device: Device) {
  const parts = [
    device.vendorId != null ? `厂商 0x${hex(device.vendorId, 8)}` : '',
    device.productCode != null ? `产品 0x${hex(device.productCode, 8)}` : '',
    device.revision != null ? `版本 ${device.revision}` : '',
  ].filter(Boolean)
  return parts.join(' · ')
}

export function DeviceLibrary({ interfaceName }: { interfaceName: string | null }) {
  const [library, setLibrary] = useState<Library>({ devices: [], bindings: [] })
  const [network, setNetwork] = useState<Network | null>(null)
  const [importNode, setImportNode] = useState('')
  const [node, setNode] = useState('')
  const [device, setDevice] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [loadError, setLoadError] = useState('')
  const [notice, setNotice] = useState('')
  const [edit, setEdit] = useState<{ id: string; name: string; note: string } | null>(null)
  const edsFileInput = useRef<HTMLInputElement>(null)
  const archiveFileInput = useRef<HTMLInputElement>(null)
  const nodes = interfaceName && network?.interface === interfaceName ? network.nodes : []
  const importCandidates = nodes.filter((item) => item.online &&
    !library.bindings.some((binding) => binding.interface === interfaceName && binding.node === item.node) &&
    !(item.vendorId && item.productCode && library.devices.some((device) =>
      device.vendorId === item.vendorId && device.productCode === item.productCode)))
  const importTarget = importCandidates.find((item) => String(item.node) === importNode)

  async function load() {
    try {
      const [libraryResponse, networkResponse] = await Promise.all([
        fetch('/api/devices', { cache: 'no-store' }),
        fetch('/api/canopen/network', { cache: 'no-store' }),
      ])
      if (!libraryResponse.ok) throw new Error(await libraryResponse.text())
      const data = await libraryResponse.json() as Library
      setLibrary(data)
      setNetwork(networkResponse.ok ? await networkResponse.json() as Network : null)
      setDevice((current) => current && data.devices.some((item) => item.id === current)
        ? current
        : data.devices[0]?.id ?? '')
      setLoadError('')
    } catch (cause) {
      setNetwork(null)
      setLoadError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  useEffect(() => {
    let closed = false
    let timer: number | undefined
    async function tick() {
      if (closed) return
      await load()
      if (!closed) timer = window.setTimeout(tick, 2000)
    }
    void tick()
    return () => {
      closed = true
      window.clearTimeout(timer)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  useEffect(() => {
    if (!node && nodes.length > 0) setNode(`0x${hex(nodes[0].node)}`)
  }, [nodes, node])

  async function action(run: () => Promise<string>) {
    setBusy(true)
    setError('')
    setNotice('')
    try {
      setNotice(await run())
      await load()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  async function edsText(file: File) {
    if (file.size > 4 * 1024 * 1024) throw new Error('EDS 文件大小需在 4 MiB 以内')
    const buffer = await file.arrayBuffer()
    try {
      return new TextDecoder('utf-8', { fatal: true }).decode(buffer)
    } catch {
      return new TextDecoder('windows-1252').decode(buffer)
    }
  }

  function importFromBus() {
    if (!interfaceName || !importTarget) return
    const { node, generation } = importTarget
    const target = { node, interface: interfaceName, generation }
    void action(async () => {
      const response = await fetch('/api/canopen/node/info', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(target),
      })
      if (!response.ok) throw new Error(await response.text())
      const detected = await response.json() as DetectedDevice
      if (detected.deviceId) {
        return `节点 0x${hex(node)} 已匹配设备「${detected.deviceName ?? detected.deviceId}」`
      }
      const created = await fetch('/api/devices', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          ...target,
          name: detected.name || `节点 0x${hex(node)}`,
          deviceType: detected.deviceType,
        }),
      })
      if (!created.ok) throw new Error(await created.text())
      const device = await created.json() as Device
      setImportNode('')
      return `已从节点 0x${hex(node)} 导入设备「${device.name}」`
    })
  }

  function importEds(file: File, deviceId?: string) {
    void (async () => {
      let text: string
      try {
        text = await edsText(file)
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause))
        return
      }
      await action(async () => {
        const response = await fetch('/api/devices/import', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ filename: file.name, eds: text, device: deviceId }),
        })
        if (!response.ok) throw new Error(await response.text())
        const device = await response.json() as Device
        return deviceId
          ? `已更新设备「${device.name}」的 EDS`
          : `已导入设备「${device.name}」`
      })
    })()
  }

  function importArchive(file: File) {
    if (!window.confirm('恢复设备库会替换当前设备档案、节点绑定和 EDS，确定继续？')) return
    void (async () => {
      let data: ArrayBuffer
      try {
        data = await file.arrayBuffer()
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause))
        return
      }
      await action(async () => {
        const response = await fetch('/api/devices/archive', {
          method: 'POST',
          headers: { 'Content-Type': 'application/zip' },
          body: data,
        })
        if (!response.ok) throw new Error(await response.text())
        return '设备库已导入'
      })
    })()
  }

  function saveEdit() {
    if (!edit) return
    const current = edit
    void action(async () => {
      const response = await fetch(`/api/devices/${encodeURIComponent(current.id)}`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: current.name, note: current.note }),
      })
      if (!response.ok) throw new Error(await response.text())
      setEdit(null)
      return `已更新设备 ${current.id}`
    })
  }

  function bind() {
    const target = parseNode(node)
    if (!device || target === null) return
    void action(async () => {
      const response = await fetch('/api/devices/bind', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: target, device }),
      })
      if (!response.ok) throw new Error(await response.text())
      return `节点 0x${hex(target)} 已绑定到 ${device}`
    })
  }

  function confirmBinding(binding: Binding) {
    void action(async () => {
      const response = await fetch('/api/devices/confirm', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: binding.node, confirmed: !binding.confirmed }),
      })
      if (!response.ok) throw new Error(await response.text())
      return binding.confirmed
        ? `节点 0x${hex(binding.node)} 已取消人工确认`
        : `节点 0x${hex(binding.node)} 已人工确认`
    })
  }

  function unbind(binding: Binding) {
    void action(async () => {
      const response = await fetch('/api/devices/unbind', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: binding.node }),
      })
      if (!response.ok) throw new Error(await response.text())
      return `节点 0x${hex(binding.node)} 已解除绑定`
    })
  }

  function remove(target: Device) {
    if (!window.confirm(
      `删除设备「${target.name}」？\n会同时删除它的节点绑定和 EDS 文件，不可恢复。`
    )) return
    void action(async () => {
      const response = await fetch(`/api/devices/${encodeURIComponent(target.id)}`, { method: 'DELETE' })
      if (!response.ok) throw new Error(await response.text())
      return `已删除设备 ${target.id}`
    })
  }

  return (
    <section className="panel device-library">
      <div className="panel-head">
        <h2>设备库</h2>
        {interfaceName && <span className="hint">当前接口 {interfaceName}</span>}
      </div>
      <div className="project-actions device-import-actions">
        <label>未入库节点
          <select value={importTarget ? String(importTarget.node) : ''} disabled={busy || importCandidates.length === 0}
            onChange={(event) => setImportNode(event.target.value)}>
            <option value="">{
              !interfaceName ? '请先连接 CAN' : importCandidates.length === 0 ? '暂无可导入节点' : '选择在线节点'
            }</option>
            {importCandidates.map((item) => (
              <option key={item.node} value={item.node}>0x{hex(item.node)} · {item.state}</option>
            ))}
          </select>
        </label>
        <ActionButton icon="add" tone="primary" disabled={busy || !importTarget} onClick={importFromBus}>
          从总线导入
        </ActionButton>
        <ActionButton disabled={busy} onClick={() => edsFileInput.current?.click()}>导入 EDS</ActionButton>
        <input ref={edsFileInput} type="file" accept=".eds" disabled={busy} hidden
          onChange={(event) => {
            const file = event.currentTarget.files?.[0]
            event.currentTarget.value = ''
            if (file) importEds(file)
          }} />
        <ActionButton icon="refresh" disabled={busy} onClick={() => void load()}>刷新</ActionButton>
        <ActionButton icon="download" disabled={busy}
          onClick={() => window.location.assign('/api/devices/archive')}>导出设备库（zip）</ActionButton>
        <ActionButton icon="upload" disabled={busy}
          onClick={() => archiveFileInput.current?.click()}>恢复设备库（zip）</ActionButton>
        <input ref={archiveFileInput} type="file" accept=".zip,application/zip" disabled={busy} hidden
          onChange={(event) => {
            const file = event.currentTarget.files?.[0]
            event.currentTarget.value = ''
            if (file) importArchive(file)
          }} />
      </div>
      <details className="device-binding-editor">
        <summary>手动绑定</summary>
        <div className="project-actions">
          <label>节点
            <input className="device-node-input" list="device-library-nodes" value={node}
              disabled={busy} placeholder="0x10"
              onChange={(event) => setNode(event.target.value)} />
          </label>
          <datalist id="device-library-nodes">
            {nodes.map((item) => (
              <option key={item.node} value={`0x${hex(item.node)}`}>
                {item.state}{item.online ? '' : ' · 超时'}
              </option>
            ))}
          </datalist>
          <label>设备
            <select value={device} disabled={busy || library.devices.length === 0}
              onChange={(event) => setDevice(event.target.value)}>
              <option value="" disabled>选择设备</option>
              {library.devices.map((item) => (
                <option key={item.id} value={item.id}>{item.name}（{item.id}）</option>
              ))}
            </select>
          </label>
          <ActionButton disabled={busy || parseNode(node) === null || !device} onClick={bind}>绑定</ActionButton>
          <span className="hint">节点可手动输入，未上线也能绑定</span>
        </div>
      </details>
      {(error || loadError) && <p role="alert">{error || loadError}</p>}
      {notice && !busy && <p role="status">{notice}</p>}
      {library.devices.length === 0 && (
        <p className="hint">
          设备库为空。可以从在线节点导入，也可以上传 EDS 建档。
        </p>
      )}
      {library.devices.length > 0 && (
        <table>
          <thead>
            <tr><th>设备</th><th>身份</th><th>EDS</th><th>绑定节点</th><th>备注</th><th>操作</th></tr>
          </thead>
          <tbody>{library.devices.map((item) => {
            const bindings = library.bindings.filter((binding) => binding.device === item.id)
            return (
              <tr key={item.id}>
                <td>
                  {edit?.id === item.id
                    ? <input className="device-name-input" value={edit.name} disabled={busy}
                        onChange={(event) => edit && setEdit({ ...edit, name: event.target.value })} />
                    : <div>{item.name}</div>}
                  <div className="hint">{item.id}</div>
                </td>
                <td title={[item.vendorName, item.productName].filter(Boolean).join(' · ')}>
                  {identity(item) || '—'}
                </td>
                <td>
                  <div>{item.eds ?? '未设置'}</div>
                  {item.edsError
                    ? <div className="hint" title={item.edsError}>解析失败</div>
                    : item.objects != null && <div className="hint">{item.objects} 个对象</div>}
                </td>
                <td>
                  {bindings.length === 0 ? '—' : (
                    <div className="device-bindings">
                      {bindings.map((binding) => (
                        <span key={`${binding.interface}:${binding.node}`} className="binding-chip">
                          {binding.interface}:0x{hex(binding.node)}
                          <button type="button" disabled={busy || binding.interface !== interfaceName}
                            title={binding.interface !== interfaceName
                              ? '先连接该接口才能修改确认状态'
                              : binding.confirmed ? '取消人工确认' : '设备无身份码时人工确认'}
                            onClick={() => confirmBinding(binding)}>
                            {binding.confirmed ? '取消确认' : '确认'}
                          </button>
                          <button type="button" disabled={busy || binding.interface !== interfaceName}
                            title={binding.interface !== interfaceName ? '先连接该接口才能解绑' : '解除绑定'}
                            onClick={() => unbind(binding)}>解绑</button>
                        </span>
                      ))}
                    </div>
                  )}
                </td>
                <td>
                  {edit?.id === item.id
                    ? <input value={edit.note} disabled={busy}
                        onChange={(event) => edit && setEdit({ ...edit, note: event.target.value })} />
                    : item.note || '—'}
                </td>
                <td>
                  <div className="device-actions">
                    {edit?.id === item.id ? (
                      <>
                        <button type="button" className="link-button"
                          disabled={busy || !edit.name.trim()} onClick={saveEdit}>保存</button>
                        <button type="button" className="link-button"
                          disabled={busy} onClick={() => setEdit(null)}>取消</button>
                      </>
                    ) : (
                      <>
                        <button type="button" className="link-button" disabled={busy}
                          onClick={() => setEdit({ id: item.id, name: item.name, note: item.note })}>编辑</button>
                        <label className="file-link">更新 EDS
                          <input type="file" accept=".eds" disabled={busy} hidden
                            onChange={(event) => {
                              const file = event.currentTarget.files?.[0]
                              event.currentTarget.value = ''
                              if (file) importEds(file, item.id)
                            }} />
                        </label>
                        <button type="button" className="button-danger" disabled={busy}
                          onClick={() => remove(item)}>删除</button>
                      </>
                    )}
                  </div>
                </td>
              </tr>
            )
          })}</tbody>
        </table>
      )}
    </section>
  )
}
