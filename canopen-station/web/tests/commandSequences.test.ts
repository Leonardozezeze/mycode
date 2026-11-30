import { expect, test } from 'bun:test'
import { readCommand, type CommandDraft } from '../src/TemplateCommandForm'

const commands: CommandDraft[] = [
  { id: 'read-status', label: '读取状态字', kind: 'sdoRead', node: '0x01', index: '0x6041' },
  { id: 'read-mode', label: '读取当前模式', kind: 'sdoRead', node: '0x01', index: '0x6061' },
]

function sequenceForm(steps: string[]) {
  const data = new FormData()
  data.set('label', '设备状态检查')
  data.set('kind', 'sequence')
  for (const step of steps) data.append('sequenceStep', step)
  return data
}

test('preserves ordered CAN steps and requires confirmation for a sequence', () => {
  const sequence = readCommand(sequenceForm(['read-mode', 'read-status']), 'check', undefined, commands)

  expect(sequence.steps).toEqual(['read-mode', 'read-status'])
  expect(sequence.requireConfirm).toBe(true)
})

test('rejects short, missing, duplicate, UART, and nested sequence steps', () => {
  expect(() => readCommand(sequenceForm(['read-status']), 'check', undefined, commands))
    .toThrow('2–32 个步骤')
  expect(() => readCommand(sequenceForm(['read-status', 'missing']), 'check', undefined, commands))
    .toThrow('不存在或 ID 重复')
  expect(() => readCommand(sequenceForm(['read-status', 'read-status']), 'check', undefined, commands))
    .toThrow('不能重复添加')

  const uart = { id: 'uart', label: '串口命令', kind: 'uartText' } satisfies CommandDraft
  expect(() => readCommand(sequenceForm(['read-status', 'uart']), 'check', undefined, [...commands, uart]))
    .toThrow('只能包含单条 CAN 指令')

  const nested = { id: 'nested', label: '内层流程', kind: 'sequence', steps: ['read-status', 'read-mode'] } satisfies CommandDraft
  expect(() => readCommand(sequenceForm(['read-status', 'nested']), 'check', undefined, [...commands, nested]))
    .toThrow('只能包含单条 CAN 指令')

  const dynamic = { ...commands[0], promptForNode: true } satisfies CommandDraft
  expect(() => readCommand(sequenceForm(['read-status', 'read-mode']), 'check', undefined, [dynamic, commands[1]]))
    .toThrow('只能包含单条 CAN 指令')
})

test('stores runtime node and SDO write value as command parameters', () => {
  const read = new FormData()
  read.set('label', '读取设备类型')
  read.set('kind', 'sdoRead')
  read.set('promptForNode', 'on')
  read.set('commandIndex', '0x1000')
  read.set('commandSubindex', '0')
  const reusableRead = readCommand(read, 'device-type')
  expect(reusableRead.promptForNode).toBe(true)
  expect(reusableRead.node).toBe('0x00')

  const write = new FormData()
  write.set('label', '设置速度')
  write.set('kind', 'sdoWrite')
  write.set('commandNode', '0x01')
  write.set('commandIndex', '0x60FF')
  write.set('commandSubindex', '0')
  write.set('promptForValue', 'on')
  const variableWrite = readCommand(write, 'speed')
  expect(variableWrite.promptForValue).toBe(true)
  expect(variableWrite.valueText).toBe('')
})
