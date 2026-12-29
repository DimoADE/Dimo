/**
 * Image Provider Presets, Model Capability Matrices, Dimension Resolution,
 * and Exhaustive (Non-Fail-Fast) Profile Validation for `dimo.draw`.
 *
 * Pure ESM (.mjs) with zero external dependencies.
 */

export const SUPPORTED_RESOLUTIONS = Object.freeze(['1K', '2K', '4K']);

export const STANDARD_RATIOS = Object.freeze([
  '1:1', '16:9', '9:16', '4:3', '3:4', '3:2', '2:3', '21:9',
]);

const WIDE_RATIOS = Object.freeze(['1:1', '16:9', '9:16', '4:3', '3:4', '3:2', '2:3']);
const CORE_RATIOS = Object.freeze(['1:1', '16:9', '9:16', '4:3', '3:4']);
const OPENAI_RATIOS = Object.freeze(['1:1', '3:2', '2:3', '16:9', '9:16']);

/**
 * Construct a frozen ModelCapabilities object with all 11 explicit fields populated.
 */
function makeCaps({
  textToImage = true,
  imageEdit = false,
  maskInpaint = false,
  upscale = false,
  transparentBg = false,
  vectorSvg = false,
  supportsSeed = false,
  maxReferenceImages = 0,
  maxBatchCount = 1,
  supportedRatios = CORE_RATIOS,
  supportedResolutions = ['1K', '2K'],
} = {}) {
  return Object.freeze({
    textToImage,
    imageEdit,
    maskInpaint,
    upscale,
    transparentBg,
    vectorSvg,
    supportsSeed,
    maxReferenceImages,
    maxBatchCount,
    supportedRatios: Object.freeze([...supportedRatios]),
    supportedResolutions: Object.freeze([...supportedResolutions]),
  });
}

function makeModel(id, label, caps, { enabled = true, extraBody } = {}) {
  const model = { id, label, enabled, capabilities: makeCaps(caps) };
  if (extraBody && Object.keys(extraBody).length > 0) {
    model.extraBody = Object.freeze({ ...extraBody });
  }
  return Object.freeze(model);
}

/**
 * Complete catalog of all 15 mainstream image provider protocols/presets
 * specified in `docs/specs/dimo-draw-plugin.md` Section 4.1.
 */
