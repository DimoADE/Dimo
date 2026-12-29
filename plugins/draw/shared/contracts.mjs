/**
 * Shared pure-ESM domain constants, starter catalogs, and helpers for `dimo.draw`.
 * Imported by both the Node stdio worker and the React studio/settings UI.
 */

export const PLUGIN_ID = 'dimo.draw';

export const ASPECT_RATIOS = Object.freeze([
  '1:1',
  '16:9',
  '4:3',
  '3:4',
  '9:16',
  '3:2',
  '2:3',
  '21:9',
]);

export const RESOLUTIONS = Object.freeze(['1K', '2K', '4K']);

export const DEFAULT_DRAW_CONFIG = Object.freeze({
  defaultGenerateProfileId: '',
  defaultGenerateModelId: '',
  defaultEditProfileId: '',
  defaultEditModelId: '',
  defaultUpscaleProfileId: '',
  defaultUpscaleModelId: '',
  maxConcurrency: 3,
  requestTimeoutSec: 120,
  autoSaveSnapshotMs: 1500,
  defaultExportDir: 'assets/images',
  providerProfiles: Object.freeze([]),
});

export const DEFAULT_COMPOSER_PARAMS = Object.freeze({
  profileId: '',
  modelId: '',
  ratio: '16:9',
  resolution: '2K',
  count: 2,
  transparentBg: false,
  lockSeed: false,
  seed: null,
  editStrength: 0.75,
});

export const DEFAULT_PRIVATE_SKILLS = Object.freeze([
  Object.freeze({
    id: 'sk-swiss-grid',
    name: '极简瑞士构图',
    category: '构图',
    summary: '严格非对称网格、充足呼吸留白与克制几何秩序。',
    tags: Object.freeze(['瑞士设计', '网格', '留白', '极简']),
    rules: [
      '- 采用 12 列隐式瑞士国际主义网格对齐主体与视觉锚点，保持明确主次层级。',
      '- 画幅至少保留 35% 纯净负空间，禁止无意义的装饰线条、渐变光斑或堆砌元素。',
      '- 主体边缘利落清晰，视角优先正交或轻微 15° 工业设计三视图角度。',
    ].join('\n'),
    promptFragment:
      'Swiss international typographic grid composition, clean geometric balance, generous negative space (35%+), crisp silhouettes, zero decorative clutter',
    builtin: true,
  }),
  Object.freeze({
    id: 'sk-industrial-grey',
    name: '低饱和工业灰调',
    category: '色调',
    summary: '冷静中性灰阶搭配单一克制主色，杜绝霓虹过曝与高饱和糖果色。',
    tags: Object.freeze(['低饱和', '中性灰', '工业风', 'Tahoe']),
    rules: [
      '- 整体色域锁定中性冷灰与暖石阶梯（#F4F4F4 至 #1B1B1B），饱和度控制在 15% 以下。',
      '- 全画幅最多允许 1 处低饱和强调色（如钴蓝、陶土橙或鼠尾草绿），占比不超过 8%。',
      '- 保持暗部层次通透、高光不过曝，呈现哑光阳极氧化铝、陶瓷与纸面触感。',
    ].join('\n'),
    promptFragment:
      'muted industrial neutral grey color palette, restrained tonal gradation from matte off-white to deep charcoal, at most one subtle muted accent (<8%), no neon or oversaturated colors',
    builtin: true,
  }),
  Object.freeze({
    id: 'sk-three-layer-depth',
    name: '三层景深图层划分',
    category: '图层',
    summary: '前景遮挡锚点、中景锐利核心主体、远景柔和大气透视分离。',
    tags: Object.freeze(['景深', '前景中景远景', '空间层次']),
    rules: [
      '- 严格区分三层空间：前景（轻度柔焦的几何边缘或材质切面）、中景（核心焦点主体，锐度最高）、远景（低对比大气退晕背景）。',
      '- 三层之间通过明度差与微弱空气透视建立分离感，确保主体一眼可读且易于后续局部抠图或标注修改。',
      '- 避免前景遮挡主体关键识别特征，远景不出现抢夺焦点的杂乱文字或高频纹理。',
    ].join('\n'),
    promptFragment:
      'distinct three-plane spatial depth separation: subtle soft-focus foreground framing, tack-sharp hero subject in midground, clean low-contrast atmospheric background',
    builtin: true,
  }),
  Object.freeze({
    id: 'sk-macro-softbox',
    name: '微距柔光箱布光',
    category: '布光',
    summary: '顶侧大型柔光箱漫反射主光、平滑材质高光过渡与干净接触阴影。',
    tags: Object.freeze(['影棚布光', '柔光箱', '产品摄影', '微距']),
    rules: [
      '- 使用 45° 顶侧大型柔光箱作为主光，辅以对侧微弱白色反光板补光，形成平滑渐变的高光带。',
      '- 物体底部保留细腻真实的接触阴影（ambient occlusion），无生硬多向重影。',
      '- 还原微米级表面肌理（喷砂金属、磨砂玻璃、织物经纬），等效 85mm–100mm 微距镜头无广角畸变。',
    ].join('\n'),
    promptFragment:
      'studio macro softbox lighting, large overhead diffused key light at 45 degrees, gentle white bounce fill, crisp natural contact shadows, realistic micro-surface textures, 90mm macro lens with zero distortion',
    builtin: true,
  }),
]);

