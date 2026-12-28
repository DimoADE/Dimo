# Dimo AI 绘图插件（`dimo.draw`）完整设计文档

> **状态**：设计定稿（待开发）  
> **插件标识**：`dimo.draw`（Publisher: `dimo`，`manifestVersion: 4`，`apiVersion: "2.0"`）  
> **UI 交互原型**：[dimo-draw-plugin-demo.html](../../.vibe-images/html-previews/dimo-draw-plugin-demo.html)  
> **规范基线**：[`DESIGN.md`](../../DESIGN.md)、[`docs/plugins/package-v4.md`](../plugins/package-v4.md)、[`docs/specs/cli-first-agent-tooling.md`](cli-first-agent-tooling.md)、[`ADR-0069`](../adr/0069-everything-is-a-plugin-platform.md)

---

## 1. 产品定位与设计原则

`dimo.draw` 是面向开发者与创作者的 **Dimo 原生 AI 绘图插件**。它以看板中的一个独立全屏页面呈现，融合「左侧对话驱动」与「右侧无限画布」，但**明确不做 ComfyUI 式节点连线工作流**，而是保持 Dimo Tahoe 静谧克制的工程控制面体验。

### 核心设计原则

1. **零宿主特权（ADR-0069）**：完全通过 `@dimoai/plugin-sdk` 公开契约、`HostCapabilityBroker` 与 `cli.command` 实现，宿主代码不出现任何 `dimo.draw` 特判。
2. **克制与静谧界面（`DESIGN.md`）**：参数配置收进 Composer 二级菜单；画室、标题、Composer 与卡片间不画多余装饰性横线；数字指标（缩放、进度、张数、分辨率、Seed）统一 `tabular-nums`。
3. **复用 Dimo 既有视觉与交互原语**：右侧无限画布复用 Dimo 无限画布基础（缩放同步点阵、自由平移/缩放、拖拽节点排布、底部悬浮胶囊 Dock）；左侧 Composer 复用 Dimo 独立附件 Drawer、消息上方图片附件展示以及 `$技能名` 绿色内联文本 Token。
4. **私域技能严格隔离**：绘图专用风格/色调/图层规则 Skill 存储在插件私域目录，仅对绘图插件会话可见，绝不写入本地全局 Skill 目录。
5. **CLI 调用 = 绘图子代理独立记录**：普通会话通过 `dimo x draw` 调用生图时，自动沉淀为一条独立绘画记录，左侧保留调用方提示词、右侧画布展示产物，可无缝继续对话与标注迭代。
6. **诚实的能力矩阵（ADR-0058）**：支持主流全部生图模型 API，并在 Composer 二级菜单中依据所选模型的真实能力动态启用/禁用选项，绝不静默丢弃不支持的参数。

---

## 2. 渐进复杂度分层架构（4-Tier Model）

遵循 Dimo 插件开发套件（`dimo-plugin-creator`）的 4-Tier 渐进模型，本插件采用 **Tier 0 + Tier 1 + Tier 2** 组合（不引入重型独立二进制 Sidecar）：

```mermaid
flowchart LR
  subgraph Host["Dimo Host (React + Rust Broker)"]
    KB["看板独立页\napp.kanban.view"]
    SET["插件设置页\napp.settings.page"]
    CLI["Unified CLI\ndimo x draw ..."]
    SK["普通会话公共 Skill\ncontents/skills/draw"]
    BRK["HostCapabilityBroker\nsecrets / kv / files / network / events"]
  end

  subgraph App["Tier 1: In-Host App (app/main.js, protocol 2.0)"]
    STUDIO["画室视图\n左侧对话 + 右侧无限画布 + 标注层"]
    MODS["记录 / 图片库 / 模板库 / 私域技能库"]
    SETPAGE["生图模型 Provider 管理页"]
  end

  subgraph Worker["Tier 2: Shared Node Worker (dist/worker.mjs, protocol 1.1)"]
    DISP["RPC & CLI Dispatcher"]
    ADAPT["多厂商生图 API 适配层\n(10 协议家族)"]
    QUEUE["有界并发批量调度器"]
    STORE["快照 / 图片库 / 模板 / 私域技能存储"]
    MASK["标注蒙版合成 & 缩略图管道"]
  end

  KB --> STUDIO & MODS
  SET --> SETPAGE
  STUDIO & MODS & SETPAGE <-->|"ctx.worker.invoke / events"| DISP
  CLI -->|"worker handler (零冷启动)"| DISP
  SK -.->|"引导普通 Agent 调用"| CLI
  DISP --> ADAPT & QUEUE & STORE & MASK
  ADAPT & STORE --> BRK
```

| 层级 | 载体 | 职责边界 |
| :--- | :--- | :--- |
| **Tier 0（声明式）** | `.dimo-plugin/plugin.json`、`contents/cli/draw.json`、`contents/skills/draw/SKILL.md` | 声明插件身份、配置 Schema、CLI 命令契约与**唯一 1 个**面向普通会话的轻量调度 Skill。 |
| **Tier 1（In-Host UI）** | `app/main.js`（`protocol: "2.0"`，`defineDimoPlugin`） | 在宿主 React 树内注册 `app.kanban.view`、`app.settings.page`、`app.command`；承担画室 UI、无限画布交互、标注 Canvas 绘制、右键溯源与深浅主题响应。 |
| **Tier 2（Shared Node Worker）** | `dist/worker.mjs`（`protocol: "1.1"`, `sharedWorker: true`） | 承载多厂商生图 API 请求、异步任务轮询、批量队列调度、本地 Blob 落盘与缩略图生成、标注 Mask 合成、绘画记录完整快照持久化与 `dimo x draw` CLI 命令执行。 |

