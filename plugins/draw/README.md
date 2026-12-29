---
summary: 绘图工坊：看板独立 AI 绘图工作台，融合左侧无限画布与右侧对话、局部标注一键改图、私域绘图技能、主流生图模型 API 配置与 dimo x draw CLI 联动。
---

# Dimo 绘图工坊（`dimo.draw`）

面向开发者与创作者的 Dimo 原生 AI 绘图工作台，以看板独立全屏视图呈现，融合左侧对话驱动、右侧无限画布与局部标注改图，同时提供 `dimo x draw` CLI 供普通会话 Agent 调用。

## 核心能力

- **对话 + 无限画布**：左侧管理多轮提示词、参考附件与 `$技能` Token，右侧自由平移缩放画布节点、拖拽排布、版本卷帘对比与多选批量操作。
- **局部标注一键改图**：支持画框、涂抹蒙版与点选编号，自动合成二值 Mask 与编号叠加图，按目标模型能力智能走原生 Inpaint 或多模态视觉指令通道。
- **五大工作台模块**：画室、绘画记录（完整快照秒级还原）、图片库（素材 / 产物双分区与产物右键溯源）、模板库（`{{变量}}` 批量生成）、私域技能库。
- **主流生图模型全覆盖**：内置 15 种协议预设，按模型真实能力动态启禁比例、分辨率、透明底、Seed 与局部重绘选项。

## 模型 API 配置

前往 **设置 → AI 绘图与模型 API**：

1. 点击「添加服务商」，选择预设协议或自定义 `Base URL` / 模型 ID。
2. 填入 API Key（通过宿主 `secrets` 加密托管，绝不在 `config.json` 落明文），点击「测试连通性」验证延迟与可用性。
3. 在「场景默认路由」中分别指定文生图、局部改图与 4K 放大的默认模型。

支持协议：`openai-images`、`google-gemini-image`、`bfl-flux`、`volcengine-ark`、`dashscope-wanx`、`xai-imagine`、`ideogram`、`recraft`、`stability-v2`、`fal-ai`、`replicate`、`openrouter-image`、`openai-compatible`，以及离线本地推理引擎 `comfyui-local`（`http://127.0.0.1:8188`）与 `sd-webui-local`（`http://127.0.0.1:7860`）。

## 私域绘图技能隔离

绘图风格、色调、构图与布光规则技能严格保存在插件私域数据目录内，仅对 AI 绘图工作台与 `dimo x draw` 生效，**不会写入或污染用户的本地全局 Skill 目录**。对外仅暴露 1 个轻量公共调度 Skill（`contents/skills/draw/SKILL.md`），引导普通会话通过 CLI 调用。

## `dimo x draw` CLI 联动

普通代码会话或脚本可直接调用（支持 `--json` 输出；冲突时可用规范地址 `dimo x dimo/dimo.draw`）：

```bash
# 查看已配置模型与私域绘图技能
dimo x draw providers-list --json
dimo x draw skills-list --json

# 生成图片并自动沉淀为一条独立绘画记录，同时导出到工作区
dimo x draw generate \
  --prompt "极简工业风耳机渲染图" \
  --skill sk-swiss-grid \
  --ratio 16:9 --res 2K \
  --export assets/images/hero.png --json

# 基于已有产物或本地图片局部改图
dimo x draw edit --image img_xxx --prompt "将背景替换为浅灰渐变" --json
```

每次 CLI 生成都会在看板「绘图 → 绘画记录」中沉淀为独立记录，可随时在画室中继续对话与标注迭代。

## 数据目录与留存策略

所有持久化数据均隔离存储在 `~/.dimo/plugin-data/dimo.draw/`：

- `draw.db`（或结构化记录存储）：绘画记录快照、消息、画布节点、图片库元数据与模板。
- `blobs/`：内容寻址原图、蒙版 PNG 与缩略图缓存。
- `skills/`：插件私域绘图技能 Markdown 文件。

停用或卸载本插件时**不会自动删除**上述数据目录，以防绘画资产丢失；如需清理或导出，请使用插件设置页中的存储管理操作。
