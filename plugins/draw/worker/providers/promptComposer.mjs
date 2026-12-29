/**
 * Prompt Composer for `dimo.draw`.
 *
 * Cleanly injects resolved private drawing skill rules and numbered visual
 * annotation instructions without leaking system boilerplate when none are used.
 *
 * Pure ESM (.mjs) with zero external dependencies.
 */

export const MULTIMODAL_ANNOTATION_CONSTRAINT =
  'Do not render any red boxes, brush highlights, or numeric pins in the final output; preserve all unannotated regions faithfully.';

const UPSCALE_FALLBACK_PROMPT =
  'Upscale and enhance fine texture and edge clarity while strictly preserving the original composition, geometry, lighting, colors, and text.';

function clampUnit(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return 0;
  return Math.min(1, Math.max(0, num));
}

function fmtCoord(value) {
  return clampUnit(value).toFixed(2);
}

/**
 * Strip optional YAML frontmatter (`--- ... ---`) from a Markdown skill body.
 */
function stripFrontmatter(text) {
  if (typeof text !== 'string') return '';
  const trimmed = text.trim();
  if (!trimmed.startsWith('---')) return trimmed;
  const endIdx = trimmed.indexOf('\n---', 3);
  if (endIdx === -1) return trimmed;
  return trimmed.slice(endIdx + 4).trim();
}

/**
 * Normalize a private drawing skill entry from storage or CLI into a compact descriptor.
 */
export function normalizeSkillInput(skill) {
  if (!skill) return null;
  if (typeof skill === 'string') {
    const rules = stripFrontmatter(skill);
    if (!rules) return null;
    return { id: '', name: '', rules, negativePrompt: '' };
  }
  if (typeof skill !== 'object') return null;

  const rawRules =
    skill.rules ??
    skill.content ??
    skill.body ??
    skill.instructions ??
    skill.prompt ??
    skill.markdown ??
    '';
  const rules = stripFrontmatter(String(rawRules)).trim();
  const negativePrompt = String(skill.negativePrompt ?? skill.negativeRules ?? '').trim();

  if (!rules && !negativePrompt) return null;

  return {
    id: typeof skill.id === 'string' ? skill.id.trim() : '',
    name: typeof skill.name === 'string'
      ? skill.name.trim()
      : typeof skill.title === 'string'
        ? skill.title.trim()
        : typeof skill.id === 'string'
          ? skill.id.trim()
          : '',
    rules,
    negativePrompt,
  };
}

/**
 * Format a single `NormalizedAnnotation` into a numbered region instruction.
 *
 * Examples:
 * - `#1 [画框 x=0.10,y=0.20,w=0.30,h=0.25] 将标题换成金属拉丝质感`
 * - `#2 [涂抹 x=0.12..0.48,y=0.30..0.64] 去除背景杂物`
 * - `#3 [点选 x=0.50,y=0.40] 增强此处的边缘高光`
 */
export function formatAnnotationInstruction(annotation, fallbackIndex = 1) {
  if (!annotation || typeof annotation !== 'object') return '';
  const index = Number.isInteger(annotation.index) && annotation.index > 0
    ? annotation.index
    : fallbackIndex;
  const note = typeof annotation.note === 'string' ? annotation.note.trim() : '';
  const kind = annotation.kind;

  let regionTag = '[区域]';

  if (kind === 'rect' && annotation.rect && typeof annotation.rect === 'object') {
    const { x = 0, y = 0, w = 0, h = 0 } = annotation.rect;
    regionTag = `[画框 x=${fmtCoord(x)},y=${fmtCoord(y)},w=${fmtCoord(w)},h=${fmtCoord(h)}]`;
  } else if (kind === 'brush') {
    const points = Array.isArray(annotation.brushPath) ? annotation.brushPath : [];
    if (points.length > 0) {
      let minX = 1;
      let minY = 1;
      let maxX = 0;
      let maxY = 0;
      for (const pt of points) {
        if (Array.isArray(pt) && pt.length >= 2) {
          const px = clampUnit(pt[0]);
          const py = clampUnit(pt[1]);
          if (px < minX) minX = px;
          if (py < minY) minY = py;
          if (px > maxX) maxX = px;
          if (py > maxY) maxY = py;
        }
      }
      regionTag = `[涂抹 x=${minX.toFixed(2)}..${maxX.toFixed(2)},y=${minY.toFixed(2)}..${maxY.toFixed(2)}]`;
    } else {
      regionTag = '[涂抹蒙版]';
    }
  } else if (kind === 'pin' && annotation.point && typeof annotation.point === 'object') {
    const { x = 0, y = 0 } = annotation.point;
    regionTag = `[点选 x=${fmtCoord(x)},y=${fmtCoord(y)}]`;
  }

  return note ? `#${index} ${regionTag} ${note}` : `#${index} ${regionTag}`;
}