---

## 3. 插件包结构与 v4 Manifest 契约

### 3.1 目录布局

```text
plugins/draw/
├── README.md                          # YAML frontmatter 含单行 summary (<= 200 字) + 完整使用说明
├── config.json                        # 默认根配置（不含任何明文 API Key）
├── assets/
│   └── icon.svg                       # 单色矢量图标（随 currentColor 自适应深浅色）
├── .dimo-plugin/
│   ├── plugin.json                    # manifestVersion: 4, apiVersion: "2.0"
│   └── content.index.json             # 索引 contents/cli/draw.json 与 contents/skills/draw
├── contents/
│   ├── cli/
│   │   └── draw.json                  # `dimo x draw` 全套子命令与参数 Schema
│   └── skills/
│       └── draw/
│           └── SKILL.md               # 仅教导普通会话 Agent 调用 `dimo x draw`（不含私域绘图风格技能）
├── app/
│   ├── main.js                        # 构建产物（protocol: "2.0" 入口）
│   └── src/
│       ├── index.ts                   # defineDimoPlugin((ctx) => ...)
│       ├── studio/                    # 左侧对话流、Composer Drawer、二级参数弹窗、右侧无限画布、标注层
│       ├── views/                     # 绘画记录、图片库(素材/产物)、模板库、私域技能库
│       └── settings/                  # 主流生图模型 API 配置页与连通性测试面板
└── worker/
    ├── index.ts                       # Worker 入口，构建至 dist/worker.mjs
    ├── providers/                     # 10 大协议家族适配器与能力矩阵注册表
    ├── storage/                       # SQLite/KV 记录快照、Blob 内容寻址、私域技能读写
    ├── imaging/                       # 标注蒙版渲染、缩略图生成、工程导出(@1x/@2x/WebP)
    └── cli/                           # `dimo x draw` 各子命令 handler
```

### 3.2 `.dimo-plugin/plugin.json` 核心骨架

```json
{
  "$schema": "https://schemas.vibex.dev/plugin/v4/plugin.schema.json",
  "manifestVersion": 4,
  "apiVersion": "2.0",
  "id": "dimo.draw",
  "publisher": "dimo",
  "name": "AI 绘图",
  "version": "0.1.0",
  "description": "看板独立 AI 绘图工作台：左侧对话与右侧无限画布、局部标注一键改图、私域绘图技能、批量生图/改图、主流全模型 API 配置与 dimo x draw CLI 联动。",
  "readme": "README.md",
  "interface": {
    "icon": "assets/icon.svg"
  },
  "engines": {
    "dimo": ">=0.1.3 <1.0.0",
    "pluginSdk": "^2.0.0"
  },
  "content": {
    "root": "contents",
    "index": ".dimo-plugin/content.index.json"
  },
  "config": {
    "schema": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "defaultGenerateProfileId": { "type": "string", "default": "" },
        "defaultGenerateModelId": { "type": "string", "default": "" },
        "defaultEditProfileId": { "type": "string", "default": "" },
        "defaultEditModelId": { "type": "string", "default": "" },
        "defaultUpscaleProfileId": { "type": "string", "default": "" },
        "defaultUpscaleModelId": { "type": "string", "default": "" },
        "maxConcurrency": { "type": "integer", "minimum": 1, "maximum": 8, "default": 3 },
        "requestTimeoutSec": { "type": "integer", "minimum": 15, "maximum": 600, "default": 120 },
        "autoSaveSnapshotMs": { "type": "integer", "minimum": 500, "maximum": 10000, "default": 1500 },
        "defaultExportDir": { "type": "string", "default": "assets/images" },
        "providerProfiles": {
          "type": "array",
          "default": [],
          "items": { "type": "object" }
        }
      }
    }
  },
  "entrypoints": {
    "app": {
      "entry": "app/main.js",
      "protocol": "2.0"
    },
    "worker": {
      "path": "dist/worker.mjs",
      "runtime": "node",
      "protocol": "1.1",
      "sharedWorker": true,
      "maxFrameMiB": 64
    }
  },
  "integrations": [
    {
      "id": "draw-studio",
      "kind": "app.kanban.view",
      "label": "绘图",
      "icon": "image",
      "hidesBottomDock": true
    },
    {
      "id": "draw-settings",
      "kind": "app.settings.page",
      "title": "AI 绘图与模型 API",
      "icon": "sliders",
      "handler": "surface.createSession"
    },
    {
      "id": "draw-cli",
      "kind": "cli.command",
      "namespace": "draw",
      "resource": "contents/cli/draw.json"
    },
    {
      "id": "draw-agent-skill",
      "kind": "content.skill",
      "resource": "contents/skills/draw"
    },
    {
      "id": "dimo.draw.open",
      "kind": "app.command",
      "label": "打开 AI 绘图画室"
    },
    {
      "id": "dimo.draw.new-record",
      "kind": "app.command",
      "label": "新建绘画记录"
    }
  ]
}
```

> **说明**：`maxFrameMiB: 64` 用于容纳 4K PNG 原图或批量参考图传输；大文件持久化后 App 与 Worker 之间优先传递内容寻址 `blobId` / 缩略图引用，避免大块 Base64 在 IPC 反复序列化。

### 3.3 SDK 命名空间与 `HostCapabilityBroker` 使用边界

