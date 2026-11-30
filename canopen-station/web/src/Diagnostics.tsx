import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { CanControls } from './CanControls'
import { ActionButton } from './Controls'
import { accessLabel, mergeDictionary, ObjectDictionary, type DictionaryDevice, type ObjectEntry } from './ObjectDictionary'
import { NMT_MODES, nmtLabel } from './nmt'
import { PdoMappings, type MappingView, type PdoMapping } from './PdoMappings'
import type { FieldBinding, Project } from './station'

interface Network {
  nodes: { node: number; generation: number; state: string; online: boolean; periodMs: number | null; note: string | null }[]
  emergencies: { node: number; timeMs: number; code: number; register: number; vendor: number[] }[]
  heartbeatTimeoutMs: number
}

interface ReadResult {
  raw: number[]
  value: string | null
}

interface MappingSet {
  node: number
  direction: 'tpdo' | 'rpdo'
  results: { pdo: number; mapping?: PdoMapping; error?: string }[]
}

interface NodeInfo {
  node: number
  generation: number | null
  name: string | null
  deviceType: number | null
  vendorId: number | null
  productCode: number | null
  errors: string[]
  deviceId?: string
  deviceName?: string
}

interface DictionaryView {
  device: DictionaryDevice | null
  binding: { interface: string; node: number; device: string; note: string } | null
  entries: ObjectEntry[]
  error?: string
}

interface ExpectedDevice {
  node: number
  generation?: number
  device: string
  deviceName?: string
  note: string
  online: boolean
  state?: string
  periodMs?: number
  expectedVendorId?: number
  expectedProductCode?: number
  actualVendorId?: number
  actualProductCode?: number
  boundDevice?: string
  status: 'ok' | 'offline' | 'mismatch' | 'unknown' | 'confirmed' | 'missing'
  detail?: string
}

interface DeviceStatusView {
  interface: string | null
  devices: ExpectedDevice[]
}

function statusLabel(status: ExpectedDevice['status']) {
  switch (status) {
    case 'ok': return '在线 · 身份匹配'
    case 'offline': return '未连接'
    case 'mismatch': return '身份不符'
    case 'unknown': return '身份无法确认'
    case 'confirmed': return '人工确认'
    case 'missing': return '设备库缺少'
    default: return status
  }
}

const code = (value?: number) => value != null ? `0x${hex(value, 8)}` : '—'

function statusDetail(item: ExpectedDevice) {
  switch (item.status) {
    case 'offline':
      return '模板保留绑定，上线后自动装载'
    case 'missing':
      return '先到设备库补齐这台设备'
    case 'unknown':
      return item.actualVendorId != null || item.actualProductCode != null
        ? `在线，实际厂商 ${code(item.actualVendorId)} · 产品 ${code(item.actualProductCode)}`
        : '在线，但还没有读到 0x1018 身份'
    case 'mismatch': {
      const detail = `期望 ${code(item.expectedVendorId)}/${code(item.expectedProductCode)}，实际 ${code(item.actualVendorId)}/${code(item.actualProductCode)}`
      return item.detail ? `${detail}；${item.detail}` : detail
    }
    case 'confirmed':
      return item.detail ?? '人工确认（设备未提供可比对的身份码）'
    default:
      return item.detail ?? '在线且与档案身份一致'
  }
}

type InfoState = { generation: number } & (
  | { status: 'loading' }
  | { status: 'ok'; data: NodeInfo }
  | { status: 'error'; message: string }
)

const TYPES = [
  [7, 'UNSIGNED32'], [5, 'UNSIGNED8'], [6, 'UNSIGNED16'],
  [4, 'INTEGER32'], [2, 'INTEGER8'], [3, 'INTEGER16'],
  [8, 'REAL32'], [1, 'BOOLEAN'], [9, 'VISIBLE_STRING'],
] as const

const hex = (value: number, width = 2) => value.toString(16).toUpperCase().padStart(width, '0')
const objectAddress = (index: number, subindex: number) => `0x${hex(index, 4)}:${hex(subindex)}`

// 周期是实测的相邻心跳间隔，固定在 6 个字符以内，避免把 NMT 操作列挤来挤去。
function formatPeriod(ms: number) {
  if (ms >= 1000) return `${(ms / 1000).toFixed(ms >= 10_000 ? 0 : 1)} s`
  return `${Math.round(ms / 10) * 10} ms`
}
const bytes = (values: number[]) => values.map((value) => hex(value)).join(' ')

function parseField(value: string, max: number, label: string) {
  const text = value.trim()
  if (!/^(?:\d+|0x[\da-f]+)$/i.test(text)) throw new Error(`${label}格式无效`)
  const number = Number(text)
  if (!Number.isInteger(number) || number < 0 || number > max) throw new Error(`${label}超出范围`)
  return number
}

