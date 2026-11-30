import type { ComponentPropsWithoutRef, ReactNode } from 'react'

const ACTION_ICONS = {
  add: '+', refresh: '↻', download: '↓', upload: '↑', save: '✓', close: '×',
  autoY: '↕', measure: '↔', pause: 'Ⅱ', play: '▶', settings: '⚙︎',
} as const

type ActionButtonProps = ComponentPropsWithoutRef<'button'> & {
  icon?: keyof typeof ACTION_ICONS
  tone?: 'primary' | 'danger'
}

export function ActionButton({ icon, tone, type = 'button', className, children, ...props }: ActionButtonProps) {
  const classes = [tone === 'primary' && 'button-primary', tone === 'danger' && 'button-danger', className].filter(Boolean).join(' ')
  return <button {...props} type={type} className={classes || undefined}>
    {icon && <span className="control-icon" aria-hidden="true">{ACTION_ICONS[icon]}</span>}
    {children}
  </button>
}

export function Checkbox({ children, ...props }: Omit<ComponentPropsWithoutRef<'input'>, 'children' | 'type'> & {
  children: ReactNode
}) {
  return <label className="check-field">
    <input {...props} type="checkbox" />
    <span>{children}</span>
  </label>
}