export const PROVIDER_PRESETS = Object.freeze([
  Object.freeze({
    protocol: 'openai-images',
    name: 'OpenAI 官方',
    description: 'GPT Image 2 与 1.5 官方生图/局部编辑接口，支持原生透明底与多参考图。',
    baseUrl: 'https://api.openai.com/v1',
    authType: 'bearer',
    envVars: Object.freeze(['OPENAI_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('gpt-image-2', 'GPT Image 2', {
        imageEdit: true, maskInpaint: true, upscale: true, transparentBg: true,
        maxReferenceImages: 8, maxBatchCount: 4, supportedRatios: OPENAI_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('gpt-image-2-mini', 'GPT Image 2 Mini', {
        imageEdit: true, maskInpaint: true, transparentBg: true,
        maxReferenceImages: 6, maxBatchCount: 4, supportedRatios: OPENAI_RATIOS,
      }),
      makeModel('gpt-image-1.5', 'GPT Image 1.5', {
        imageEdit: true, maskInpaint: true, transparentBg: true,
        maxReferenceImages: 8, maxBatchCount: 4, supportedRatios: OPENAI_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'google-gemini-image',
    name: 'Google Gemini / Imagen',
    description: 'Nano Banana 2 / Pro 多模态生图改图与 Imagen 4 高保真摄影生图。',
    baseUrl: 'https://generativelanguage.googleapis.com/v1beta',
    authType: 'api-key-header',
    authHeader: 'x-goog-api-key',
    envVars: Object.freeze(['GEMINI_API_KEY', 'GOOGLE_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('gemini-3.1-flash-image-preview', 'Nano Banana 2 (Gemini 3.1 Flash Image)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 8, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('gemini-3-pro-image-preview', 'Nano Banana Pro (Gemini 3 Pro Image)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 8, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('imagen-4.0-ultra-generate-001', 'Imagen 4 Ultra', {
        supportsSeed: true, maxBatchCount: 1, supportedRatios: CORE_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('imagen-4.0-generate-001', 'Imagen 4', {
        supportsSeed: true, maxBatchCount: 4, supportedRatios: CORE_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'bfl-flux',
    name: 'Black Forest Labs FLUX',
    description: 'FLUX.2 Max / Pro 旗舰生图改图与 FLUX Kontext 精准编辑。',
    baseUrl: 'https://api.bfl.ai/v1',
    authType: 'api-key-header',
    authHeader: 'x-key',
    envVars: Object.freeze(['BFL_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('flux-2-max', 'FLUX.2 Max', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 6, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('flux-2-pro', 'FLUX.2 Pro', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('flux-kontext-max', 'FLUX Kontext Max', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('flux-pro-1.1-ultra', 'FLUX 1.1 Pro Ultra', {
        upscale: true, supportsSeed: true, maxReferenceImages: 1,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['2K', '4K'],
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'volcengine-ark',
    name: '字节火山方舟 / Seedream',
    description: '即梦 Seedream 4.5 / 4.0 与 SeedEdit，中文审美与高速出图。',
    baseUrl: 'https://ark.cn-beijing.volces.com/api/v3',
    authType: 'bearer',
    envVars: Object.freeze(['ARK_API_KEY', 'VOLCENGINE_ARK_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('doubao-seedream-4-5', 'Seedream 4.5', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 6, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }, { extraBody: { watermark: false } }),
      makeModel('doubao-seedream-4-0', 'Seedream 4.0', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 6, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }, { extraBody: { watermark: false } }),
      makeModel('doubao-seededit-3-0-i2i', 'SeedEdit 3.0 I2I', {
        textToImage: false, imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 1, supportedRatios: WIDE_RATIOS,
      }, { extraBody: { watermark: false } }),
    ]),
  }),

  Object.freeze({
    protocol: 'dashscope-wanx',
    name: '阿里百炼 / Qwen-Image & 万相',
    description: '通义万相 2.6 与 Qwen-Image Plus，擅长中文海报与文字排版。',
    baseUrl: 'https://dashscope.aliyuncs.com/api/v1',
    authType: 'bearer',
    envVars: Object.freeze(['DASHSCOPE_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('wan2.6-t2i', '万相 Wan 2.6 T2I', {
        upscale: true, supportsSeed: true, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('wan2.6-image', '万相 Wan 2.6 图像编辑', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 4, maxBatchCount: 4, supportedRatios: WIDE_RATIOS,
      }),
      makeModel('qwen-image-plus', 'Qwen-Image Plus', {
        imageEdit: true, supportsSeed: true, maxBatchCount: 4, supportedRatios: WIDE_RATIOS,
      }),
      makeModel('qwen-image-edit', 'Qwen-Image Edit', {
        textToImage: false, imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 3, maxBatchCount: 4, supportedRatios: WIDE_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'xai-imagine',
    name: 'xAI Grok Imagine',
    description: 'xAI Grok Imagine 最新生图与编辑接口，响应迅速。',
    baseUrl: 'https://api.x.ai/v1',
    authType: 'bearer',
    envVars: Object.freeze(['XAI_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('grok-imagine-image-pro', 'Grok Imagine Pro', {
        imageEdit: true, upscale: true, maxReferenceImages: 4, maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('grok-imagine-image', 'Grok Imagine Image', {
        imageEdit: true, maxReferenceImages: 2, maxBatchCount: 4, supportedRatios: WIDE_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'ideogram',
    name: 'Ideogram',
    description: '专业平面设计、Logo 与文字排版渲染，支持风格参考图与 Mask Edit。',
    baseUrl: 'https://api.ideogram.net/v1/ideogram-v3',
    authType: 'api-key-header',
    authHeader: 'Api-Key',
    envVars: Object.freeze(['IDEOGRAM_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('V_3', 'Ideogram v3', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 3, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('V_3_QUALITY', 'Ideogram v3 Quality', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 3, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('V_3_TURBO', 'Ideogram v3 Turbo', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 3, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'recraft',
    name: 'Recraft',
    description: 'Recraft v4 / v3 品牌设计风格与原生矢量 SVG 输出，适合图标与 UI 素材。',
    baseUrl: 'https://external.api.recraft.ai/v1',
    authType: 'bearer',
    envVars: Object.freeze(['RECRAFT_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('recraftv4', 'Recraft v4', {
        imageEdit: true, maskInpaint: true, upscale: true, maxReferenceImages: 2,
        maxBatchCount: 2, supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('recraftv3', 'Recraft v3', {
        imageEdit: true, maskInpaint: true, maxReferenceImages: 1,
        maxBatchCount: 2, supportedRatios: WIDE_RATIOS,
      }),
      makeModel('recraftv3_svg', 'Recraft v3 SVG (矢量)', {
        transparentBg: true, vectorSvg: true, maxBatchCount: 2,
        supportedRatios: WIDE_RATIOS, supportedResolutions: ['1K'],
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'stability-v2',
    name: 'Stability AI v2',
    description: 'SD 3.5 与 Stable Image Ultra/Core，自带局部重绘与高清放大端点。',
    baseUrl: 'https://api.stability.ai/v2beta/stable-image',
    authType: 'bearer',
    envVars: Object.freeze(['STABILITY_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('sd3.5-large', 'Stable Diffusion 3.5 Large', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 1, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('sd3.5-large-turbo', 'Stable Diffusion 3.5 Large Turbo', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 1, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('stable-image-ultra', 'Stable Image Ultra', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 1, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('stable-image-core', 'Stable Image Core', {
        maskInpaint: true, upscale: true, supportsSeed: true, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'fal-ai',
    name: 'fal.ai 聚合队列',
    description: '一站式异步队列调用 FLUX.2 Pro、Ideogram v3、Seedream 4.5 与 Recraft v4。',
    baseUrl: 'https://queue.fal.run',
    authType: 'api-key-header',
    authHeader: 'Authorization',
    authPrefix: 'Key ',
    envVars: Object.freeze(['FAL_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('fal-ai/flux-2-pro', 'FLUX.2 Pro (fal)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 4, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('fal-ai/flux-pro/kontext/max', 'FLUX Kontext Max (fal)', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 4, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('fal-ai/bytedance/seedream/v4/text-to-image', 'Seedream 4.0 (fal)', {
        supportsSeed: true, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('fal-ai/ideogram/v3', 'Ideogram v3 (fal)', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 3, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'replicate',
    name: 'Replicate',
    description: 'Prediction API，覆盖 FLUX.2、Imagen 4 与社区开源生图/LoRA 模型。',
    baseUrl: 'https://api.replicate.com/v1',
    authType: 'bearer',
    envVars: Object.freeze(['REPLICATE_API_TOKEN']),
    isLocal: false,
    models: Object.freeze([
      makeModel('black-forest-labs/flux-2-pro', 'FLUX.2 Pro (Replicate)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 4, supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('google/imagen-4-ultra', 'Imagen 4 Ultra (Replicate)', {
        supportsSeed: true, supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('black-forest-labs/flux-kontext-pro', 'FLUX Kontext Pro (Replicate)', {
        imageEdit: true, maskInpaint: true, supportsSeed: true,
        maxReferenceImages: 2, supportedRatios: STANDARD_RATIOS,
      }),
      makeModel('ideogram-ai/ideogram-v3-turbo', 'Ideogram v3 Turbo (Replicate)', {
        maskInpaint: true, supportsSeed: true, maxReferenceImages: 2,
        supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'openrouter-image',
    name: 'OpenRouter 多模态生图',
    description: '通过 Chat Completions modalities:["image","text"] 统一路由多模态绘图模型。',
    baseUrl: 'https://openrouter.ai/api/v1',
    authType: 'bearer',
    envVars: Object.freeze(['OPENROUTER_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('google/gemini-3-pro-image-preview', 'Nano Banana Pro (OpenRouter)', {
        imageEdit: true, maskInpaint: true, upscale: true, maxReferenceImages: 8,
        supportedRatios: STANDARD_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('openai/gpt-image-2', 'GPT Image 2 (OpenRouter)', {
        imageEdit: true, maskInpaint: true, transparentBg: true,
        maxReferenceImages: 8, supportedRatios: OPENAI_RATIOS, supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('black-forest-labs/flux-2-pro', 'FLUX.2 Pro (OpenRouter)', {
        imageEdit: true, supportsSeed: true, maxReferenceImages: 4, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'comfyui-local',
    name: '本地 ComfyUI',
    description: '连接本机 ComfyUI API（默认 127.0.0.1:8188），支持内置或自定义 Workflow JSON。',
    baseUrl: 'http://127.0.0.1:8188',
    authType: 'none',
    envVars: Object.freeze([]),
    isLocal: true,
    models: Object.freeze([
      makeModel('flux2-dev.safetensors', 'FLUX.2 Dev (ComfyUI)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 2, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('qwen-image.safetensors', 'Qwen-Image (ComfyUI)', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 2, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'sd-webui-local',
    name: '本地 SD WebUI / Forge',
    description: '连接本机 Automatic1111 / Forge API（默认 127.0.0.1:7860），支持 txt2img 与 img2img/inpaint。',
    baseUrl: 'http://127.0.0.1:7860',
    authType: 'none',
    envVars: Object.freeze([]),
    isLocal: true,
    models: Object.freeze([
      makeModel('default-checkpoint', '当前加载 Checkpoint', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 1, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
      }),
    ]),
  }),

  Object.freeze({
    protocol: 'openai-compatible',
    name: '自定义 OpenAI 兼容网关',
    description: '任意 OneAPI / NewAPI / LiteLLM / 硅基流动 / 自建中转服务，预置当前主流旗舰生图模型。',
    baseUrl: 'https://api.openai.com/v1',
    authType: 'bearer',
    envVars: Object.freeze(['OPENAI_API_KEY', 'DIMO_DRAW_API_KEY']),
    isLocal: false,
    models: Object.freeze([
      makeModel('gpt-image-2', 'GPT Image 2', {
        imageEdit: true, maskInpaint: true, upscale: true, transparentBg: true,
        maxReferenceImages: 8, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('gpt-image-2.6', 'GPT Image 2.6', {
        imageEdit: true, maskInpaint: true, upscale: true, transparentBg: true,
        maxReferenceImages: 8, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('gemini-3-pro-image-preview', 'Nano Banana Pro', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 8, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('flux-2-pro', 'FLUX.2 Pro', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 4, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
      makeModel('doubao-seedream-4-5', 'Seedream 4.5', {
        imageEdit: true, maskInpaint: true, upscale: true, supportsSeed: true,
        maxReferenceImages: 6, maxBatchCount: 4, supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ['1K', '2K', '4K'],
      }),
    ]),
  }),
]);

const PRESET_BY_PROTOCOL = new Map(PROVIDER_PRESETS.map((preset) => [preset.protocol, preset]));

/**
 * Look up a provider preset by protocol ID. Returns `null` if unknown.
 */
export function getPresetByProtocol(protocol) {
  if (typeof protocol !== 'string') return null;
  return PRESET_BY_PROTOCOL.get(protocol) ?? null;
}

function cloneModel(model) {
  const caps = model.capabilities ?? {};
  const cloned = {
    id: model.id,
    label: model.label,
    enabled: model.enabled !== false,
    capabilities: {
      textToImage: Boolean(caps.textToImage),
      imageEdit: Boolean(caps.imageEdit),
      maskInpaint: Boolean(caps.maskInpaint),
      upscale: Boolean(caps.upscale),
      transparentBg: Boolean(caps.transparentBg),
      vectorSvg: Boolean(caps.vectorSvg),
      supportsSeed: Boolean(caps.supportsSeed),
      maxReferenceImages: Number.isFinite(caps.maxReferenceImages) ? caps.maxReferenceImages : 0,
      maxBatchCount: Number.isFinite(caps.maxBatchCount) ? caps.maxBatchCount : 1,
      supportedRatios: Array.isArray(caps.supportedRatios) ? [...caps.supportedRatios] : ['1:1'],
      supportedResolutions: Array.isArray(caps.supportedResolutions) ? [...caps.supportedResolutions] : ['1K'],
    },
  };
  if (model.extraBody && typeof model.extraBody === 'object') {
    cloned.extraBody = { ...model.extraBody };
  }
  return cloned;
}

/**
 * Create a mutable, ready-to-save `ImageProviderProfile` from a catalog preset.
 */
export function createProfileFromPreset(protocol, overrides = {}) {
  const preset = getPresetByProtocol(protocol);
  if (!preset) {
    throw new Error(`Unknown image provider protocol: "${String(protocol)}"`);
  }
  const id = typeof overrides.id === 'string' && overrides.id.trim()
    ? overrides.id.trim()
    : `${preset.protocol}-default`;
  const secretRef = typeof overrides.secretRef === 'string'
    ? overrides.secretRef
    : preset.isLocal
      ? ''
      : `provider:${id}:apiKey`;

  const profile = {
    id,
    name: typeof overrides.name === 'string' && overrides.name.trim() ? overrides.name.trim() : preset.name,
    protocol: preset.protocol,
    enabled: overrides.enabled !== undefined ? Boolean(overrides.enabled) : true,
    baseUrl: typeof overrides.baseUrl === 'string' && overrides.baseUrl.trim()
      ? overrides.baseUrl.trim().replace(/\/+$/, '')
      : preset.baseUrl,
    secretRef,
    authType: overrides.authType ?? preset.authType,
    models: Array.isArray(overrides.models)
      ? overrides.models.map(cloneModel)
      : preset.models.map(cloneModel),
  };

  if (overrides.extraHeaders && typeof overrides.extraHeaders === 'object') {
    profile.extraHeaders = { ...overrides.extraHeaders };
  }
  if (overrides.timeoutSec !== undefined) profile.timeoutSec = overrides.timeoutSec;
  if (overrides.maxConcurrency !== undefined) profile.maxConcurrency = overrides.maxConcurrency;
  if (overrides.comfyWorkflowTemplate !== undefined) {
    profile.comfyWorkflowTemplate = overrides.comfyWorkflowTemplate;
  }
  return profile;
}

const DIMENSION_TABLE = {
  '1:1': { '1K': [1024, 1024], '2K': [2048, 2048], '4K': [4096, 4096] },
  '16:9': { '1K': [1024, 576], '2K': [2048, 1152], '4K': [3840, 2160] },
  '9:16': { '1K': [576, 1024], '2K': [1152, 2048], '4K': [2160, 3840] },
  '4:3': { '1K': [1024, 768], '2K': [2048, 1536], '4K': [4096, 3072] },
  '3:4': { '1K': [768, 1024], '2K': [1536, 2048], '4K': [3072, 4096] },
  '3:2': { '1K': [1152, 768], '2K': [2016, 1344], '4K': [3840, 2560] },
  '2:3': { '1K': [768, 1152], '2K': [1344, 2016], '4K': [2560, 3840] },
  '21:9': { '1K': [1344, 576], '2K': [2016, 864], '4K': [4032, 1728] },
  '4:5': { '1K': [896, 1120], '2K': [1536, 1920], '4K': [3072, 3840] },
  '5:4': { '1K': [1120, 896], '2K': [1920, 1536], '4K': [3840, 3072] },
};

const RECRAFT_SIZE_TABLE = {
  '1:1': '1024x1024',
  '16:9': '1820x1024',
  '9:16': '1024x1820',
  '4:3': '1365x1024',
  '3:4': '1024x1365',
  '3:2': '1536x1024',
  '2:3': '1024x1536',
  '21:9': '2048x1024',
  '4:5': '1024x1280',
  '5:4': '1280x1024',
};

function roundToMultiple(value, step = 16) {
  return Math.max(step, Math.round(value / step) * step);
}

/**
 * Resolve pixel dimensions and protocol-specific size tokens for a given
 * aspect ratio and resolution tier (`'1K' | '2K' | '4K'`).
 */
export function resolveDimensions(ratio = '1:1', resolution = '1K') {
  const normalizedRes = SUPPORTED_RESOLUTIONS.includes(resolution) ? resolution : '1K';
  const normalizedRatio = typeof ratio === 'string' && ratio.trim() ? ratio.trim() : '1:1';

  let width;
  let height;
  if (DIMENSION_TABLE[normalizedRatio]) {
    [width, height] = DIMENSION_TABLE[normalizedRatio][normalizedRes];
  } else {
    const match = /^(\d+(?:\.\d+)?)\s*[:xX/]\s*(\d+(?:\.\d+)?)$/.exec(normalizedRatio);
    const rw = match ? Number(match[1]) : 1;
    const rh = match ? Number(match[2]) : 1;
    const longEdge = normalizedRes === '4K' ? 3840 : normalizedRes === '2K' ? 2048 : 1024;
    if (rw >= rh && rw > 0 && rh > 0) {
      width = roundToMultiple(longEdge, 16);
      height = roundToMultiple((longEdge * rh) / rw, 16);
    } else if (rw > 0 && rh > 0) {
      height = roundToMultiple(longEdge, 16);
      width = roundToMultiple((longEdge * rw) / rh, 16);
    } else {
      width = longEdge;
      height = longEdge;
    }
  }

  let openaiSize = '1024x1024';
  let dalle3Size = '1024x1024';
  if (width > height) {
    openaiSize = '1536x1024';
    dalle3Size = '1792x1024';
  } else if (height > width) {
    openaiSize = '1024x1536';
    dalle3Size = '1024x1792';
  }

  return {
    width,
    height,
    ratio: normalizedRatio,
    resolution: normalizedRes,
    sizeString: `${width}x${height}`,
    openaiSize,
    dalle3Size,
    recraftSize: RECRAFT_SIZE_TABLE[normalizedRatio] ?? openaiSize,
    ideogramRatio: normalizedRatio.includes(':') ? normalizedRatio.replace(':', 'x') : '1x1',
  };
}

function isValidHttpUrl(value) {
  if (typeof value !== 'string' || !value.trim()) return false;
  try {
    const parsed = new URL(value.trim());
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

const VALID_AUTH_TYPES = new Set(['bearer', 'api-key-header', 'query', 'none']);

/**
 * Exhaustive, non-fail-fast validator for an array of `ImageProviderProfile` items.
 * Collects and returns ALL issues across all profiles and models in one pass.
 */
export function validateProviderProfiles(profiles) {
  const issues = [];
  const addIssue = (profileIndex, profileId, field, code, message, severity = 'error') => {
    issues.push({ profileIndex, profileId, field, severity, code, message });
  };

  if (!Array.isArray(profiles)) {
    addIssue(-1, '', 'providerProfiles', 'INVALID_PROFILES_LIST', 'providerProfiles must be an array.');
    return { valid: false, issues };
  }

  const seenProfileIds = new Map();

  profiles.forEach((profile, idx) => {
    const pid = typeof profile?.id === 'string' ? profile.id.trim() : '';

    if (!profile || typeof profile !== 'object' || Array.isArray(profile)) {
      addIssue(idx, '', `providerProfiles[${idx}]`, 'INVALID_PROFILE_OBJECT', `Profile at index ${idx} must be an object.`);
      return;
    }

    if (!pid) {
      addIssue(idx, '', 'id', 'MISSING_PROFILE_ID', `Profile at index ${idx} is missing a non-empty id.`);
    } else if (seenProfileIds.has(pid)) {
      addIssue(idx, pid, 'id', 'DUPLICATE_PROFILE_ID', `Duplicate profile id "${pid}" (first seen at index ${seenProfileIds.get(pid)}).`);
    } else {
      seenProfileIds.set(pid, idx);
    }

    if (typeof profile.name !== 'string' || !profile.name.trim()) {
      addIssue(idx, pid, 'name', 'MISSING_PROFILE_NAME', `Profile "${pid || idx}" is missing a display name.`);
    }

    const isMock = profile.protocol === 'mock-demo';
    const preset = getPresetByProtocol(profile.protocol);
    if (!preset && !isMock) {
      addIssue(idx, pid, 'protocol', 'UNKNOWN_PROTOCOL', `Unsupported protocol "${String(profile.protocol)}".`);
    }

    if (!isMock && !isValidHttpUrl(profile.baseUrl)) {
      addIssue(idx, pid, 'baseUrl', 'INVALID_BASE_URL', `Profile "${pid || idx}" has invalid baseUrl "${String(profile.baseUrl ?? '')}". Expected http(s) URL.`);
    }

    if (profile.authType !== undefined && !VALID_AUTH_TYPES.has(profile.authType)) {
      addIssue(idx, pid, 'authType', 'INVALID_AUTH_TYPE', `Invalid authType "${String(profile.authType)}".`);
    }

    const requiresSecret = !isMock && !(preset?.isLocal) && profile.authType !== 'none';
    if (requiresSecret && (typeof profile.secretRef !== 'string' || !profile.secretRef.trim())) {
      addIssue(idx, pid, 'secretRef', 'MISSING_SECRET_REF', `Profile "${pid || idx}" has no secretRef configured (will rely on environment variable fallback if set).`, 'warning');
    }

    if (profile.timeoutSec !== undefined && (typeof profile.timeoutSec !== 'number' || !Number.isFinite(profile.timeoutSec) || profile.timeoutSec < 5 || profile.timeoutSec > 600)) {
      addIssue(idx, pid, 'timeoutSec', 'INVALID_TIMEOUT', `timeoutSec must be a number between 5 and 600 (got ${String(profile.timeoutSec)}).`);
    }

    if (profile.maxConcurrency !== undefined && (!Number.isInteger(profile.maxConcurrency) || profile.maxConcurrency < 1 || profile.maxConcurrency > 16)) {
      addIssue(idx, pid, 'maxConcurrency', 'INVALID_CONCURRENCY', `maxConcurrency must be an integer between 1 and 16 (got ${String(profile.maxConcurrency)}).`);
    }

    if (profile.extraHeaders !== undefined) {
      if (!profile.extraHeaders || typeof profile.extraHeaders !== 'object' || Array.isArray(profile.extraHeaders)) {
        addIssue(idx, pid, 'extraHeaders', 'INVALID_EXTRA_HEADERS', 'extraHeaders must be a plain key-value object of strings.');
      } else {
        for (const [k, v] of Object.entries(profile.extraHeaders)) {
          if (typeof v !== 'string') {
            addIssue(idx, pid, `extraHeaders.${k}`, 'INVALID_HEADER_VALUE', `Header "${k}" value must be a string.`);
          }
        }
      }
    }

    if (typeof profile.comfyWorkflowTemplate === 'string' && profile.comfyWorkflowTemplate.trim()) {
      try {
        const parsed = JSON.parse(profile.comfyWorkflowTemplate);
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
          addIssue(idx, pid, 'comfyWorkflowTemplate', 'INVALID_COMFY_WORKFLOW', 'comfyWorkflowTemplate must be a JSON object.');
        }
      } catch (err) {
        addIssue(idx, pid, 'comfyWorkflowTemplate', 'INVALID_COMFY_WORKFLOW_JSON', `comfyWorkflowTemplate is not valid JSON: ${err.message}`);
      }
    }

    if (!Array.isArray(profile.models)) {
      addIssue(idx, pid, 'models', 'INVALID_MODELS_LIST', `Profile "${pid || idx}" models must be an array.`);
      return;
    }
    if (profile.models.length === 0) {
      addIssue(idx, pid, 'models', 'EMPTY_MODELS_LIST', `Profile "${pid || idx}" must configure at least one model.`);
      return;
    }

    const seenModelIds = new Set();
    profile.models.forEach((model, mIdx) => {
      const mField = `models[${mIdx}]`;
      if (!model || typeof model !== 'object' || Array.isArray(model)) {
        addIssue(idx, pid, mField, 'INVALID_MODEL_OBJECT', `Model at index ${mIdx} must be an object.`);
        return;
      }

      const mid = typeof model.id === 'string' ? model.id.trim() : '';
      if (!mid) {
        addIssue(idx, pid, `${mField}.id`, 'MISSING_MODEL_ID', `Model at index ${mIdx} is missing a non-empty id.`);
      } else if (seenModelIds.has(mid)) {
        addIssue(idx, pid, `${mField}.id`, 'DUPLICATE_MODEL_ID', `Duplicate model id "${mid}" in profile "${pid || idx}".`);
      } else {
        seenModelIds.add(mid);
      }

      if (typeof model.label !== 'string' || !model.label.trim()) {
        addIssue(idx, pid, `${mField}.label`, 'MISSING_MODEL_LABEL', `Model "${mid || mIdx}" is missing a display label.`);
      }

      const caps = model.capabilities;
      if (!caps || typeof caps !== 'object' || Array.isArray(caps)) {
        addIssue(idx, pid, `${mField}.capabilities`, 'MISSING_MODEL_CAPABILITIES', `Model "${mid || mIdx}" is missing a capabilities object.`);
        return;
      }
      if (!Array.isArray(caps.supportedRatios) || caps.supportedRatios.length === 0) {
        addIssue(idx, pid, `${mField}.capabilities.supportedRatios`, 'INVALID_SUPPORTED_RATIOS', `Model "${mid || mIdx}" must declare at least one supported ratio.`);
      }
      if (!Array.isArray(caps.supportedResolutions) || caps.supportedResolutions.length === 0 || caps.supportedResolutions.some((r) => !SUPPORTED_RESOLUTIONS.includes(r))) {
        addIssue(idx, pid, `${mField}.capabilities.supportedResolutions`, 'INVALID_SUPPORTED_RESOLUTIONS', `Model "${mid || mIdx}" supportedResolutions must be a non-empty subset of ['1K', '2K', '4K'].`);
      }
      if (!Number.isInteger(caps.maxBatchCount) || caps.maxBatchCount < 1) {
        addIssue(idx, pid, `${mField}.capabilities.maxBatchCount`, 'INVALID_MAX_BATCH_COUNT', `Model "${mid || mIdx}" maxBatchCount must be an integer >= 1.`);
      }
      if (!Number.isInteger(caps.maxReferenceImages) || caps.maxReferenceImages < 0) {
        addIssue(idx, pid, `${mField}.capabilities.maxReferenceImages`, 'INVALID_MAX_REFERENCE_IMAGES', `Model "${mid || mIdx}" maxReferenceImages must be an integer >= 0.`);
      }
    });
  });

  return {
    valid: issues.every((issue) => issue.severity !== 'error'),
    issues,
  };
}