async function request<T>(path: string, body: unknown): Promise<T> {
  const response = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  if (!response.ok) throw new Error(await response.text())
  return response.json() as Promise<T>
}

export function Diagnostics({ project, node, setNode, onBind, canInterface, revision }: {
  project: Project | null | undefined
  node: string
  setNode: (node: string) => void
  onBind: (field: FieldBinding) => void
  canInterface: string | null
  revision: number | undefined
}) {
  const [network, setNetwork] = useState<Network | null>(null)
  const [networkError, setNetworkError] = useState('')
  const [nmtPending, setNmtPending] = useState<number | null>(null)
  const [nmtResult, setNmtResult] = useState<{ text: string; error: boolean } | null>(null)
  const [index, setIndex] = useState('0x1000')
  const [subindex, setSubindex] = useState('0')
  const [dataType, setDataType] = useState('7')
  const [writeText, setWriteText] = useState('')
  const [written, setWritten] = useState('')
  const [direction, setDirection] = useState<'tpdo' | 'rpdo'>('tpdo')
  const [pdo, setPdo] = useState('1')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [sdoOperation, setSdoOperation] = useState<'read' | 'write' | null>(null)
  const [value, setValue] = useState<(ReadResult & { address: string; node: number }) | null>(null)
  const [mappings, setMappings] = useState<MappingView[]>([])
  const [mappingPending, setMappingPending] = useState(false)
  const [mappingError, setMappingError] = useState('')
  const sdoEditor = useRef<HTMLElement>(null)
  const [nodeFilter, setNodeFilter] = useState('')
  const [noteEdit, setNoteEdit] = useState<{ node: number; text: string } | null>(null)
  const [noteBusy, setNoteBusy] = useState(false)
  const savingNote = useRef(false)
  const cancelNote = useRef(false)
  // 设备回过 abort 0x06020000 的条目：节点:索引:子索引，之后禁止写入。
  const [unsupported, setUnsupported] = useState<Set<string>>(new Set())
  const [nodeInfo, setNodeInfo] = useState<Record<number, InfoState>>({})
  const [dictionary, setDictionary] = useState<(DictionaryView & { node: number; generation: number | undefined }) | null>(null)
  const dictionaryRequest = useRef(0)
  const [dictionaryError, setDictionaryError] = useState('')
  const [dictionaryNotice, setDictionaryNotice] = useState('')
  const [expectedResponse, setExpected] = useState<ExpectedDevice[]>([])
  const [expectedError, setExpectedError] = useState('')
  const fetching = useRef(false)
  const networkNodes = new Map(network?.nodes.map((item) => [item.node, item]))
  const infoFor = (target: number) => {
    const info = nodeInfo[target]
    return info && info.generation === networkNodes.get(target)?.generation ? info : undefined
  }

  const nodeNumber = Number(node.trim())
  const infoStatus = infoFor(nodeNumber)?.status
  const nodeGeneration = networkNodes.get(nodeNumber)?.generation
  const currentDictionary = dictionary?.node === nodeNumber && dictionary.generation === nodeGeneration ? dictionary : null
  const entries = useMemo(() => mergeDictionary(currentDictionary?.entries), [currentDictionary])
  const visibleMappings = useMemo(() => mappings.filter((mapping) => mapping.node === nodeNumber &&
    mapping.generation === nodeGeneration && mapping.direction === direction), [mappings, nodeNumber, nodeGeneration, direction])
  const pdoNumber = Number(pdo)
  const expected = expectedResponse.map((item): ExpectedDevice => {
    const current = networkNodes.get(item.node)
    if (!current || item.status === 'missing' ||
      (item.generation === current.generation && item.online === current.online)) return item
    return { ...item, online: current.online, status: current.online ? 'unknown' : 'offline',
      actualVendorId: undefined, actualProductCode: undefined }
  })
  const expectedByNode = new Map(expected.map((item) => [item.node, item]))
  const object = entries.find((entry) => entry.index === Number(index) && entry.subindex === Number(subindex))
  const readAllowed = object?.access !== 'wo'
  const currentKey = `${nodeNumber}:${nodeGeneration}:${Number(index)}:${Number(subindex)}`
  // 设备明确说过“对象不存在”的条目，不再允许写。
  const missingObject = unsupported.has(currentKey)
  const writeAllowed = object?.access !== 'ro' && object?.access !== 'const' && !missingObject
  const parsedIndex = Number(index)
  const parsedSubindex = Number(subindex)
  const targetAddress = Number.isInteger(parsedIndex) && parsedIndex >= 0 && parsedIndex <= 0xffff &&
    Number.isInteger(parsedSubindex) && parsedSubindex >= 0 && parsedSubindex <= 0xff
    ? objectAddress(parsedIndex, parsedSubindex) : `${index}:${subindex}`
  const sdoWaiting = busy && sdoOperation !== null && !mappingPending && nmtPending === null

  function clearObjectResult() {
    setWriteText('')
    setValue(null)
    setWritten('')
    setError('')
    setSdoOperation(null)
  }

  function editAddress(update: (value: string) => void, value: string) {
    update(value)
    setDataType('')
    clearObjectResult()
  }

  function selectNode(target: number) {
    editAddress(setNode, `0x${hex(target)}`)
    setMappingError('')
  }

  function selectObject(entry: ObjectEntry) {
    setIndex(`0x${hex(entry.index, 4)}`)
    setSubindex(String(entry.subindex))
    setDataType(TYPES.some(([code]) => code === entry.dataType) ? String(entry.dataType) : '')
    clearObjectResult()
    window.requestAnimationFrame(() => {
      sdoEditor.current?.focus({ preventScroll: true })
      sdoEditor.current?.scrollIntoView({ block: 'nearest' })
    })
  }

  useEffect(() => {
    const controller = new AbortController()
    let timer: number | undefined
    async function poll() {
      try {
        const response = await fetch('/api/canopen/network', { cache: 'no-store', signal: controller.signal })
        if (!response.ok) throw new Error(`读取网络状态失败（HTTP ${response.status}）`)
        const data = await response.json() as Network
        if (!controller.signal.aborted) {
          setNetwork(data)
          setNetworkError('')
        }
      } catch (err) {
        if (!controller.signal.aborted) {
          setNetwork(null)
          setNetworkError(err instanceof Error ? err.message : String(err))
        }
      } finally {
        if (!controller.signal.aborted) timer = window.setTimeout(poll, 750)
      }
    }
    void poll()
    return () => {
      controller.abort()
      window.clearTimeout(timer)
    }
  }, [])

  // 逐个节点读设备信息；同一时刻只发一个 SDO，避免互相抢锁。
  useEffect(() => {
    if (!canInterface || busy || !network || fetching.current) return
    const target = network.nodes.find((item) => item.online && item.state !== '启动' &&
      nodeInfo[item.node]?.generation !== item.generation)
    if (!target) return
    const { node, generation } = target
    fetching.current = true
    setNodeInfo((current) => ({ ...current, [node]: { generation, status: 'loading' } }))
    void (async () => {
      try {
        const data = await request<NodeInfo>('/api/canopen/node/info', { node })
        if (data.generation !== generation) throw new Error('节点已重启或重新上线')
        setNodeInfo((current) => ({ ...current, [node]: { generation, status: 'ok', data } }))
      } catch (cause) {
        setNodeInfo((current) => ({
          ...current,
          [node]: { generation, status: 'error', message: cause instanceof Error ? cause.message : String(cause) },
        }))
      } finally {
        fetching.current = false
      }
    })()
  }, [network, canInterface, busy, nodeInfo])

  async function refreshDictionary() {
    const requestId = ++dictionaryRequest.current
    setDictionaryError('')
    if (!canInterface || !(nodeNumber >= 1 && nodeNumber <= 127)) {
      setDictionary(null)
      return
    }
    setDictionaryNotice('')
    try {
      const response = await fetch(`/api/canopen/node/dictionary?node=${nodeNumber}`, { cache: 'no-store' })
      if (!response.ok) throw new Error(await response.text())
      const next = await response.json() as DictionaryView
      if (requestId === dictionaryRequest.current) setDictionary({ ...next, node: nodeNumber, generation: nodeGeneration })
    } catch (cause) {
      if (requestId !== dictionaryRequest.current) return
      setDictionary(null)
      setDictionaryError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  // 节点切换、接口切换，或节点身份读取完成（可能刚自动绑定设备）后重新取字典。
  useEffect(() => {
    void refreshDictionary()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nodeNumber, canInterface, infoStatus, nodeGeneration, revision])

  // 模板设备状态：档案是否存在、节点是否在线、身份是否匹配。
  async function refreshExpected() {
    try {
      const response = await fetch('/api/project/devices/status', { cache: 'no-store' })
      if (!response.ok) throw new Error(await response.text())
      const data = await response.json() as DeviceStatusView
      setExpected(data.devices)
      setExpectedError('')
    } catch (cause) {
      setExpectedError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  async function confirmExpected(node: number, confirmed: boolean) {
    await run(async () => {
      const response = await fetch('/api/devices/confirm', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node, confirmed }),
      })
      if (!response.ok) throw new Error(await response.text())
      await refreshExpected()
    })
  }

  useEffect(() => {
    let closed = false
    let timer: number | undefined
    async function tick() {
      if (!closed) await refreshExpected()
      if (!closed) timer = window.setTimeout(tick, 2000)
    }
    void tick()
    return () => {
      closed = true
      window.clearTimeout(timer)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  async function updateDictionary(file: File) {
    if (file.size > 4 * 1024 * 1024) {
      setDictionaryError('EDS 文件大小需在 4 MiB 以内')
      return
    }
    let text: string
    try {
      const buffer = await file.arrayBuffer()
      try {
        text = new TextDecoder('utf-8', { fatal: true }).decode(buffer)
      } catch {
        text = new TextDecoder('windows-1252').decode(buffer)
      }
    } catch (cause) {
      setDictionaryError(cause instanceof Error ? cause.message : String(cause))
      return
    }
    await run(async () => {
      const response = await fetch('/api/devices/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ filename: file.name, eds: text, node: nodeNumber }),
      })
      if (!response.ok) throw new Error(await response.text())
      const device = await response.json() as { name: string }
      await refreshDictionary()
      setDictionaryNotice(`已更新设备「${device.name}」的 EDS`)
    }, undefined, setDictionaryError)
  }

  async function unbindDictionary() {
    await run(async () => {
      const response = await fetch('/api/devices/unbind', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: nodeNumber }),
      })
      if (!response.ok) throw new Error(await response.text())
      await refreshDictionary()
      setDictionaryNotice('已解除该节点的设备绑定')
    }, undefined, setDictionaryError)
  }

  async function run(action: (id: number) => Promise<void>, key?: string, reportError = setError) {
    setBusy(true)
    reportError('')
    try {
      await action(parseField(node, 127, '节点 ID'))
      if (key) {
        setUnsupported((current) => {
          if (!current.has(key)) return current
          const next = new Set(current)
          next.delete(key)
          return next
        })
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      if (key && /06020000/i.test(message)) {
        setUnsupported((current) => new Set(current).add(key))
      }
      reportError(message)
    } finally {
      setBusy(false)
    }
  }

  async function executeNmt(event: FormEvent<HTMLFormElement>, target: number) {
    event.preventDefault()
    if (!canInterface || revision === undefined || busy) return
    const command = Number(new FormData(event.currentTarget).get('nmtCommand'))
    if (!NMT_MODES.some(([code]) => code === command)) return
    const label = nmtLabel(command)
    if (!window.confirm(`${canInterface} · 节点 0x${hex(target)} · ${label}？`)) return
    setBusy(true)
    setNmtPending(target)
    setNmtResult(null)
    try {
      const result = await request<{ message: string }>('/api/canopen/nmt', {
        node: target, command, revision, confirmed: true,
      })
      setNmtResult({ text: `${label} · ${result.message}`, error: false })
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      setNmtResult({ text: `节点 0x${hex(target)} · ${label} · ${message}`, error: true })
    } finally {
      setNmtPending(null)
      setBusy(false)
    }
  }

  function readObject(event: FormEvent) {
    event.preventDefault()
    if (!readAllowed || !canInterface) return
    setSdoOperation('read')
    setValue(null)
    setWritten('')
    void run(async (id) => {
      const idx = parseField(index, 65535, 'Index')
      const sub = parseField(subindex, 255, 'Subindex')
      const result = await request<ReadResult>('/api/canopen/sdo/read', {
        node: id, index: idx, subindex: sub, dataType: dataType ? Number(dataType) : null,
      })
      setValue({ ...result, address: objectAddress(idx, sub), node: id })
    }, currentKey)
  }

  function writeObject() {
    if (!writeAllowed || !writeText.trim() || !canInterface || revision === undefined) return
    setSdoOperation('write')
    setValue(null)
    setWritten('')
    void run(async (id) => {
      const idx = parseField(index, 65535, 'Index')
      const sub = parseField(subindex, 255, 'Subindex')
      const address = objectAddress(idx, sub)
      const typeName = TYPES.find(([code]) => code === Number(dataType))?.[1] ?? '十六进制字节'
      if (!window.confirm(`${canInterface} · 节点 0x${hex(id)} · 写入 ${address}\n${typeName}：${writeText.trim()}`)) return
      const response = await fetch('/api/canopen/sdo/write', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: id, index: idx, subindex: sub, dataType: dataType ? Number(dataType) : null,
          value: writeText, revision, confirmed: true }),
      })
      if (!response.ok) throw new Error(await response.text())
      setWritten(`节点 0x${hex(id)} · ${address} · 设备已确认写入`)
    }, currentKey)
  }

  async function saveNote(target: number) {
    if (!noteEdit || noteEdit.node !== target || savingNote.current) return
    savingNote.current = true
    setNoteBusy(true)
    setError('')
    setSdoOperation(null)
    try {
      const response = await fetch('/api/canopen/node/note', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node: target, note: noteEdit.text }),
      })
      if (!response.ok) throw new Error(await response.text())
      setNoteEdit(null)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      savingNote.current = false
      setNoteBusy(false)
    }
  }

  function editNote(target: number, text: string) {
    cancelNote.current = false
    setNoteEdit({ node: target, text })
  }

  function retryInfo(target: number) {
    setNodeInfo((current) => {
      const next = { ...current }
      delete next[target]
      return next
    })
  }

  // 设备描述优先用设备自己上报的 0x1008；没有就退回 EDS 的 ProductName/文件名。
  async function saveToLibrary(target: number) {
    const state = infoFor(target)
    if (state?.status !== 'ok') return
    const info = state.data
    const name = window.prompt('设备名称（保存到设备库）', info.name || `节点 0x${hex(target)}`)
    if (!name?.trim()) return
    await run(async () => {
      const response = await fetch('/api/devices', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          name: name.trim(),
          deviceType: info.deviceType ?? undefined,
          node: target,
          interface: canInterface,
          generation: info.generation,
        }),
      })
      if (!response.ok) throw new Error(await response.text())
      // 重新读取节点信息，让设备库名称显示出来。
      retryInfo(target)
      if (target === nodeNumber) await refreshDictionary()
      setDictionaryNotice(`已把设备「${name.trim()}」保存到设备库`)
    })
  }

  function nodeDescription(target: number) {
    const state = infoFor(target)
    if (!state) return <span className="hint">等待读取…</span>
    if (state.status === 'loading') return <span className="hint">读取中…</span>
    if (state.status === 'error') {
      return (
        <span className="hint" title={state.message}>
          读取失败{' '}
          <button type="button" disabled={busy} onClick={() => retryInfo(target)}>重试</button>
        </span>
      )
    }
    const info = state.data
    const title = info.name || info.deviceName || ''
    const expectedItem = expectedByNode.get(target)
    const identity = [
      info.deviceType != null ? `类型 0x${hex(info.deviceType, 8)}` : '',
      info.vendorId != null ? `厂商 0x${hex(info.vendorId, 8)}` : '',
      info.productCode != null ? `产品 0x${hex(info.productCode, 8)}` : '',
    ].filter(Boolean).join(' · ')
    return (
      <div className="node-description" title={info.errors.join('；')}>
        <div>{title || '没有描述'}</div>
        {identity && <div className="hint">{identity}</div>}
        {expectedItem && (
          <div className={`device-status status-${expectedItem.status}`}>
            {statusLabel(expectedItem.status)}
          </div>
        )}
        {!info.deviceName && (
          <button type="button" className="link-button" disabled={busy}
            onClick={() => void saveToLibrary(target)}>
            存入设备库
          </button>
        )}
      </div>
    )
  }

  async function runMapping(action: (node: number) => Promise<void>) {
    setMappings([])
    setMappingPending(true)
    await run(action, undefined, setMappingError)
    setMappingPending(false)
  }

  function readMapping() {
    void runMapping(async (id) => {
      const result = await request<PdoMapping>(`/api/canopen/${direction}`, { node: id, pdo: pdoNumber })
      setMappings([{ ...result, node: id, pdo: pdoNumber, direction, generation: nodeGeneration }])
    })
  }

  function readAllMappings() {
    void runMapping(async (id) => {
      const result = await request<MappingSet>(`/api/canopen/${direction}/all`, { node: id })
      // 只展示读回来的通道；设备没实现的 PDO 不占位置。
      const found = result.results.flatMap((item) => item.mapping
        ? [{ ...item.mapping, node: result.node, pdo: item.pdo, direction: result.direction, generation: nodeGeneration }]
        : [])
      setMappings(found)
      if (found.length === 0) setMappingError(`没有读到 ${direction.toUpperCase()}1–4 的任何映射`)
    })
  }

  const filter = nodeFilter.trim().toLowerCase()
  const nodes = (network?.nodes ?? []).filter((item) => {
    if (!filter) return true
    const infoState = infoFor(item.node)
    const info = infoState?.status === 'ok' ? infoState.data : undefined
    const text = [
      `0x${hex(item.node)}`,
      String(item.node),
      item.state,
      item.note ?? '',
      info?.name ?? '',
      info?.deviceName ?? '',
      info?.vendorId != null ? hex(info.vendorId, 8) : '',
      info?.productCode != null ? hex(info.productCode, 8) : '',
    ].join(' ').toLowerCase()
    return text.includes(filter)
  })
  // 模板期望、但总线上没有心跳的节点：补进节点监视表，操作列禁用。
  const offlineExpected = expected.filter((item) => {
    if ((network?.nodes ?? []).some((node) => node.node === item.node)) return false
    if (!filter) return true
    const text = [
      `0x${hex(item.node)}`,
      String(item.node),
      item.deviceName ?? '',
      item.device,
      item.note,
      statusLabel(item.status),
    ].join(' ').toLowerCase()
    return text.includes(filter)
  })
  const selectedOnline = network?.nodes.some(
    (item) => item.node === nodeNumber && item.online
  ) ?? false
  const extraCount = (network?.nodes ?? []).filter(
    (item) => !expectedByNode.has(item.node)
  ).length

  return (
    <div className="diagnostics">
      <section className="panel">
        <div className="panel-head">
          <h2>节点监视</h2>
          {network && <span className="hint">心跳超时 {network.heartbeatTimeoutMs} ms</span>}
        </div>
        <div className="project-actions">
          <label>筛选节点
            <input className="node-filter" type="search" value={nodeFilter} placeholder="ID / 描述"
              onChange={(event) => setNodeFilter(event.target.value)} />
          </label>
          <span className="hint">点击节点编号，切换下方对象字典、SDO 和 PDO 的目标节点</span>
        </div>
        {networkError && <p role="alert">{networkError}</p>}
        {network && network.nodes.length === 0 && expected.length === 0 && <p>等待节点心跳…</p>}
        {network && (network.nodes.length > 0 || expected.length > 0) &&
          nodes.length === 0 && offlineExpected.length === 0 && <p>没有匹配的节点。</p>}
        {(nodes.length > 0 || offlineExpected.length > 0) && (
          <table>
            <thead>
              <tr>
                <th>节点</th><th>设备描述</th><th>备注</th><th>NMT 状态</th><th>心跳</th>
                <th className="heartbeat-period">周期</th><th>NMT 操作</th>
              </tr>
            </thead>
            <tbody>{nodes.map((item) => (
              <tr key={item.node} className={nodeNumber === item.node ? 'selected' : ''}>
                <td>
                  <button type="button" aria-pressed={nodeNumber === item.node} disabled={busy}
                    onClick={() => selectNode(item.node)}>0x{hex(item.node)}</button>
                </td>
                <td className="node-info">
                  {nodeDescription(item.node)}
                  {!expectedByNode.has(item.node) && <span className="device-tag">模板外</span>}
                </td>
                <td className="node-note">
                  {noteEdit?.node === item.node ? (
                    <input className="note-input" autoFocus value={noteEdit.text} disabled={noteBusy}
                      placeholder="Enter 保存 · Esc 取消"
                      onChange={(event) => setNoteEdit({ node: item.node, text: event.target.value })}
                      onFocus={(event) => event.currentTarget.select()}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter') {
                          event.preventDefault()
                          void saveNote(item.node)
                        }
                        if (event.key === 'Escape') {
                          event.preventDefault()
                          cancelNote.current = true
                          setNoteEdit(null)
                        }
                      }}
                      onBlur={() => {
                        if (cancelNote.current) {
                          cancelNote.current = false
                          return
                        }
                        void saveNote(item.node)
                      }} />
                  ) : (
                    <span className="note-view" role="button" tabIndex={0} title="点击编辑备注"
                      onClick={() => editNote(item.node, item.note ?? '')}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter' || event.key === ' ') {
                          event.preventDefault()
                          editNote(item.node, item.note ?? '')
                        }
                      }}>
                      {item.note ? <span className="note-text">{item.note}</span> : <span className="hint">添加备注</span>}
                      <svg className="note-pencil" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                        <path d="M11.4 2.6l2 2L5.2 12.8H3.2v-2l8.2-8.2z"
                          stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
                      </svg>
                    </span>
                  )}
                </td>
                <td>{item.state}</td><td>{item.online ? '在线' : '超时'}</td>
                <td className="heartbeat-period"
                  title={item.periodMs ? `${item.periodMs} ms` : '尚未收到第二个心跳'}>
                  {item.periodMs ? formatPeriod(item.periodMs) : '—'}
                </td>
                <td>
                  <form className="project-actions" onSubmit={(event) => void executeNmt(event, item.node)}>
                    <select name="nmtCommand" aria-label={`节点 0x${hex(item.node)} 的 NMT 操作`} required defaultValue="" disabled={busy || !canInterface}>
                      <option value="" disabled>选择操作</option>
                      {NMT_MODES.map(([code, label]) => <option value={code} key={code}>{label}</option>)}
                    </select>
                    <button type="submit" disabled={busy || !canInterface}>执行 NMT</button>
                  </form>
                </td>
              </tr>
            ))}
            {offlineExpected.map((item) => (
              <tr key={`expected-${item.node}`} className={nodeNumber === item.node ? 'selected' : ''}>
                <td>
                  <button type="button" aria-pressed={nodeNumber === item.node} disabled={busy}
                    onClick={() => selectNode(item.node)}>0x{hex(item.node)}</button>
                </td>
                <td className="node-info">
                  <div>{item.deviceName ?? item.device}</div>
                  <div className={`device-status status-${item.status}`}>{statusLabel(item.status)}</div>
                </td>
                <td className="node-note" title="来自模板的备注">{item.note || '—'}</td>
                <td>—</td><td>未连接</td><td className="heartbeat-period">—</td>
                <td><span className="hint">未上线，不可操作</span></td>
              </tr>
            ))}</tbody>
          </table>
        )}
        {nmtPending !== null && <p role="status">等待节点 0x{hex(nmtPending)} 的心跳…</p>}
        {nmtResult && <p role={nmtResult.error ? 'alert' : 'status'}>{nmtResult.text}</p>}
      </section>

      <section className="panel">
        <div className="panel-head">
          <h2>模板设备状态</h2>
          <span className="hint">当前工程 devices 段</span>
        </div>
        {expectedError && <p role="alert">{expectedError}</p>}
        {!expectedError && expected.length === 0 && <p className="hint">当前工程没有指定设备。</p>}
        {extraCount > 0 && (
          <p className="hint">总线上另有 {extraCount} 个模板外设备，可在上方节点监视里查看。</p>
        )}
        {expected.length > 0 && (
          <table>
            <thead><tr><th>节点</th><th>设备</th><th>状态</th><th>说明</th><th>备注</th><th>操作</th></tr></thead>
            <tbody>{expected.map((item) => (
              <tr key={item.node}>
                <td>0x{hex(item.node)}</td>
                <td>{item.deviceName ?? item.device}</td>
                <td><span className={`device-status status-${item.status}`}>{statusLabel(item.status)}</span></td>
                <td className="hint">{statusDetail(item)}</td>
                <td>{item.note || '—'}</td>
                <td>
                  {item.status === 'unknown' && item.boundDevice === item.device && (
                    <button type="button" className="link-button" disabled={busy}
                      onClick={() => void confirmExpected(item.node, true)}>标记已确认</button>
                  )}
                  {item.status === 'confirmed' && (
                    <button type="button" className="link-button" disabled={busy}
                      onClick={() => void confirmExpected(item.node, false)}>取消确认</button>
                  )}
                </td>
              </tr>
            ))}</tbody>
          </table>
        )}
      </section>

      <section className="panel diagnostics-sdo-panel">
        <div className="panel-head">
          <h2>对象字典与节点操作</h2>
          {nodeNumber >= 1 && nodeNumber <= 127 && <span className="hint">节点 <code>0x{hex(nodeNumber)}</code></span>}
        </div>
        {network && nodeNumber >= 1 && nodeNumber <= 127 && !selectedOnline && (
          <p className="hint">当前节点没有心跳；如果它没挂在总线上，SDO/PDO 操作会超时。</p>
        )}
        <div className="diagnostics-sdo-layout">
          <ObjectDictionary
            entries={entries}
            device={currentDictionary?.device ?? null}
            busy={busy}
            importEnabled={canInterface !== null && nodeNumber >= 1 && nodeNumber <= 127}
            error={dictionaryError || undefined}
            notice={dictionaryNotice || currentDictionary?.error || undefined}
            selected={object}
            onUpdate={(file) => void updateDictionary(file)}
            onUnbind={() => void unbindDictionary()}
            onPick={selectObject} />
          <div className="diagnostics-tool-stack">
          <section ref={sdoEditor} tabIndex={-1} className="sdo-editor" aria-labelledby="sdo-editor-heading">
            <h3 id="sdo-editor-heading">SDO 读写</h3>
            <p className="sdo-selected-object">
              <strong>{object?.name ?? '自定义索引'}</strong>
              <code>{targetAddress}</code>
              <span className="object-access">{object ? accessLabel(object.access) : '自定义'}</span>
            </p>
            <form id="sdo-read-form" className="sdo-address-fields" onSubmit={readObject}>
              <label>索引 <input value={index} onChange={(event) => editAddress(setIndex, event.target.value)} disabled={busy} /></label>
              <label>子索引 <input value={subindex} onChange={(event) => editAddress(setSubindex, event.target.value)} disabled={busy} /></label>
              <label>数据类型 <select value={dataType} onChange={(event) => { setDataType(event.target.value); clearObjectResult() }} disabled={busy}>
                <option value="">原始字节</option>
                {TYPES.map(([code, name]) => <option key={code} value={code}>{name}</option>)}
              </select></label>
            </form>
            <label className="sdo-write-field">写入值
              <input className="sdo-write-value" value={writeText} disabled={busy || !writeAllowed}
                placeholder={dataType ? '按所选类型填写' : '例如 96 00'}
                onChange={(event) => setWriteText(event.target.value)} />
            </label>
            <div className="sdo-actions">
              <ActionButton type="submit" form="sdo-read-form" tone="primary"
                disabled={busy || !canInterface || !readAllowed}>读取 SDO</ActionButton>
              <ActionButton disabled={busy || !canInterface || !writeAllowed || !writeText.trim()}
                onClick={writeObject}>写入 SDO</ActionButton>
            </div>
          </section>
          <div className="sdo-response-slot" aria-live="polite">
            <div className="sdo-result">
              {missingObject && (
                <p className="hint">
                  设备对象字典中没有 {objectAddress(Number(index), Number(subindex))}
                  （SDO abort 0x06020000），已禁止写入。
                </p>
              )}
              {sdoWaiting && (
                <p role="status"><strong>{sdoOperation === 'read' ? 'SDO读取' : 'SDO写入'}：</strong>等待设备应答…</p>
              )}
              {error && <p role="alert">
                {sdoOperation && <strong>{sdoOperation === 'read' ? 'SDO读取' : 'SDO写入'}：</strong>}{error}
              </p>}
              {written && <p role="status"><strong>SDO写入：</strong>{written}</p>}
              {value && <div className="sdo-response-value" role="status">
                <strong>SDO读取：</strong>
                <span className="hint">节点 0x{hex(value.node)} · {value.address}</span>
                <code>{bytes(value.raw)}</code>
                {value.value !== null && <strong>{value.value}</strong>}
              </div>}
              {!missingObject && !sdoWaiting && !error && !written && !value && <p role="status">SDO：待读写</p>}
            </div>
          </div>
          <section className="pdo-editor" aria-labelledby="pdo-editor-heading">
            <div className="pdo-editor-head">
              <h3 id="pdo-editor-heading">PDO 映射</h3>
              {nodeNumber >= 1 && nodeNumber <= 127 && <span className="hint">节点 <code>0x{hex(nodeNumber)}</code></span>}
            </div>
            <div className="pdo-mapping-fields">
              <label>方向 <select value={direction} onChange={(event) => setDirection(event.target.value as 'tpdo' | 'rpdo')} disabled={busy}>
                <option value="tpdo">TPDO</option><option value="rpdo">RPDO</option>
              </select></label>
              <label>PDO 编号 <input type="number" min="1" max="512" step="1"
                value={pdo} onChange={(event) => setPdo(event.target.value)} disabled={busy} /></label>
            </div>
            <div className="pdo-actions">
              <ActionButton tone="primary" disabled={busy || !canInterface || !Number.isInteger(pdoNumber) || pdoNumber < 1 || pdoNumber > 512}
                onClick={readMapping}>读取映射</ActionButton>
              <ActionButton disabled={busy || !canInterface} onClick={readAllMappings}>
                读取全部 {direction.toUpperCase()}1–4
              </ActionButton>
            </div>
            {mappingPending && <p role="status">等待读取 PDO 映射…</p>}
            {mappingError && <p role="alert">{mappingError}</p>}
          </section>
          </div>
        </div>
        {visibleMappings.length > 0 && (
          <section className="pdo-results" aria-labelledby="pdo-results-heading">
            <div className="pdo-editor-head">
              <h3 id="pdo-results-heading">PDO 映射结果</h3>
              {nodeNumber >= 1 && nodeNumber <= 127 && <span className="hint">节点 <code>0x{hex(nodeNumber)}</code></span>}
            </div>
            <PdoMappings mappings={visibleMappings} revision={revision} entries={entries} project={project} onBind={onBind} />
          </section>
        )}
      </section>

      <CanControls key={`${nodeNumber}:${nodeGeneration}`} canInterface={canInterface} revision={revision}
        node={nodeNumber} operational={selectedOnline && networkNodes.get(nodeNumber)?.state === '运行'}
        busy={busy} setBusy={setBusy} />

      <section className="panel">
        <div className="panel-head"><h2>EMCY 事件</h2></div>
        {network && network.emergencies.length === 0 && <p>暂无 EMCY 事件。</p>}
        {!!network?.emergencies.length && (
          <table>
            <thead><tr><th>时间</th><th>节点</th><th>错误码</th><th>错误寄存器</th><th>厂商数据</th></tr></thead>
            <tbody>{network.emergencies.map((event, i) => <tr key={`${event.timeMs}-${i}`}>
              <td>{new Date(event.timeMs).toLocaleTimeString()}</td><td>0x{hex(event.node)}</td>
              <td>0x{hex(event.code, 4)}</td><td>0x{hex(event.register)}</td><td>{bytes(event.vendor)}</td>
            </tr>)}</tbody>
          </table>
        )}
      </section>
    </div>
  )
}
