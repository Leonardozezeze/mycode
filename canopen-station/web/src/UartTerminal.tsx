import { useEffect, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import { ActionButton } from './Controls'
import { useSerialStatus } from './serial'

const ENTER = { CR: '\r', LF: '\n', CRLF: '\r\n' } as const
const BACKSPACE = { DEL: 0x7f, BS: 0x08 } as const
const CHUNK_BYTES = 4096
const MAX_PENDING_BYTES = 64 * 1024

type TerminalStatus = { type: 'status'; connected: boolean; port: string | null; baud: number | null; error: string | null; historyBytes?: number }
type TerminalMessage = TerminalStatus | { type: 'error'; message: string }

function preference<T extends string>(key: string, values: Record<T, unknown>, fallback: T): T {
  try {
    const value = localStorage.getItem(`uart-terminal.${key}`)
    if (value && Object.hasOwn(values, value)) return value as T
  } catch {
    // Private browsing can disable storage.
  }
  return fallback
}

function savePreference(key: string, value: string) {
  try { localStorage.setItem(`uart-terminal.${key}`, value) } catch { /* Use this session's setting. */ }
}

export default function UartTerminal({ onSettings }: { onSettings: () => void }) {
  const serial = useSerialStatus(5000)
  const editable = serial?.editable === true
  const host = useRef<HTMLDivElement>(null)
  const terminal = useRef<Terminal | null>(null)
  const socket = useRef<WebSocket | null>(null)
  const connected = useRef(false)
  const [status, setStatus] = useState<TerminalStatus | null>(null)
  const [error, setError] = useState('')
  const [enter, setEnter] = useState(() => preference<keyof typeof ENTER>('enter', ENTER, 'CR'))
  const [backspace, setBackspace] = useState(() => preference<keyof typeof BACKSPACE>('backspace', BACKSPACE, 'DEL'))
  const inputMode = useRef({ enter, backspace })

  useEffect(() => {
    const container = host.current
    if (!container) return
    const term = new Terminal({
      scrollback: 2000, convertEol: true, disableStdin: true,
      fontSize: 18, fontFamily: 'ui-monospace, SFMono-Regular, Consolas, monospace',
      cursorStyle: 'bar', theme: { background: '#0c1119', foreground: '#e4e9f0', cursor: '#e4e9f0' },
    })
    const fit = new FitAddon()
    term.loadAddon(fit)
    term.open(container)
    terminal.current = term
    const resize = new ResizeObserver(() => {
      if (container.clientWidth && container.clientHeight) fit.fit()
    })
    resize.observe(container)

    function send(bytes: Uint8Array) {
      const ws = socket.current
      if (!connected.current || ws?.readyState !== WebSocket.OPEN || !bytes.length) return
      if (ws.bufferedAmount + bytes.length > MAX_PENDING_BYTES) {
        setError('待发送内容超过 64 KiB，请分段粘贴。')
        return
      }
      setError('')
      for (let offset = 0; offset < bytes.length; offset += CHUNK_BYTES) {
        ws.send(bytes.slice(offset, offset + CHUNK_BYTES))
      }
    }

    const encoder = new TextEncoder()
    term.onData((text) => send(encoder.encode(text.replace(/\r\n|[\r\n]/g, ENTER[inputMode.current.enter]))))
    term.onBinary((data) => send(Uint8Array.from(data, (character) => character.charCodeAt(0))))
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== 'keydown' || event.isComposing) return true
      const key = event.key.toLowerCase()
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && key === 'c') {
        event.preventDefault()
        if (term.hasSelection()) {
          void navigator.clipboard?.writeText(term.getSelection()).catch(() => setError('浏览器未允许复制。'))
        }
        return false
      }
      // Let the browser deliver a native paste event to the terminal's textarea.
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && key === 'v') return false
      if (!connected.current || event.altKey || event.metaKey) return true
      if (event.ctrlKey && !event.shiftKey && /^[a-z]$/.test(key)) {
        event.preventDefault()
        send(Uint8Array.of(key.charCodeAt(0) - 96))
        return false
      }
      if (event.key === 'Backspace' && !event.ctrlKey) {
        event.preventDefault()
        send(Uint8Array.of(BACKSPACE[inputMode.current.backspace]))
        return false
      }
      return true
    })

    return () => {
      resize.disconnect()
      terminal.current = null
      term.dispose()
    }
  }, [])

  useEffect(() => {
    if (!editable) return
    const term = terminal.current
    if (!term) return
    const screen = term
    let stopped = false
    let timer: number | undefined
    let backoff = 250
    function connect() {
      const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:'
      const ws = new WebSocket(`${scheme}//${location.host}/ws/serial`)
      socket.current = ws
      ws.binaryType = 'arraybuffer'
      let linkReady = false
      let historyBytes = 0

      function enableInput() {
        if (stopped || !linkReady || socket.current !== ws || ws.readyState !== WebSocket.OPEN) return
        connected.current = true
        screen.options.disableStdin = false
      }

      ws.onmessage = (event) => {
        if (stopped) return
        if (event.data instanceof ArrayBuffer) {
          const bytes = new Uint8Array(event.data)
          if (historyBytes > 0) {
            if (bytes.length !== historyBytes) {
              setError('恢复终端输出失败，正在重连。')
              ws.close()
              return
            }
            historyBytes = 0
            // xterm may answer device queries while parsing this data, even without keyboard input.
            screen.write(bytes, enableInput)
          } else {
            screen.write(bytes)
          }
          return
        }
        let message: TerminalMessage
        try { message = JSON.parse(String(event.data)) as TerminalMessage } catch { return }
        if (message.type === 'error') {
          setError(message.message)
          return
        }
        backoff = 250
        setStatus(message)
        setError(message.error ?? '')
        connected.current = false
        screen.options.disableStdin = true
        linkReady = message.connected && message.historyBytes !== undefined
        historyBytes = message.historyBytes ?? 0
        if (message.connected) {
          if (!linkReady) setError('后端版本不支持只读回放，请更新服务后重新连接。')
          // Cancel any partial sequence left by an earlier socket, then reset before replay.
          screen.write(Uint8Array.of(0x18, 0x1b, 0x63), linkReady && historyBytes === 0 ? enableInput : undefined)
        }
      }
      ws.onclose = () => {
        if (stopped) return
        linkReady = false
        connected.current = false
        socket.current = null
        screen.options.disableStdin = true
        setStatus((previous) => previous?.connected ? null : previous)
        timer = window.setTimeout(connect, backoff)
        backoff = Math.min(4000, 2 * backoff)
      }
    }
    connect()
    return () => {
      stopped = true
      connected.current = false
      window.clearTimeout(timer)
      socket.current?.close()
      socket.current = null
      screen.options.disableStdin = true
    }
  }, [editable])

  return (
    <section className="panel uart-terminal">
      <div className="panel-head"><h2>UART 终端</h2></div>
      <div className="project-actions">
        <label>回车 <select value={enter} onChange={(event) => {
          const mode = event.currentTarget.value as keyof typeof ENTER
          inputMode.current.enter = mode
          setEnter(mode)
          savePreference('enter', mode)
        }}>
          {Object.keys(ENTER).map((mode) => <option key={mode}>{mode}</option>)}
        </select></label>
        <label>退格 <select value={backspace} onChange={(event) => {
          const mode = event.currentTarget.value as keyof typeof BACKSPACE
          inputMode.current.backspace = mode
          setBackspace(mode)
          savePreference('backspace', mode)
        }}>
          {Object.keys(BACKSPACE).map((mode) => <option key={mode}>{mode}</option>)}
        </select></label>
        <ActionButton icon="close" onClick={() => terminal.current?.write('\x1b[2J\x1b[H\x1b[3J')}>清屏</ActionButton>
        <ActionButton icon="settings" onClick={onSettings}>通信配置</ActionButton>
      </div>
      <div className="uart-terminal-screen" ref={host} />
      <p className="hint" role="status">{status?.connected ? `${status.port} · ${status.baud?.toLocaleString()} bit/s · 点击终端输入` :
        serial && !editable ? '请通过本机工作台打开终端' : status ? 'UART 未连接，请在「通信配置」选择串口' : '正在连接终端…'}</p>
      {error && <p role="alert">{error}</p>}
    </section>
  )
}
