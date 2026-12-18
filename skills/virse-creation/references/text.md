# 画布文本

## 撰写并写入文本节点

画布文本只来自用户、创作家和 CLI，不再经模型生成任务产出：没有 `generation text`，服务端也拒绝新的 `text_generate` 任务。文案由你按用户要求直接撰写，再写进文本节点：

```bash
virse --org "$ORG" --canvas "$CANVAS" --json canvas element create --file note.json --idempotency-key "$KEY"
virse --org "$ORG" --canvas "$CANVAS" --json canvas element update "$ELEMENT" --file patch.json --idempotency-key "$KEY"
```

`text` 按 Markdown 写，标题、列表、加粗等格式由服务端转换后保存。字段、默认样式与尺寸见 `virse-canvas` → `references/edit-graph.md` 的「文本节点」。改写已有节点时先读出原文，补丁只放新的 `text`，样式不变。

## 核对保存的实际文本

写入后读取节点：

```bash
virse --org "$ORG" --canvas "$CANVAS" --json canvas element get "$ELEMENT"
```

以服务端实际保存的 `attributes.text_rich` 与 `text` 核对用户要求、事实、语气、长度和结构，不把命令回执当作最终正文。这不是本地文本文件编辑器，也不据此宣称 Word 正文或其他未开放文档格式可编辑。
