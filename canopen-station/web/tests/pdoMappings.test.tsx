import { expect, test } from 'bun:test'
import { renderToStaticMarkup } from 'react-dom/server'
import { PdoMappings, type MappingView } from '../src/PdoMappings'
import type { Project } from '../src/station'

const mapping: MappingView = {
  direction: 'tpdo', node: 0x10, pdo: 1, rawCobId: 0x40000190,
  fields: [{ index: 0x2000, subindex: 0, offset: 0, bits: 32 }],
}

const project = {
  signals: [{ id: 'impurity', name: '含杂率', source: 'canopenTpdo',
    address: { node: 0x10, pdo: 0, index: '0x2000', subindex: 0, offset: 0, bits: 32 } }],
} as Project

function render(view: MappingView) {
  return renderToStaticMarkup(<PdoMappings mappings={[view]} revision={1} entries={[]}
    project={project} onBind={() => {}} />)
}

test('an enabled standard TPDO can match and bind without live watch information', () => {
  const html = render(mapping)
  expect(html).toContain('帧 ID <code>0x190</code>')
  expect(html).toContain('后端未返回实时监视信息')
  expect(html).toContain('当前模板字段与设备映射一致')
  expect(html).toContain('role="region" aria-label="TPDO1 映射字段" tabindex="0"')
  expect(html).toContain('<button type="button">添加为信号</button>')
})

test('reports actual field and identifier differences separately', () => {
  const html = render({ ...mapping, rawCobId: 0x40000321,
    fields: [{ ...mapping.fields[0], offset: 8 }], watch: { cobId: 0x321, afterFrames: 0 } })
  expect(html).toContain('模板采集此 TPDO 使用预定义帧 ID <code>0x190</code>，与设备不同')
  expect(html).toContain('设备映射中找不到以下模板信号的对象地址及位段组合 · 含杂率')
  expect(html).toContain('<button type="button" disabled="">添加为信号</button>')
})
