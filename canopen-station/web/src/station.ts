import { useEffect, useRef, useState } from 'react'
import type { Batch, Hello, ServerMessage, Stats } from './bindings'

// ── 与 station-core 的协议类型 ────────────────────────────────────────────
// 全部来自 ts-rs 生成的 `web/src/bindings/`，由 Rust 结构体单一来源生成：
//   cargo test -p station-protocol
// 禁止在这里手写协议字段——改了 Rust 就重新生成，两边不会漂移。

// 旧名字保留成别名，调用方不必每个文件都改。
export type {
  Batch,
  Hello,
  ServerMessage,
  SignalMeta,
  Stats,
  ChartDefinition,
  CommandDefinition as ProjectCommand,
  DerivedOperand,
  DerivedSignal,
  ProjectConfig as Project,
  SignalAddress as FieldBinding,
  SignalDefinition,
  SignalSource,
  StatusAggregate as Aggregate,
  StatusCardDefinition,
  ValueMapping,
} from './bindings'

export type ConnState = 'connecting' | 'open' | 'reconnecting'

export interface StationSnapshot {
  state: ConnState
  hello: Hello | null
  stats: Stats | null
  latest: Batch | null
  /** x 轴：相对当前连接首个快照的秒 */
  xs: number[]
  /** 每路一个数组，与 hello.signals 顺序对应 */
  ys: (number | null)[][]
  error: string | null
  /** 重连次数，用来提示链路不稳 */
  reconnects: number
  /** 本次 WebSocket 建连的本地时间；切换工程不会重置，重连才会。 */
  connectedAt: number | null
}

/**
 * 后端地址解析。
 *
 * 刻意**不引入任何 Tauri API**：前端只认 HTTP/WS 地址，
 * 这样以后套 Tauri 壳时一行都不用改（迁移指南 §1 的纪律）。
 * 开发时走 Vite 代理（同源）；部署时由 core 直接托管静态资源，同样同源。
 */
export function stationWsUrl(): string {
  const override = import.meta.env.VITE_STATION_URL as string | undefined
  if (override && override.trim()) {
    const base = override.trim().replace(/\/$/, '')
    return `${base.replace(/^http/, 'ws')}/ws`
  }
  const proto = location.protocol === 'https:' ? 'wss' : 'ws'
  return `${proto}://${location.host}/ws`
}

const EMPTY: StationSnapshot = {
  state: 'connecting',
  hello: null,
  stats: null,
  latest: null,
  xs: [],
  ys: [],
  error: null,
  reconnects: 0,
  connectedAt: null,
}

/**
 * 订阅 station-core 的实时流。
 *
 * 只保留最近 windowSeconds 秒的滚动窗口——不然跑一小时浏览器会吃掉几 GB。
 * 断线自动重连（指数退避，上限 8 秒），车间网络不稳时这是必须的。
 */
export function useStation(windowSeconds = 60): StationSnapshot {
  const [snapshot, setSnapshot] = useState<StationSnapshot>(EMPTY)
  // 高频写入放 ref 里，只在需要渲染时拷贝出去。
  const buf = useRef({ xs: [] as number[], ys: [] as (number | null)[][], t0: undefined as number | undefined })
  const reconnects = useRef(0)

  useEffect(() => {
    let closed = false
    let ws: WebSocket | null = null
    let timer: number | undefined
    let backoff = 500
    let revision: number | undefined
    // 上限按最高推送频率 240Hz 估，实际窗口长度由裁剪逻辑保证。
    const maxPoints = Math.max(60, Math.round(windowSeconds * 240))

    const connect = () => {
      if (closed) return
      revision = undefined
      ws = new WebSocket(stationWsUrl())

      ws.onopen = () => {
        backoff = 500
        setSnapshot((s) => ({ ...s, state: 'open', error: null, connectedAt: Date.now() }))
      }

      ws.onmessage = (event) => {
        let msg: ServerMessage
        try {
          msg = JSON.parse(String(event.data)) as ServerMessage
        } catch {
          return // 一条坏消息不该弄挂整个界面
        }

        if (msg.t === 'hello') {
          revision = msg.revision
          buf.current = { xs: [], ys: msg.signals.map(() => []), t0: undefined }
          setSnapshot((s) => ({ ...s, hello: msg, stats: null, latest: null, xs: [], ys: [] }))
          return
        }
        if (revision === undefined || msg.revision !== revision) return
        if (msg.t === 'stats') {
          setSnapshot((s) => ({ ...s, stats: msg }))
          return
        }
        if (msg.t !== 'batch') return

        const b = buf.current
        if (b.ys.length === 0) return // 还没收到 hello，通道数未知
        b.t0 ??= msg.timeMs
        const x = (msg.timeMs - b.t0) / 1000
        if (b.xs.length > 0 && x <= b.xs[b.xs.length - 1]) return
        b.xs.push(x)
        for (let i = 0; i < b.ys.length; i += 1) {
          const v = msg.values[i]
          b.ys[i].push(v === undefined ? null : v)
        }
        const first = b.xs.findIndex((time) => time >= x - windowSeconds)
        const drop = Math.max(first, b.xs.length - maxPoints)
        if (drop > 0) {
          b.xs.splice(0, drop)
          for (const row of b.ys) row.splice(0, drop)
        }
        setSnapshot((s) => ({ ...s, latest: msg, xs: b.xs.slice(), ys: b.ys.map((row) => row.slice()) }))
      }

      ws.onerror = () => {
        setSnapshot((s) => ({ ...s, error: '连接出错', state: 'reconnecting' }))
      }

      ws.onclose = () => {
        if (closed) return
        reconnects.current += 1
        setSnapshot((s) => ({
          ...s,
          state: 'reconnecting',
          error: '与采集服务断开，正在重连',
          reconnects: reconnects.current,
        }))
        timer = window.setTimeout(connect, backoff)
        backoff = Math.min(backoff * 2, 8000)
      }
    }

    connect()

    return () => {
      closed = true
      if (timer !== undefined) window.clearTimeout(timer)
      ws?.close()
    }
  }, [windowSeconds])

  return snapshot
}