export const DEFAULT_TEMPLATES = Object.freeze([
  Object.freeze({
    id: 'tpl-product-hero',
    name: '产品发布主视觉',
    category: '产品视觉',
    summary: '适合官网 Hero、Release Note 封面与硬件/软件主视觉展示。',
    prompt:
      '为 {{产品名称}} 拍摄一张高端产品主视觉渲染图，主体采用 {{核心材质}} 工艺细节，置身于 {{背景氛围}} 环境中，构图克制利落，具备真实影棚质感。',
    variables: Object.freeze([
      Object.freeze({
        key: '产品名称',
        label: '产品名称',
        placeholder: '例如：模块化桌面声卡',
        defaultValue: '极简桌面控制器',
      }),
      Object.freeze({
        key: '核心材质',
        label: '核心材质',
        placeholder: '例如：喷砂阳极氧化铝与磨砂玻璃',
        defaultValue: '喷砂阳极氧化铝与哑光陶瓷',
      }),
      Object.freeze({
        key: '背景氛围',
        label: '背景氛围',
        placeholder: '例如：浅灰石材台面与柔和漫射日光',
        defaultValue: '浅灰极简建筑台面与柔光阴影',
      }),
    ]),
    ratio: '16:9',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-swiss-grid', 'sk-macro-softbox']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-ui-icon-pack',
    name: '极简桌面应用图标',
    category: '图标资产',
    summary: '生成统一透视、材质与透明底的高清 UI / 插件图标。',
    prompt:
      '设计一枚现代桌面端应用图标，核心视觉符号为 {{主体符号}}，主色调采用 {{主色调}}，表面呈现 {{材质风格}} 细腻质感，居中对称，边缘锐利干净，无文字水印。',
    variables: Object.freeze([
      Object.freeze({
        key: '主体符号',
        label: '主体符号',
        placeholder: '例如：精密机械快门或折纸棱镜',
        defaultValue: '几何画笔与微距取景框',
      }),
      Object.freeze({
        key: '主色调',
        label: '主色调',
        placeholder: '例如：石墨黑配克制钴蓝',
        defaultValue: '石墨灰配珍珠白高光',
      }),
      Object.freeze({
        key: '材质风格',
        label: '材质风格',
        placeholder: '例如：半哑光磨砂树脂与拉丝金属',
        defaultValue: '细腻哑光陶瓷与阳极金属切边',
      }),
    ]),
    ratio: '1:1',
    resolution: '2K',
    count: 2,
    transparentBg: true,
    skillIds: Object.freeze(['sk-swiss-grid', 'sk-industrial-grey']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-editorial-poster',
    name: '科技专题竖版海报',
    category: '海报排版',
    summary: '面向发布会、技术分享与专栏封面的三层景深竖版海报。',
    prompt:
      '创作一张主题为「{{主标题}}」的现代科技专题海报，以 {{视觉隐喻}} 作为中景核心意象，整体呈现 {{画幅氛围}}，上方预留简洁标题留白区域，画面精致且层次分明。',
    variables: Object.freeze([
      Object.freeze({
        key: '主标题',
        label: '主标题',
        placeholder: '例如：Design Systems 2026',
        defaultValue: 'AI Craftsmanship',
      }),
      Object.freeze({
        key: '视觉隐喻',
        label: '视觉隐喻',
        placeholder: '例如：悬浮的透明光学棱镜阵列',
        defaultValue: '精密悬浮的光学玻璃与金属刻度尺',
      }),
      Object.freeze({
        key: '画幅氛围',
        label: '画幅氛围',
        placeholder: '例如：静谧晨光美术馆感',
        defaultValue: '冷静静谧的现代工业展厅光影',
      }),
    ]),
    ratio: '3:4',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-three-layer-depth', 'sk-industrial-grey']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-architecture-daylight',
    name: '极简建筑光影空间',
    category: '建筑空间',
    summary: '清水混凝土与自然斜射日光的极简几何建筑摄影。',
    prompt:
      '极简主义现代建筑室内空间摄影，{{建筑材质}} 墙面与柔和的 {{日光角度}} 几何投影交错，空气感通透，广角中景构图，静谧克制。',
    variables: Object.freeze([
      Object.freeze({ key: '建筑材质', label: '建筑材质', placeholder: '清水混凝土与温润白橡木', defaultValue: '清水混凝土与浅米色洞石' }),
      Object.freeze({ key: '日光角度', label: '日光角度', placeholder: '午后斜射百叶光束', defaultValue: '清晨 35° 斜射自然天光' }),
    ]),
    ratio: '4:3',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-swiss-grid', 'sk-three-layer-depth']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-botanical-ceramic',
    name: '侘寂陶器与植物静物',
    category: '静物摄影',
    summary: '暖调陶土器皿与枯枝绿叶的自然柔光静物画。',
    prompt:
      '侘寂美学静物摄影，手工粗陶 {{器皿造型}} 中插有一枝 {{植物元素}}，置于浅亚麻纹理台面，窗边散射柔光，细腻颗粒质感与克制低饱和暖灰影调。',
    variables: Object.freeze([
      Object.freeze({ key: '器皿造型', label: '器皿造型', placeholder: '哑光米白宽口陶瓶', defaultValue: '哑光米灰手工陶瓶' }),
      Object.freeze({ key: '植物元素', label: '植物元素', placeholder: '一枝银叶尤加利', defaultValue: '一枝疏朗青绿马醉木' }),
    ]),
    ratio: '3:4',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-macro-softbox']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-isometric-glass',
    name: '等距半透明玻璃模块',
    category: '3D 渲染',
    summary: '适用于 SaaS 功能介绍与架构示意的磨砂玻璃等距 3D 渲染。',
    prompt:
      '现代科技产品 3D 等距视图渲染，悬浮排列的半透明磨砂玻璃与拉丝铝材质 {{功能模块}}，柔和漫反射全局光照，纯净浅白背景，精密工业渲染质感。',
    variables: Object.freeze([
      Object.freeze({ key: '功能模块', label: '功能模块', placeholder: '多层数据节点与光学棱镜', defaultValue: '多层模块卡片与光学玻璃棱镜' }),
    ]),
    ratio: '16:9',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-swiss-grid', 'sk-macro-softbox']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-packaging-minimal',
    name: '高端极简品牌包装',
    category: '包装设计',
    summary: '香氛、咖啡与护肤品类的极简压纹纸盒与瓶身陈列。',
    prompt:
      '高端极简品牌包装棚拍，{{包装主体}} 采用细腻压纹特种纸与哑光玻璃瓶身，陈列于浅灰石膏几何展台，柔和顶侧柔光箱布光，高级留白与干净投影。',
    variables: Object.freeze([
      Object.freeze({ key: '包装主体', label: '包装主体', placeholder: '冷萃精品咖啡礼盒与琥珀玻璃瓶', defaultValue: '极简香氛礼盒与磨砂玻璃瓶' }),
    ]),
    ratio: '4:3',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-macro-softbox', 'sk-industrial-grey']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-cyber-reflection',
    name: '雨夜霓虹电影氛围',
    category: '电影剧照',
    summary: '雨后湿润街道倒影与青橙电影感暗调光影。',
    prompt:
      '电影宽银幕剧照，雨夜都市街角，{{画面主体}} 站在湿润反光路面旁，远处柔和青蓝色与暖琥珀灯光在地面形成细腻倒影，35mm 变形宽银幕镜头景深。',
    variables: Object.freeze([
      Object.freeze({ key: '画面主体', label: '画面主体', placeholder: '撑着透明雨伞的背影', defaultValue: '复古未来感流线轿跑' }),
    ]),
    ratio: '21:9',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-three-layer-depth']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-ink-landscape',
    name: '新中式留白水墨山岚',
    category: '东方美学',
    summary: '淡墨远山、云雾留白与细腻宣纸肌理的现代东方意境。',
    prompt:
      '现代极简新中式水墨意境画，{{山水意象}} 隐现于层叠淡墨云雾之间，大面积柔和宣纸留白，墨韵由浅灰至焦墨自然晕染，点缀一抹克制朱砂印韵。',
    variables: Object.freeze([
      Object.freeze({ key: '山水意象', label: '山水意象', placeholder: '远山叠嶂与一叶孤舟', defaultValue: '晨雾重峦与孤松飞檐' }),
    ]),
    ratio: '16:9',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-three-layer-depth']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-fashion-studio',
    name: '极简时装杂志大片',
    category: '时尚大片',
    summary: '纯色无缝背景纸与雕塑感侧光的杂志级人像棚拍。',
    prompt:
      '现代高端时装杂志影棚大片，模特身着 {{服装廓形}}，置身浅暖灰无缝背景纸前，干净利落的雕塑感侧光勾勒面料垂坠纹理，中画幅胶片柔和质感。',
    variables: Object.freeze([
      Object.freeze({ key: '服装廓形', label: '服装廓形', placeholder: '炭灰色廓形羊毛大衣', defaultValue: '象牙白极简剪裁风衣' }),
    ]),
    ratio: '3:4',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-industrial-grey']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-food-overhead',
    name: '杂志俯拍料理美学',
    category: '美食摄影',
    summary: '自然晨光下的极简餐桌俯拍与克制摆盘构图。',
    prompt:
      '高级生活杂志美食俯拍，手工哑光釉面餐盘中精致盛放 {{料理名称}}，搭配亚麻餐巾与银质餐具，浅石材桌面，清透自然窗光与柔和阴影，色彩真实诱人。',
    variables: Object.freeze([
      Object.freeze({ key: '料理名称', label: '料理名称', placeholder: '无花果酸面包与手冲咖啡', defaultValue: '抹茶巴斯克蛋糕与手冲拿铁' }),
    ]),
    ratio: '1:1',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-swiss-grid']),
    builtin: true,
  }),
  Object.freeze({
    id: 'tpl-abstract-wave',
    name: '丝绸流体极简壁纸',
    category: '抽象壁纸',
    summary: '丝滑多层磨砂丝绸波浪，适合桌面壁纸与 Keynote 背景。',
    prompt:
      '极简抽象 3D 丝绸流体壁纸，{{主色系}} 层次柔和过渡的半透明磨砂曲面波浪，细腻光线折射与丝绒般光滑肌理，大面积纯净留白，4K 桌面级精致观感。',
    variables: Object.freeze([
      Object.freeze({ key: '主色系', label: '主色系', placeholder: '雾灰与冰川浅蓝', defaultValue: '珍珠白、浅银灰与柔和钴蓝' }),
    ]),
    ratio: '16:9',
    resolution: '2K',
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(['sk-industrial-grey']),
    builtin: true,
  }),
]);

function clampInt(value, fallback, min, max) {
  const num = Number(value);
  if (!Number.isFinite(num)) return fallback;
  return Math.min(max, Math.max(min, Math.round(num)));
}

function asTrimmedString(value, fallback = '') {
  return typeof value === 'string' ? value.trim() : fallback;
}

/**
 * Normalizes raw config loaded from config.json or host settings storage into
 * a safe, schema-compliant object without mutating the input.
 */
export function normalizeDrawConfig(raw) {
  const source = raw && typeof raw === 'object' && !Array.isArray(raw) ? raw : {};
  const defaultExportDir =
    asTrimmedString(source.defaultExportDir, DEFAULT_DRAW_CONFIG.defaultExportDir) ||
    DEFAULT_DRAW_CONFIG.defaultExportDir;

  const providerProfiles = Array.isArray(source.providerProfiles)
    ? source.providerProfiles
        .filter((item) => item && typeof item === 'object' && !Array.isArray(item))
        .map((profile) => ({
          ...profile,
          models: Array.isArray(profile.models)
            ? profile.models
                .filter((m) => m && typeof m === 'object' && !Array.isArray(m))
                .map((m) => ({ ...m }))
            : [],
        }))
    : [];

  return {
    defaultGenerateProfileId: asTrimmedString(source.defaultGenerateProfileId),
    defaultGenerateModelId: asTrimmedString(source.defaultGenerateModelId),
    defaultEditProfileId: asTrimmedString(source.defaultEditProfileId),
    defaultEditModelId: asTrimmedString(source.defaultEditModelId),
    defaultUpscaleProfileId: asTrimmedString(source.defaultUpscaleProfileId),
    defaultUpscaleModelId: asTrimmedString(source.defaultUpscaleModelId),
    maxConcurrency: clampInt(source.maxConcurrency, DEFAULT_DRAW_CONFIG.maxConcurrency, 1, 8),
    requestTimeoutSec: clampInt(
      source.requestTimeoutSec,
      DEFAULT_DRAW_CONFIG.requestTimeoutSec,
      15,
      600,
    ),
    autoSaveSnapshotMs: clampInt(
      source.autoSaveSnapshotMs,
      DEFAULT_DRAW_CONFIG.autoSaveSnapshotMs,
      500,
      10000,
    ),
    defaultExportDir,
    providerProfiles,
  };
}

/**
 * Extracts deduplicated `$SkillName` tokens from prompt text while preserving
 * order of first appearance. Ignores numeric currency tokens like `$100` and
 * escaped/doubled `$$token`.
 */
export function extractSkillTokens(text) {
  if (typeof text !== 'string' || text.length === 0) {
    return [];
  }
  const seen = new Set();
  const tokens = [];
  const regex = /(?<![A-Za-z0-9_$])\$([\p{L}_][\p{L}\p{N}_-]*)/gu;
  let match;
  while ((match = regex.exec(text)) !== null) {
    const token = match[1];
    if (token && !seen.has(token)) {
      seen.add(token);
      tokens.push(token);
    }
  }
  return tokens;
}

/**
 * Substitutes `{{variable}}` placeholders inside a template prompt string
 * (or template object with `.prompt`). Unprovided keys stay intact so callers
 * can inspect missing slots or display previews cleanly.
 */
export function interpolateTemplatePrompt(template, vars = {}) {
  const source =
    typeof template === 'string'
      ? template
      : template && typeof template === 'object' && typeof template.prompt === 'string'
        ? template.prompt
        : '';
  if (!source) return '';
  const map = vars && typeof vars === 'object' && !Array.isArray(vars) ? vars : {};
  return source.replace(/\{\{\s*([^{}]+?)\s*\}\}/gu, (fullMatch, rawKey) => {
    const key = rawKey.trim();
    if (!Object.prototype.hasOwnProperty.call(map, key)) {
      return fullMatch;
    }
    const val = map[key];
    if (val === undefined || val === null) {
      return fullMatch;
    }
    return String(val);
  });
}

/**
 * Computes deterministic initial canvas node coordinates on a regular grid.
 */
export function computeGridNodePosition(
  index,
  colWidth = 356,
  rowHeight = 266,
  cols = 2,
) {
  const safeIndex = Math.max(0, Math.floor(Number(index) || 0));
  const safeCols = Math.max(1, Math.floor(Number(cols) || 2));
  const safeColWidth = Number.isFinite(Number(colWidth)) ? Number(colWidth) : 356;
  const safeRowHeight = Number.isFinite(Number(rowHeight)) ? Number(rowHeight) : 266;
  const col = safeIndex % safeCols;
  const row = Math.floor(safeIndex / safeCols);
  return {
    x: col * safeColWidth,
    y: row * safeRowHeight,
  };
}