严格使用命名空间 API（`ctx.ui.*`、`ctx.host.*`、`ctx.worker.*`、`ctx.services.*`）：

- **UI 注册**：`ctx.ui.registerKanbanView`、`ctx.ui.registerSettingsPage`、`ctx.ui.registerCommand`
- **配置响应式订阅**：`ctx.host.storage.settings.volatile()` / `onChange()`（修改插件设置中的模型 API 后，画室 Composer 二级菜单即时刷新，无需重启插件）
- **密钥管理**：`ctx.host.secrets.{get,put,delete}`（所有 API Key / Bearer Token 仅存于 OS Keychain / 宿主加密凭证库）
- **文件与工作区导出**：`ctx.host.files.{read,write,stat,list}`（导出产物到工作区目录、读取本地导入素材）
- **外部 HTTP 调用**：`ctx.host.network.fetch`（遵循宿主 SSRF 防护与 Origin 安全规则）
- **跨视图实时同步**：`ctx.host.events`（CLI 后台生图完成后推送事件，画室与记录列表自动刷新）

---

## 4. 主流生图模型 API 统一配置与适配架构（插件设置核心）

插件设置页（`app.settings.page`）采用 Dimo `.settings-surface` 分组卡片布局，提供 **多 Provider 实例（Profiles）管理 + 协议预设模板 + 密钥加密托管 + 连通性实测 + 场景默认路由**，无需用户手写 JSON。

### 4.1 覆盖的全部主流生图协议家族（10 大适配器）

| 协议 ID (`protocol`) | 覆盖厂商 / 生态 | 代表模型（预置目录 + 支持自由填写自定义 Model ID） | 认证与端点模式 | 核心能力特性 |
| :--- | :--- | :--- | :--- | :--- |
| **`openai-images`** | OpenAI 官方及兼容网关 | `gpt-image-1.5`、`gpt-image-1`、`gpt-image-1-mini`、`dall-e-3` | `Bearer <apiKey>`<br>默认 `https://api.openai.com/v1`<br>支持 `/images/generations` & `/images/edits` | 原生透明底 (`background=transparent`)、多参考图、Mask 局部重绘、文字排版强、PNG/WebP/JPEG |
| **`google-gemini-image`** | Google AI Studio / Vertex AI | `gemini-3-pro-image-preview`（**Nano Banana Pro**）、`gemini-2.5-flash-image`、`imagen-4.0-ultra-generate-001`、`imagen-4.0-generate-001`、`imagen-3.0-generate-002` | `x-goog-api-key` 或 Vertex OAuth<br>`generativelanguage.googleapis.com/v1beta` | 多模态对话式生图与精准改图（`responseModalities: ["TEXT","IMAGE"]`）、`1K/2K/4K`、`aspectRatio`、强图文一致性 |
| **`bfl-flux`** | Black Forest Labs（FLUX 官方） | `flux-kontext-max`、`flux-kontext-pro`、`flux-pro-1.1-ultra`、`flux-pro-1.1`、`flux-pro-1.0-fill`、`flux-pro-1.0-expand` | `x-key: <apiKey>`<br>`https://api.bfl.ai/v1/*`<br>异步提交 + `get_result` 轮询 | 顶尖指令局部改图（Kontext）、真实摄影级 Ultra、Mask 局部填充（Fill）、扩图（Expand）、精确 Seed |
| **`volcengine-ark`** | 字节跳动火山方舟（即梦 / Seedream） | `doubao-seedream-4-0`、`doubao-seedream-3-0-t2i`、`doubao-seededit-3-0-i2i` | `Bearer <apiKey>`<br>`https://ark.cn-beijing.volces.com/api/v3` | 高速出图、中文审美与文字优秀、单图/组图连贯生成、水印开关 |
| **`dashscope-wanx`** | 阿里云百炼（通义万相 / Qwen-Image） | `qwen-image`、`qwen-image-edit`、`wan2.6-t2i`、`wanx2.1-t2i-plus`、`wanx2.1-imageedit` | `Bearer <apiKey>` + `X-DashScope-Async: enable`<br>`dashscope.aliyuncs.com/api/v1` | 中文复杂海报文字排版领先、支持指令编辑与局部重绘、异步任务轮询 |
| **`xai-imagine`** | xAI（Grok Imagine） | `grok-2-image-1212`、`grok-imagine` | `Bearer <apiKey>`<br>`https://api.x.ai/v1/images/generations` | OpenAI 兼容风格，高响应速度，支持多比例 |
| **`ideogram`** | Ideogram 官方 | `ideogram-v3`（`V_3` / `V_3_QUALITY` / `V_3_TURBO`） | `Api-Key: <apiKey>`<br>`https://api.ideogram.net/v1/ideogram-v3/*` | 专业平面/Logo/排版文字渲染、原生色板约束（`color_palette`）、风格参考图、Mask Edit |
| **`recraft`** | Recraft 官方 | `recraftv3`、`recraftv3_svg` | `Bearer <apiKey>`<br>`https://external.api.recraft.ai/v1/images/*` | **原生矢量 SVG 输出**（极适合 UI 图标与品牌素材）、风格 ID 复用、Inpaint/去背景/矢量化 |
| **`stability-v2`** | Stability AI | `sd3.5-large`、`sd3.5-large-turbo`、`stable-image-ultra`、`stable-image-core` | `Bearer <apiKey>`<br>`https://api.stability.ai/v2beta/stable-image/*` | 完整编辑套件：`/edit/inpaint`、`/edit/erase`、`/edit/outpaint`、`/edit/remove-background`、`/upscale/conservative` |
| **`aggregator-and-local`** | 聚合平台 & 本地开源引擎 | 拆分为 5 个细分子适配器：<br>• **`fal-ai`**（队列 API，一站调用 FLUX / Ideogram / Seedream / Kolors / HiDream / Kling）<br>• **`replicate`**（Prediction API，覆盖全部社区开源与 LoRA 模型）<br>• **`openrouter-image`**（`chat/completions` `modalities:["image","text"]`）<br>• **`comfyui-local`**（`http://127.0.0.1:8188`，内置精简文生图/局部重绘 Workflow JSON 模板）<br>• **`sd-webui-local`**（`http://127.0.0.1:7860` Automatic1111 / Forge）<br>• **`openai-compatible`**（任意 OneAPI / NewAPI / LiteLLM / 硅基流动 / 自建代理） | 各自标准 Key 或本地无 Key 模式；支持自定义请求头（`extraHeaders`）与代理 | 覆盖全部中转服务、长尾新模型与完全离线本地 GPU 推理 |

