import { useEffect, useState } from 'react'

export interface SerialPortEntry {
  path: string
  description: string
}

export interface SerialStatus {
  port: string | null
  baud: number | null
  connected: boolean
  editable: boolean
  ports: SerialPortEntry[]
}

/**
 * 轮询控制台 UART 状态。
 *
 * 串口连接可以随时从「通信配置」改变，没有单独的推送通道；
 * 2 秒一次的轮询足够，且服务未响应时保留上一次状态，不闪断。
 */
export function useSerialStatus(pollMs = 2000): SerialStatus | null {
  const [status, setStatus] = useState<SerialStatus | null>(null)

  useEffect(() => {
    let closed = false
    let timer: number | undefined
    async function tick() {
      try {
        const response = await fetch('/api/serial', { cache: 'no-store' })
        if (response.ok && !closed) setStatus(await response.json() as SerialStatus)
      } catch {
        // 服务重启期间保持上一次状态，避免快捷指令按钮无谓地闪成禁用。
      } finally {
        if (!closed) timer = window.setTimeout(tick, pollMs)
      }
    }
    void tick()
    return () => {
      closed = true
      window.clearTimeout(timer)
    }
  }, [pollMs])

  return status
}
