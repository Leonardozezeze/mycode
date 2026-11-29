# EDS 库

厂商提供的 `.eds` 文件放这里，由 station-core 解析后提供给网页对象字典。

- 设备库 `devices.json` 里的 `eds` 字段只存文件名，不存内容。
- 在网页「CANopen 控制台 → 对象字典」里点「更新 EDS」会上传并绑定到当前节点。
- 模板的 `devices` 段只引用设备库 ID；应用模板时同步节点绑定。