### 4.2 Provider 实例配置数据结构（`ImageProviderProfile`）

用户可以为同一协议创建多个实例（例如同时配置「公司 OpenAI 代理」和「个人 OpenAI 官方」，或配置多套「本地 ComfyUI 预设」）：

```ts
export type ImageProviderProtocol =
  | 'openai-images'
  | 'google-gemini-image'
  | 'bfl-flux'
  | 'volcengine-ark'
  | 'dashscope-wanx'
  | 'xai-imagine'
  | 'ideogram'
  | 'recraft'
  | 'stability-v2'
  | 'fal-ai'
  | 'replicate'
  | 'openrouter-image'
  | 'comfyui-local'
  | 'sd-webui-local'
  | 'openai-compatible';

export interface ModelCapabilities {
  readonly textToImage: boolean;
  readonly imageEdit: boolean;          // 指令图生图 / 全局改图
  readonly maskInpaint: boolean;        // 支持标注蒙版局部重绘
  readonly upscale: boolean;            // 支持高清放大
  readonly transparentBg: boolean;      // 支持透明通道 PNG
  readonly vectorSvg: boolean;          // 支持原生 SVG 输出
  readonly supportsSeed: boolean;
  readonly maxReferenceImages: number;  // 0 表示不支持垫图参考
  readonly maxBatchCount: number;       // 单次 API 调用最大张数（超限时由 Worker 自动拆批）
  readonly supportedRatios: readonly string[];      // 如 ['1:1', '16:9', '4:3', '3:4', '9:16', '3:2', '2:3', '21:9']
  readonly supportedResolutions: readonly ('1K' | '2K' | '4K')[];
}

export interface ConfiguredImageModel {
  readonly id: string;                  // 实际发给上游 API 的 model / endpoint 标识
  readonly label: string;               // 在 Composer 二级菜单展示的友好名称
  readonly enabled: boolean;
  readonly capabilities: ModelCapabilities;
  readonly extraBody?: Record<string, unknown>; // 厂商特有透传参数（如 watermark: false）
}

export interface ImageProviderProfile {
  readonly id: string;                  // UUID 或 slug，如 "openai-main"
  readonly name: string;                // 显示名，如 "OpenAI 官方" / "火山方舟 Seedream"
  readonly protocol: ImageProviderProtocol;
  readonly enabled: boolean;
  readonly baseUrl: string;             // 可覆写为中转地址或本地地址
  readonly secretRef: string;           // 指向 ctx.host.secrets 的 key，例如 "provider:openai-main:apiKey"
  readonly authType?: 'bearer' | 'api-key-header' | 'query' | 'none';
  readonly extraHeaders?: Record<string, string>; // 如 OpenRouter HTTP-Referer / Azure api-version
  readonly timeoutSec?: number;
  readonly maxConcurrency?: number;     // 覆盖全局并发上限，适配厂商 RPM 限制
  readonly comfyWorkflowTemplate?: string; // 仅 comfyui-local 可选自定义 API JSON 模板
  readonly models: ConfiguredImageModel[];
}
```

### 4.3 插件设置页 UI 设计（`app.settings.page`）

严格遵循 `DESIGN.md` 设置页规范（`.settings-surface`、`12px` 容器圆角、`16px` 内缩分割线、无装饰渐变）：

1. **顶部「场景默认路由」卡片**：
   - 默认文生图模型（下拉分组显示所有已启用 Profile 下的模型）
   - 默认局部标注改图模型（自动筛选 `maskInpaint || imageEdit` 能力的模型，如 `FLUX Kontext Max` / `Nano Banana Pro` / `GPT-Image-1.5`）
   - 默认 4K 放大模型（自动筛选 `upscale` 或 `4K` 能力模型）
2. **「生图模型服务商（Providers）」卡片列表**：
   - 右上角主按钮 **「+ 添加服务商」**：弹出协议预设库（展示上述 15 种预设，点选自动填好默认 `baseUrl`、认证方式与预置模型能力矩阵，用户只需填入 API Key）。
   - 每个服务商行展示：名称、协议徽标、启用开关、已启用模型数（`tabular-nums`）、「测试连通性」按钮（实时返回状态绿/红点与延迟 `ms`）、「编辑」按钮。
   - **服务商编辑抽屉/表单**：Base URL、API Key 掩码输入框（保存时直接写入 `ctx.host.secrets`，不在 `config.json` 落明文，支持「读取环境变量」回退）、模型清单开关与「+ 添加自定义模型 ID」（自由填写中转网关或新发布模型 ID 并勾选能力标签）、高级选项（超时、单通道并发限制、自定义 Header）。
