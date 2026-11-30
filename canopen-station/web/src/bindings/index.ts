// 手写汇总文件：ts-rs 只生成单类型文件，这里统一出口。
// 新增导出类型时记得在这里补一行；`ServerMessage` 是三个消息类型的联合。
import type { Batch } from './Batch'
import type { Hello } from './Hello'
import type { Stats } from './Stats'

export type { Batch } from './Batch'
export type { ChartDefinition } from './ChartDefinition'
export type { CommandDefinition } from './CommandDefinition'
export type { CommandKind } from './CommandKind'
export type { DerivedOperand } from './DerivedOperand'
export type { DerivedOperation } from './DerivedOperation'
export type { DerivedSignal } from './DerivedSignal'
export type { DeviceRef } from './DeviceRef'
export type { Hello } from './Hello'
export type { ProjectConfig } from './ProjectConfig'
export type { RecordingStatus } from './RecordingStatus'
export type { SignalAddress } from './SignalAddress'
export type { SignalDefinition } from './SignalDefinition'
export type { SignalMeta } from './SignalMeta'
export type { SignalSource } from './SignalSource'
export type { Stats } from './Stats'
export type { StatusAggregate } from './StatusAggregate'
export type { StatusCardDefinition } from './StatusCardDefinition'
export type { ValueMapping } from './ValueMapping'

/** 实时流上可能收到的全部消息，按 `t` 判别。 */
export type ServerMessage = Hello | Batch | Stats