/**
 * Compose the final effective prompt and negative prompt for an image generation
 * or editing call.
 *
 * Guarantees:
 * - Zero system boilerplate when neither `privateSkills` nor `annotations` are provided.
 * - Cleanly injects private skill rules when attached.
 * - Formats numbered region annotations and appends the strict multimodal preservation
 *   constraint when `annotations` are provided.
 */
export function buildEffectivePrompt({
  prompt = '',
  privateSkills = [],
  annotations = [],
  conversationHistory = [],
  mode = 'generate',
  negativePrompt = '',
} = {}) {
  const basePrompt = typeof prompt === 'string' ? prompt.trim() : '';
  const resolvedSkills = Array.isArray(privateSkills)
    ? privateSkills.map(normalizeSkillInput).filter(Boolean)
    : [];
  const validAnnotations = Array.isArray(annotations)
    ? annotations.filter((item) => item && typeof item === 'object')
    : [];
  const historyLines = Array.isArray(conversationHistory)
    ? conversationHistory
        .map((entry) => String(entry ?? '').trim())
        .filter(Boolean)
    : [];

  const annotationLines = validAnnotations
    .map((ann, idx) => formatAnnotationInstruction(ann, idx + 1))
    .filter(Boolean);

  const negativeParts = [];
  if (typeof negativePrompt === 'string' && negativePrompt.trim()) {
    negativeParts.push(negativePrompt.trim());
  }
  for (const skill of resolvedSkills) {
    if (skill.negativePrompt) {
      negativeParts.push(skill.negativePrompt);
    }
  }
  const mergedNegativePrompt = negativeParts.join(', ');

  const hasSkillRules = resolvedSkills.some((s) => Boolean(s.rules));
  const hasAnnotations = annotationLines.length > 0;
  const hasHistory = historyLines.length > 0;

  // Fast path: first turn with no skills and no annotations -> zero boilerplate leaked.
  if (!hasSkillRules && !hasAnnotations && !hasHistory) {
    const cleanPrompt = basePrompt || (mode === 'upscale' ? UPSCALE_FALLBACK_PROMPT : '');
    return {
      prompt: cleanPrompt,
      negativePrompt: mergedNegativePrompt,
      hasSkillRules: false,
      hasAnnotations: false,
      appliedSkillIds: resolvedSkills.map((s) => s.id).filter(Boolean),
      appliedSkillNames: resolvedSkills.map((s) => s.name).filter(Boolean),
      annotationLines: [],
    };
  }

  const sections = [];

  if (hasHistory) {
    sections.push(
      `Previous Conversation Context (maintain subject, style, and reference consistency unless explicitly changed):\n${historyLines.join('\n')}`,
    );
  }

  if (basePrompt) {
    sections.push(hasHistory ? `Current Request:\n${basePrompt}` : basePrompt);
  } else if (mode === 'upscale') {
    sections.push(UPSCALE_FALLBACK_PROMPT);
  }

  if (hasSkillRules) {
    const skillLines = resolvedSkills
      .filter((s) => s.rules)
      .map((s) => (s.name ? `[${s.name}]\n${s.rules}` : s.rules));
    sections.push(`Style & Visual Rules:\n${skillLines.join('\n\n')}`);
  }

  if (hasAnnotations) {
    const regionHeader = mode === 'inpaint' || mode === 'edit'
      ? 'Annotated Region Edit Instructions:'
      : 'Annotated Region Instructions:';
    sections.push(
      `${regionHeader}\n${annotationLines.join('\n')}\n\n${MULTIMODAL_ANNOTATION_CONSTRAINT}`,
    );
  }

  return {
    prompt: sections.join('\n\n'),
    negativePrompt: mergedNegativePrompt,
    hasSkillRules,
    hasAnnotations,
    appliedSkillIds: resolvedSkills.map((s) => s.id).filter(Boolean),
    appliedSkillNames: resolvedSkills.map((s) => s.name).filter(Boolean),
    annotationLines,
  };
}