3. **「通用与工程交付」卡片**：
   - 全局最大并发数（`1–8`，默认 `3`）
   - 默认工作区导出目录（如 `assets/images`）与默认导出格式（`PNG / WebP / 自动生成 @1x+@2x`）
   - 本地存储占用概览（`tabular-nums` 显示原图/缓存大小 + 一键清理缩略图缓存）

### 4.4 统一适配器接口（`ImageProviderAdapter`）

Worker 内部屏蔽所有厂商同步/异步、Multipart/JSON、Base64/URL 差异，对外暴露统一契约：

```ts
export interface UnifiedImageRequest {
  readonly mode: 'generate' | 'edit' | 'inpaint' | 'upscale';
  readonly prompt: string;
  readonly negativePrompt?: string;
  readonly ratio: string;
  readonly resolution: '1K' | '2K' | '4K';
  readonly count: number;
  readonly seed?: number;
  readonly transparentBg?: boolean;
  readonly editStrength?: number;       // 0.1 - 1.0
  readonly references?: readonly {
    readonly blobId: string;
    readonly role: 'source' | 'style' | 'subject' | 'layout';
  }[];
  readonly maskBlobId?: string;         // 二值蒙版 PNG（白色=重绘区，黑色=保留区）
  readonly annotatedPreviewBlobId?: string; // 含编号框/箭头叠加图，供多模态改图模型（如 Nano Banana / GPT-Image）直接视觉理解
  readonly annotations?: readonly NormalizedAnnotation[];
}

export interface ImageProviderAdapter {
  readonly protocol: ImageProviderProtocol;
  testConnection(profile: ResolvedProviderProfile, signal: AbortSignal): Promise<{ ok: boolean; latencyMs: number; message?: string }>;
  listRemoteModels?(profile: ResolvedProviderProfile, signal: AbortSignal): Promise<ConfiguredImageModel[]>;
  execute(
    profile: ResolvedProviderProfile,
    model: ConfiguredImageModel,
    req: UnifiedImageRequest,
    onProgress: (p: { stage: 'submitting' | 'polling' | 'downloading'; percent?: number }) => void,
    signal: AbortSignal
  ): Promise<readonly GeneratedImageBinary[]>;
}
```

> **针对局部标注改图的双通道智能适配**：
> - 对**原生 Mask 协议模型**（`openai-images /edits`、`bfl-flux fill`、`stability-v2 inpaint`、`ideogram edit`、`sd-webui`）：传入原图 + 二值 `maskBlobId` + 汇总的局部修改指令。
> - 对**多模态视觉指令改图模型**（`google-gemini-image` Nano Banana Pro、`bfl-flux kontext`、`gpt-image-1.5` 多图编辑、`qwen-image-edit`）：同时传入原图 + 带红框/编号的 `annotatedPreviewBlobId` + 结构化编号批注文本（`#1 ... #2 ...`，并明确约束「输出成图不得保留任何红框、涂抹高亮或数字编号，未标注区域保持像素级一致」）。

---

## 5. UI 架构与交互规范（对齐已定稿 UI Demo）

插件在看板中注册为独立视图 `绘图`（`hidesBottomDock: true`），内部顶栏切换 5 大模块：**画室**、**绘画记录**、**图片库**、**模板库**、**技能库**。

### 5.1 视觉约束（严格遵循 `DESIGN.md` 与定稿 Demo）

- **零装饰性横线**：会话标题下方、Composer 上方、画布顶部、画布卡片底栏、参数弹窗内部**均不添加水平分隔横线**；层级完全通过 Tahoe 不透明双层表面（浅色 `#f4f4f4 / #ffffff / #fafafa`，深色 `#1b1b1b / #262626 / #161616`）、留白与悬浮胶囊表达。
- **双主题实时同步**：全部使用 Dimo 语义 CSS 变量，无硬编码亮暗色；主色仅用于选中、激活与主行动按钮（Ink `#1B1B1B` / Pearl Ink `#E7EBEF`）。

### 5.2 画室（左侧对话栏 + 右侧无限画布）

#### 左侧对话栏
1. **极简顶栏**：绿色自动保存指示点 + 当前绘画记录标题（CLI 独立记录附轻量 `CLI 子代理` 徽标）+「记录」切换与「+ 新建」。**无独立技能条，无底部分隔横线**。
2. **消息流**：
   - **用户消息（复刻 `MessageTurnView` + `UserMessageAttachments`）**：
     - 若本轮引用了图片素材、标注图或批量选图，缩略图以横向小卡片**右对齐显示在用户消息气泡的上方**。
     - 本轮启用的绘图技能以绿色内联文本 Token（`<Sparkles /> $极简瑞士构图`）自然嵌入在消息气泡文本中（复刻 `SessionComposerTokenChip` 的 `dollar: 'green'` 风格）。
     - 若包含局部标注批注，气泡下方紧凑列出编号批注摘要（`#1 ...`、`#2 ...`）。
   - **助手消息（紧凑结果容器）**：
     - 每轮生成的图片收敛在一个圆角结果容器内（2 列缩略图网格 + 模型/比例/分辨率/Seed 摘要 +「标注首图」「复用参数」快捷操作），避免长图撑爆对话流。
     - 批量任务在结果容器内以 `tabular-nums` 显示实时进度（如 `3/6 完成`），失败项支持卡片内单项重试。
     - 点击任意缩略图，右侧无限画布平滑平移并居中高亮对应图片节点。
