import { useEffect, useState } from 'react'
import { CanSettings } from './CanSettings'
import { CommandDeck } from './CommandDeck'
import { DeviceLibrary } from './DeviceLibrary'
import { Diagnostics } from './Diagnostics'
import { History } from './History'
import { LogPanel } from './LogPanel'
import { SerialSettings } from './SerialSettings'
import type { Selection } from './TemplateForms'
import { ProjectEditor } from './ProjectEditor'
import { Chart, type CurveSpec } from './Chart'
import { useStation, type Aggregate, type StationSnapshot } from './station'
import { formatDuration } from './time'

// 深底上的可区分色板；曲线多于色板时循环使用。
const PALETTE = [
  '#4aa3ff', '#ffb454', '#5fd38d', '#f26d78',
  '#b48ef2', '#4fd1c5', '#f78fb3', '#a3e635',
]

const STATE_TEXT = {
  connecting: '连接中',
  open: '服务在线',
  reconnecting: '重连中',
} as const

const WINDOW_OPTIONS = [10, 30, 60] as const
const RETAIN_SECONDS = 60

const AGGREGATE_SLOT = { average: 0, min: 1, max: 2, delta: 3 } as const

export function App() {
  const [page, setPage] = useState<'live' | 'history' | 'diagnostics' | 'devices' | 'commands' | 'logs' | 'template' | 'comm'>('live')
  const [templateSelection, setTemplateSelection] = useState<Selection | null>(null)
  const [commandNode, setCommandNode] = useState('0x10')
  const [windowSeconds, setWindowSeconds] = useState<(typeof WINDOW_OPTIONS)[number]>(30)
  // 实时页面默认按可见数据自动贴合 Y 轴；关掉后回到工程模板里的固定量程。
  const [autoY, setAutoY] = useState(true)
  const [measure, setMeasure] = useState(false)
  const { state, hello, stats, latest, xs, ys, error, reconnects, connectedAt } = useStation(RETAIN_SECONDS)
  const [frozen, setFrozen] = useState<Pick<StationSnapshot, 'hello' | 'xs' | 'ys'> | null>(null)
  // 本次连接建立后经过的运行时间，每秒走一格。
  const [runtime, setRuntime] = useState('00:00:00')

  useEffect(() => {
    if (connectedAt == null) {
      setRuntime('00:00:00')
      return
    }
    const tick = () => setRuntime(formatDuration((Date.now() - connectedAt) / 1000))
    tick()
    const timer = window.setInterval(tick, 1000)
    return () => window.clearInterval(timer)
  }, [connectedAt])
  const paused = frozen !== null && frozen.hello === hello
  const displayed = paused ? frozen : { xs, ys }
  const project = hello?.project
  const signals = project?.signals ?? hello?.signals.map((signal) => ({
    ...signal, source: 'canopenTpdo', color: undefined, decimals: 3, visible: true, valueMap: undefined,
  })) ?? []
  const signalSlots = new Map(signals.map((signal, index) => [signal.id, index]))
  const color = (index: number) => signals[index].color || PALETTE[index % PALETTE.length]
  const cards = project?.cards ?? signals.map((signal) => ({
    id: signal.id, signalId: signal.id, title: '', aggregate: 'latest' as Aggregate,
    useValueMap: false, showUnit: true,
  }))
  const charts = project?.charts ?? [{
    id: 'demo', title: '实时波形', signalIds: signals.map((signal) => signal.id),
    visible: true, autoY: true, yMin: 0, yMax: 1,
  }]

  return (
    <div className="app">
      <header className="topbar">
        <div className="title">
          <h1>CANopen 工作台</h1>
          <span className="phase">{project?.name || "链路演示"}</span>
        </div>
        <div className={`badge badge-${state}`}>
          <span className="dot" />
          {STATE_TEXT[state]}
        </div>
      </header>

      <nav className="wave-window" aria-label="工作台视图">
        <button type="button" aria-pressed={page === 'live'} onClick={() => setPage('live')}>实时波形</button>
        <button type="button" aria-pressed={page === 'history'} onClick={() => setPage('history')}>历史回放</button>
        <button type="button" aria-pressed={page === 'diagnostics'} onClick={() => setPage('diagnostics')}>CANopen 控制台</button>
        <button type="button" aria-pressed={page === 'devices'} onClick={() => setPage('devices')}>设备库</button>
        <button type="button" aria-pressed={page === 'commands'} onClick={() => setPage('commands')}>快捷指令</button>
        <button type="button" aria-pressed={page === 'logs'} onClick={() => setPage('logs')}>日志</button>
        <button type="button" aria-pressed={page === 'template'} onClick={() => setPage('template')}>工程模板</button>
        <button type="button" aria-pressed={page === 'comm'} onClick={() => setPage('comm')}>通信配置</button>
      </nav>

      {page === 'comm' && <>
        <CanSettings />
        <SerialSettings />
      </>}
      {page === 'history' && <History />}
      {page === 'diagnostics' && <Diagnostics key={hello?.revision} project={project}
        canInterface={hello?.interface ?? null} revision={hello?.revision}
        node={commandNode} setNode={setCommandNode} onBind={(field) => {
        setTemplateSelection({ kind: 'signal', field })
        setPage('template')
      }} />}
      {page === 'devices' && <DeviceLibrary interfaceName={hello?.interface ?? null} />}
      {page === 'commands' && <CommandDeck key={hello?.revision} hello={hello} connected={state === 'open' && hello?.interface != null}
        node={commandNode} setNode={setCommandNode} />}
      {page === 'logs' && <LogPanel />}
      <div hidden={page !== 'template'}>
        <ProjectEditor active={project} selection={templateSelection} onSelect={setTemplateSelection} />
      </div>

      {page === 'live' && (hello ? (
        <>
          <section className="meta">
            <Meta label="CAN 接口" value={hello.interface ?? '未连接'} />
            {hello.cobId && <Meta label="COB-ID" value={hello.cobId} />}
            <Meta label="推送频率" value={`${hello.pushHz} Hz`} />
            <Meta label="已收帧" value={stats ? String(stats.frames) : '--'} />
            <Meta
              label="实时帧率"
              value={stats ? `${stats.hz.toFixed(1)} Hz` : '--'}
              accent={stats !== null && stats.hz > 0}
            />
            {reconnects > 0 && <Meta label="重连次数" value={String(reconnects)} warn />}
          </section>

          {error && <div className="banner">{error}</div>}

          <section className="cards">
            {cards.map((card) => {
              const index = signalSlots.get(card.signalId)
              if (index === undefined) return null
              const signal = signals[index]
              const current = state === 'open' ? latest?.values[index] : null
              const value = card.aggregate === 'latest' ? current
                : latest?.aggregates[index]?.[AGGREGATE_SLOT[card.aggregate]]
              const mapped = value != null && card.useValueMap
                ? signal.valueMap?.find((entry) => entry.value === value) : undefined
              const text = value == null ? '—'
                : mapped?.text ?? value.toFixed(Math.min(20, signal.decimals))
              const status = state !== 'open' ? '服务连接断开'
                : hello.interface == null ? 'CAN 未连接'
                : signal.source !== 'canopenTpdo' ? '数据源未接入'
                : current != null ? ''
                : latest?.lastValidMs[index] != null ? '数据失效或过期' : '等待有效数据'
              return (
                <div className="card" key={card.id}>
                  <div className="card-label">
                    <span className="swatch" style={{ background: color(index) }} />
                    {card.title || signal.name}
                  </div>
                  <div className="card-value" style={{ color: mapped?.color }}>
                    {text}{value != null && !mapped && card.showUnit && signal.unit ? ` ${signal.unit}` : ''}
                  </div>
                  {status && <div className="card-id">{status}</div>}
                </div>
              )
            })}
          </section>

          {charts.some((chart) => chart.visible) && (
            <div className="wave-window" role="group" aria-label="实时波形控制">
              <span>时间窗口</span>
              {WINDOW_OPTIONS.map((seconds) => (
                <button
                  key={seconds}
                  type="button"
                  aria-pressed={windowSeconds === seconds}
                  onClick={() => setWindowSeconds(seconds)}
                >
                  {seconds} 秒
                </button>
              ))}
              <button type="button" aria-pressed={autoY} onClick={() => setAutoY((value) => !value)}>
                Y 轴自动
              </button>
              <button type="button" aria-pressed={measure} onClick={() => setMeasure((value) => !value)}>
                A/B 测量
              </button>
              <button
                type="button"
                disabled={!paused && xs.length === 0}
                onClick={() => setFrozen(paused ? null : { hello, xs, ys })}
              >
                {paused ? '恢复跟随' : '暂停波形'}
              </button>
            </div>
          )}

          {charts.filter((chart) => chart.visible).map((chart, chartIndex) => {
            const indexes = chart.signalIds.flatMap((id) => {
              const index = signalSlots.get(id)
              return index !== undefined && signals[index].visible ? [index] : []
            })
            const curves: CurveSpec[] = indexes.map((index) => ({
              label: signals[index].name, color: color(index), unit: signals[index].unit,
              decimals: signals[index].decimals,
            }))
            // 页面上的「Y 轴自动」优先；关掉后再看工程模板里这张图的 autoY。
            const autoScale = autoY || chart.autoY
            return (
              <section className="panel" key={chart.id}>
                <div className="panel-head">
                  <h2>{chart.title || '实时波形'}</h2>
                </div>
                {curves.length > 0 ? (
                  <Chart windowSeconds={windowSeconds} curves={curves} xs={displayed.xs} ys={indexes.map((index) => displayed.ys[index] ?? [])}
                    autoY={autoScale}
                    yMin={autoScale ? undefined : chart.yMin}
                    yMax={autoScale ? undefined : chart.yMax}
                    runtime={chartIndex === 0 ? runtime : undefined}
                    measure={measure} height={360} />
                ) : <div className="empty">没有可见的信号</div>}
              </section>
            )
          })}
        </>
      ) : (
        <section className="panel">
          <div className="empty">
            <p>正在连接采集服务…</p>
            <p className="hint">
              确认 <code>station-core</code> 已启动，前端开发服务器已代理 <code>/ws</code> 到
              <code> 127.0.0.1:8787</code>
            </p>
          </div>
        </section>
      ))}

    </div>
  )
}

function Meta({
  label,
  value,
  accent,
  warn,
}: {
  label: string
  value: string
  accent?: boolean
  warn?: boolean
}) {
  return (
    <div className={`meta-item${accent ? ' accent' : ''}${warn ? ' warn' : ''}`}>
      <span className="meta-label">{label}</span>
      <span className="meta-value">{value}</span>
    </div>
  )
}
