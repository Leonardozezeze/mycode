import { memo, useState } from 'react'

const NAVIGATION = [
  { name: '监测', pages: [['live', '实时波形'], ['history', '历史回放']] },
  { name: '操作', pages: [['diagnostics', 'CANopen 控制台'], ['commands', '快捷指令'], ['terminal', 'UART 终端']] },
  { name: '配置', pages: [['devices', '设备库'], ['template', '工程模板'], ['comm', '通信配置']] },
  { name: '维护', pages: [['logs', '日志']] },
] as const

export type WorkspacePage = (typeof NAVIGATION)[number]['pages'][number][0]

function cockpitUrl() {
  const configured = (import.meta.env.VITE_COCKPIT_URL as string | undefined)?.trim()
  if (configured) {
    try {
      const url = new URL(configured)
      if (url.protocol === 'https:' || url.protocol === 'http:') return url.href
    } catch {
      // Use the Cockpit service on the current host.
    }
  }
  const url = new URL(location.origin)
  url.protocol = 'https:'
  url.port = '9090'
  return url.href
}

const maintenanceUrl = cockpitUrl()

export const WorkspaceNavigation = memo(function WorkspaceNavigation({ page, selectPage }: {
  page: WorkspacePage
  selectPage: (page: WorkspacePage) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const currentPage = NAVIGATION.flatMap((group) => [...group.pages]).find(([id]) => id === page)?.[1]

  return (
    <aside className="workspace-sidebar">
      <div className="sidebar-header">
        <div className="sidebar-brand">
          <span className="brand-mark" aria-hidden="true" />
          <span>CANopen <small>工作台</small></span>
        </div>
        <button type="button" className="navigation-toggle" aria-expanded={expanded} aria-controls="workspace-navigation"
          aria-label={`工作台导航，当前为${currentPage}`} onClick={() => setExpanded(!expanded)}>
          {currentPage}<span className="navigation-chevron" aria-hidden="true" />
        </button>
      </div>
      <nav id="workspace-navigation" className="workspace-navigation" data-expanded={expanded} aria-label="工作台视图">
        {NAVIGATION.map((group) => (
          <div className="navigation-group" key={group.name} role="group" aria-label={group.name}>
            <span className="navigation-label" aria-hidden="true">{group.name}</span>
            {group.pages.map(([id, label]) => (
              <button className="navigation-action" type="button" key={id} aria-current={page === id ? 'page' : undefined}
                onClick={() => { selectPage(id); setExpanded(false) }}>
                {label}
              </button>
            ))}
            {group.name === '维护' && (
              <a className="navigation-action maintenance-link" href={maintenanceUrl} target="_blank" rel="noopener noreferrer"
                aria-label="工控机维护（新标签页）">工控机维护 <span aria-hidden="true">↗</span></a>
            )}
          </div>
        ))}
      </nav>
    </aside>
  )
})