3. **Composer 栈（复刻 `SessionComposerFrame` + `SessionComposerAttachmentDrawer`）**：
   - **独立 Attachment Drawer**：当引用了素材、标注改图对象或批量选中画布图片时，在 Composer 壳体正上方展开内缩圆角 Drawer（显示 `参考附件 · N` + 横向可删除缩略图条）；无附件时完全隐藏。
   - **内联 `$技能` Token 与输入区**：支持直接输入 `$` 触发私域绘图技能补全，或点击工具栏「技能」弹出多选清单插入绿色 Token。
   - **底部工具栏**：
     - `素材`：从图片库「素材」快速引用或导入本地图片（同时支持剪贴板 `Ctrl/Cmd+V` 粘贴与文件拖拽）。
     - `参数`（外部仅显示 `16:9 · 2K` 极简摘要）：点击展开**二级 Popover 菜单**，配置：服务商/模型选择、画幅比例、分辨率、生成张数、透明背景开关、Seed 锁定、局部重绘保真度（Edit Strength）；按模型能力矩阵动态显隐/置灰。
     - `技能`：二级 Popover 勾选本轮要插入的私域绘图技能 Token。
     - `批量`：展开轻量多行/变量清单抽屉（支持逐行提示词或 `{{变量}}` 模板批量展开）。

#### 右侧无限画布（复用 Dimo 无限画布底座）
- **底座复用**：基于 Dimo 现有 `@xyflow/react` + `CanvasDotBackground`（GPU 合成缩放同步点阵）+ `SessionCanvasDock` 设计体系构建，保持与 Dimo 会话无限画布一致的手感：
  - 拖拽空白区自由平移、滚轮以指针为中心平滑缩放（`40%–200%`）。
  - 每张生成图片作为可自由拖拽排布的画布节点（Node），支持多选框选与吸附对齐辅助线。
  - **画布上不设 CLI 独立 Tab**：左上角仅保留极轻悬浮胶囊（`N 张 · 全部 / 已收藏`），无通栏工具条。
- **底部悬浮胶囊 Dock（`SessionCanvasDock` 形态）**：
  - 常态：`缩小 / 100% / 放大`、`适应视图 (Fit)`、`自动整理 (网格重排)`、`版本对比`、`批量改图`。
  - 多选态（勾选 ≥ 1 张图片节点时原地切换）：`已选 N 张`、`装入附件 Drawer 改图`、`4K 放大`、`套用技能`、`导出到工作区`、`取消`。
- **卷帘版本对比（Before / After Split）**：
  - 点击 Dock「对比」或在衍生节点上触发，浮出轻量滑动卷帘对比面板，直观检查局部改图前后未标注区域的一致性。

#### 图片标注层（Canvas 内联 Overlay）
- 点击画布任意图片节点的「标注修改」后，在右侧画布区域直接覆盖展开轻量标注层（左侧对话栏保持可见不丢上下文）：
  - 工具栏：`画框 (Rect)`、`涂抹蒙版 (Brush Mask，可调笔刷粗细)`、`点选标记 (Pin)`、`撤销`、`清空`、`一键发送到会话`。
  - 每绘制一处标注自动分配递增红点编号（`#1`、`#2`…）并在右侧批注栏生成对应文字输入框。
  - 点击 **「一键发送到会话」**：Worker 同步生成二值 Mask PNG + 带编号叠加预览图 + 归一化 JSON 坐标，自动装入左侧 Composer 的独立 Attachment Drawer 并聚焦输入框，一键发送即可局部改图。

### 5.3 绘画记录、图片库、模板库与私域技能库

| 模块 | 核心能力与交互契约 |
| :--- | :--- |
| **绘画记录（Records）** | 卡片网格展示所有记录（含画室创建与普通会话 `dimo x draw` 产生的独立 CLI 子代理记录）。每条记录持久化**完整工作台状态快照**（左侧全部消息、Composer 参数、无限画布视口 `x/y/zoom`、所有图片节点坐标、收藏/筛选态与未发送标注草稿）。点击记录毫秒级还原退出时的完整现场。 |
| **图片库（Gallery）** | 严格分 **「产物（Outputs）」** 与 **「素材（Materials）」** 双分区。<br>• **产物**：展示全部生成图，支持按模型/记录/时间筛选；**右键任意产物**（及 `⋯` 按钮）提供：**打开所属绘画记录**（直接切换至画室、还原该记录并平移无限画布高亮定位该图）、进入标注修改、转存为素材、复用提示词与参数、导出到当前工作区。<br>• **素材**：管理上传参考图、线稿、色板与产物转存图；一键引用进入当前 Composer 附件 Drawer。 |
| **模板库（Templates）** | 固化提示词骨架（支持 `{{变量}}` 占位符）、预设比例/分辨率/模型与默认 `$技能` Token；支持「从当前画室保存为模板」与「一键基于模板新建画室 / 批量填变量出图」。 |
| **技能库（Private Drawing Skills）** | 专门管理绘图风格、色调规范、构图与图层划分规则、布光材质等私域技能。支持分类筛选、Markdown 规则在线编辑、导入/导出 JSON/MD。严格存储于插件私有目录，**绝不写入全局 Skill 目录**。 |

---

## 6. 数据模型与持久化设计

### 6.1 物理存储分布（完全隔离，不污染工作区与全局目录）

```text
~/.dimo/plugin-data/dimo.draw/
├── draw.db                      # 插件私有 SQLite（WAL 模式）：记录索引、消息、画布节点、图片库元数据、模板
├── blobs/
│   ├── sha256/<ab>/<hash>.png   # 不可变原图 / Mask PNG / 叠加标注图（内容寻址去重）
│   └── thumbs/<hash>.webp       # 640px 缩略图（供消息容器、画布远景缩放与图片库流畅渲染）
└── skills/
    └── <skill-id>.md            # 插件私域绘图技能（YAML frontmatter + Markdown 规则正文）
```

> **卸载与数据留存**：遵循 Dimo 插件规范，停用或卸载插件不自动删除 `~/.dimo/plugin-data/dimo.draw/`，避免用户珍贵的绘画记录与产物丢失；在插件设置页提供显式清理与全量导出选项。

### 6.2 核心领域模型（TypeScript）

```ts
export interface CanvasViewport {
  readonly x: number;
  readonly y: number;
  readonly zoom: number;
}

export interface CanvasImageNode {
  readonly nodeId: string;
  readonly imageId: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly batchId?: string;
  readonly hidden?: boolean;
}

export interface NormalizedAnnotation {
  readonly index: number;                      // 1-based 编号
  readonly kind: 'rect' | 'brush' | 'pin';
  readonly rect?: { x: number; y: number; w: number; h: number }; // 0..1 归一化
  readonly brushPath?: readonly [number, number][];               // 0..1 归一化折线
  readonly brushRadius?: number;                                  // 0..1 相对宽度
  readonly point?: { x: number; y: number };
  readonly note: string;
}

export interface DrawingMessage {
  readonly id: string;
  readonly role: 'user' | 'assistant';
  readonly createdAt: string;
  readonly text: string;                       // 含 `$技能名` 内联文本 Token
  readonly skillIds?: readonly string[];       // 结构化解析出的私域技能 ID
  readonly attachments?: readonly {
    readonly kind: 'asset' | 'annotation' | 'batch-ref';
    readonly imageId?: string;
    readonly blobId: string;
    readonly label: string;
    readonly maskBlobId?: string;
    readonly annotatedPreviewBlobId?: string;
    readonly annotations?: readonly NormalizedAnnotation[];
  }[];
  readonly outputContainer?: {
    readonly batchId: string;
    readonly status: 'running' | 'completed' | 'partial_failed' | 'failed';
    readonly total: number;
    readonly completed: number;
    readonly paramsSnapshot: ComposerDrawParams;
    readonly items: readonly {
      readonly imageId?: string;
      readonly status: 'queued' | 'running' | 'done' | 'error';
      readonly errorMessage?: string;
    }[];
  };
}

export interface DrawingRecordSnapshot {
  readonly id: string;
  readonly title: string;
  readonly origin: 'studio' | 'cli';
  readonly callerConversationId?: string;      // 当 origin === 'cli' 时记录来源普通会话 ID
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly params: ComposerDrawParams;
  readonly viewport: CanvasViewport;
  readonly nodes: readonly CanvasImageNode[];
  readonly canvasFilter: 'all' | 'starred';
  readonly messages: readonly DrawingMessage[];
  readonly annotationDraft?: {
    readonly imageId: string;
    readonly annotations: readonly NormalizedAnnotation[];
  } | null;
}

export interface GalleryItem {
  readonly id: string;
  readonly kind: 'asset' | 'output';
  readonly title: string;
  readonly blobId: string;
  readonly thumbBlobId: string;
  readonly mimeType: 'image/png' | 'image/jpeg' | 'image/webp' | 'image/svg+xml';
  readonly width: number;
  readonly height: number;
  readonly ratio: string;
  readonly starred: boolean;
  readonly tags: readonly string[];
  readonly createdAt: string;
  // 以下仅 kind === 'output' 时存在，支撑产物右键溯源与复用参数
  readonly provenance?: {
    readonly recordId: string;
    readonly messageId: string;
    readonly parentImageId?: string;
    readonly profileId: string;
    readonly modelId: string;
    readonly prompt: string;
    readonly skillIds: readonly string[];
    readonly resolution: '1K' | '2K' | '4K';
    readonly seed?: number;
  };
}
```

---

## 7. CLI + Skill 化与普通会话子代理联动（`dimo x draw`）

### 7.1 `contents/cli/draw.json` 命令清单

全部子命令通过 `{ "type": "worker", "handler": "cli.<action>" }` 绑定至常驻 Shared Worker，支持 `--json` 结构化输出：

| 命令 | 说明 | 核心参数 |
| :--- | :--- | :--- |
| `dimo x draw generate` | 生成图片并自动落库为独立绘画记录（或追加至指定 `--record`） | `--prompt`（必填，支持 `@file` / stdin）、`--record <id>`、`--profile <id>`、`--model <id>`、`--ratio <16:9>`、`--res <1K\|2K\|4K>`、`--count <n>`、`--ref <path\|assetId>`（可重复）、`--skill <id>`（可重复，引用私域绘图技能）、`--alpha`、`--seed <n>`、`--export <path>` |
| `dimo x draw edit` | 基于已有产物或本地图片进行指令改图 / 蒙版局部重绘 | `--image <imageId\|path>`、`--prompt`、`--mask <path>`、`--annotations <json\|@file>`、`--record <id>`、`--profile`、`--model`、`--export <path>` |
| `dimo x draw batch` | 按清单批量生图或批量改图 | `--manifest <json\|@file>`、`--record <id>`、`--concurrency <n>`、`--export-dir <dir>` |
| `dimo x draw records list\|get` | 查询绘画记录列表或导出某条记录的会话与画布摘要 | `--limit`、`--origin <studio\|cli>`、`--id <recordId>` |
| `dimo x draw gallery list\|add-asset\|export` | 查询图片库（区分 `assets`/`outputs`）、导入素材或将产物导出到工作区 | `--kind <outputs\|assets>`、`--file <path>`、`--image-id <id>`、`--to <path>`、`--format <png\|webp\|svg>` |
| `dimo x draw templates list\|run` | 查看模板库或代入变量执行模板生图 | `--id <tplId>`、`--vars <json>` |
| `dimo x draw skills list\|get` | 列出插件私域绘图技能（供普通 Agent 在调用 `generate --skill` 前发现可用风格） | `--category`、`--id <skillId>` |
| `dimo x draw providers list\|test` | 查看已配置的生图模型与能力矩阵，或测试连通性 | `--profile <id>` |

### 7.2 普通会话调用闭环（子代理视角）

1. 普通代码会话的 Agent 读取轻量公共 Skill `contents/skills/draw/SKILL.md`（仅约 50 行，介绍 `dimo x draw` 用法，不包含任何具体绘图风格规则）。
2. Agent 执行 `dimo x draw generate --prompt "..." --skill sk-tone --ratio 16:9 --export public/hero.png --json`。
3. 插件 Worker 自动：
   - 创建一条 `origin: 'cli'` 的**独立绘画记录**，将 `--prompt`（自动拼入 `$低饱和工业灰调` Token）与 `--ref` 写入左侧用户消息；
   - 解析私域技能 `sk-tone` 规则注入最终绘图提示词，调用配置的生图模型；
   - 将生成图片写入 `blobs/` 与图片库「产物」，计算无限画布网格初始坐标并保存完整记录快照；
   - 若指定 `--export`，同步落盘到目标路径，并通过 `ctx.host.events` 通知前端刷新；
   - 向调用方返回精简 JSON：`{ ok: true, recordId, recordTitle, images: [{ imageId, blobPath, exportedPath, width, height, model, seed }] }`。
4. 用户随时切到看板「绘图 → 绘画记录」，打开该 CLI 独立记录即可看到完整提示词、画布平铺成果，并直接通过对话或标注继续微调。

---

## 8. 批量调度、错误治理与验收标准

### 8.1 批量任务与错误处理（No Fail-Fast & 可恢复）

- **有界并发队列**：全局并发与单 Provider 并发取最小值，支持针对 HTTP `429 / 503` 的指数退避重试与任务级 `AbortController` 取消。
- **单项失败不中断批次**：批量任务中若第 3/6 张触发厂商审核或超时，其余 5 张正常完成并铺入画布，消息流结果容器中第 3 格明确展示失败原因并提供「重试此项」按钮。
- **配置校验全量上报**：`config.schema` 与自定义设置校验一次返回全部字段/URL/模型配置错误，不 fail-fast。

### 8.2 验证与发布验收清单（开发阶段执行）

| 验证维度 | 命令 / 工具 | 通过标准 |
| :--- | :--- | :--- |
| 包契约校验 | `dimo plugin validate plugins/draw` | `.dimo-plugin/plugin.json`、README frontmatter、`config.json`、`content.index.json`、`contents/cli/draw.json` 零错误通过 |
| 零特权检查 | `pnpm run plugin:no-privilege` | 插件仅导入 `@dimoai/plugin-sdk/*`，宿主代码无 `dimo.draw` 特判 |
| App 单元测试 | `createPluginTestHarness` | 覆盖 `app.kanban.view` / `app.settings.page` 注册、Composer 参数能力矩阵联动、标注坐标序列化、记录快照还原、`dispose()` 零残留 |
| Worker 单元测试 | `createWorkerHarness` | 覆盖 10 大协议适配器请求构造与响应解析（Mock HTTP）、密钥脱敏、私域技能注入、并发队列部分失败重试、`dimo x draw` 全部子命令 |
| 宿主真机联调 | `dimo plugin dev` + `dimo plugin test --host` | 安装 → 启用 → 看板独立页与设置页正常挂载 → `dimo x draw` 实测生成并同步回独立记录 → 禁用后全部槽位干净卸载 |

---

## 9. 推荐分阶段开发路线（待确认后启动）

1. **Phase 1 — 脚手架、存储与核心模型适配**：搭建 `plugins/draw` v4 骨架、`draw.db` + Blob 存储、插件设置页（先完整打通 `openai-images`、`google-gemini-image`、`bfl-flux`、`volcengine-ark`、`dashscope-wanx`、`openai-compatible`）与 `secrets` 密钥托管。
2. **Phase 2 — 看板画室与无限画布**：实现左侧对话流（附件上方展示、`$技能` 文本 Token、结果容器、Composer 独立 Drawer 与二级参数弹窗）+ 右侧复用 Dimo 无限画布底座 + 完整记录快照保存/恢复。
3. **Phase 3 — 图片标注、批量任务与全模型补齐**：实现画框/涂抹/点选标注 Overlay 与双通道局部改图适配、批量生图/改图队列、卷帘对比，补齐 `ideogram`、`recraft`、`stability-v2`、`xai-imagine`、`fal-ai`、`replicate`、`openrouter-image`、`comfyui-local`、`sd-webui-local`。
4. **Phase 4 — 图片库、模板库、私域技能库与 `dimo x draw` CLI**：完成素材/产物双分区与产物右键溯源、模板变量、私域技能隔离管理、`dimo x draw` 全部 CLI 子命令与公共调度 Skill 联调验收。
