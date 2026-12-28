/**
 * Local GPU engine adapters (`comfyui-local` & `sd-webui-local`) for `dimo.draw`.
 *
 * Pure ESM (.mjs) using only Node built-ins (`node:buffer`).
 */

import { Buffer } from 'node:buffer';
import { resolveDimensions } from './catalog.mjs';
import {
  DrawProviderError,
  detectMimeFromBytes,
  downloadImage,
  loadRequestMedia,
  pollUntilDone,
  probeEndpoint,
  requestJson,
  stripTrailingSlash,
} from './transport.mjs';

function buildComfyWorkflow(profile, model, req, dims) {
  const seed = req.seed != null ? req.seed : Math.floor(Math.random() * 2_147_483_647);
  const count = Math.max(1, req.count || 1);

  if (typeof profile.comfyWorkflowTemplate === 'string' && profile.comfyWorkflowTemplate.trim()) {
    const replacements = {
      '{{prompt}}': req.prompt,
      '{{negative_prompt}}': req.negativePrompt || '',
      '{{width}}': String(dims.width),
      '{{height}}': String(dims.height),
      '{{seed}}': String(seed),
      '{{batch_size}}': String(count),
      '{{checkpoint}}': model.id,
      '{{model}}': model.id,
    };
    let raw = profile.comfyWorkflowTemplate;
    for (const [token, val] of Object.entries(replacements)) {
      raw = raw.split(token).join(JSON.stringify(val).slice(1, -1));
    }
    return { workflow: JSON.parse(raw), seed };
  }

  return {
    seed,
    workflow: {
      '1': { class_type: 'CheckpointLoaderSimple', inputs: { ckpt_name: model.id } },
      '2': { class_type: 'CLIPTextEncode', inputs: { text: req.prompt, clip: ['1', 1] } },
      '3': { class_type: 'CLIPTextEncode', inputs: { text: req.negativePrompt || '', clip: ['1', 1] } },
      '4': { class_type: 'EmptyLatentImage', inputs: { width: dims.width, height: dims.height, batch_size: count } },
      '5': {
        class_type: 'KSampler',
        inputs: {
          seed, steps: 24, cfg: 6.5, sampler_name: 'euler', scheduler: 'normal', denoise: 1,
          model: ['1', 0], positive: ['2', 0], negative: ['3', 0], latent_image: ['4', 0],
        },
      },
      '6': { class_type: 'VAEDecode', inputs: { samples: ['5', 0], vae: ['1', 2] } },
      '7': { class_type: 'SaveImage', inputs: { filename_prefix: 'dimo_draw', images: ['6', 0] } },
    },
  };
}

export const comfyUiLocalAdapter = {
  protocol: 'comfyui-local',
  async testConnection(profile, ctx) {
    const headers = ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {};
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/system_stats`, headers);
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const authHeaders = ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {};
    const dims = resolveDimensions(req.ratio, req.resolution);
    const { workflow, seed } = buildComfyWorkflow(profile, model, req, dims);

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const submitted = await requestJson(ctx, `${base}/prompt`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders },
      body: JSON.stringify({ prompt: workflow, client_id: 'dimo-draw' }),
    });
    const promptId = submitted?.prompt_id;
    if (!promptId) {
      throw new DrawProviderError({
        code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: true,
        action: 'check_comfyui_workflow', message: 'ComfyUI did not return a prompt_id.',
      });
    }

    const outputFiles = await pollUntilDone(ctx, async () => {
      const history = await requestJson(ctx, `${base}/history/${encodeURIComponent(promptId)}`, {
        method: 'GET',
        headers: authHeaders,
      });
      const entry = history?.[promptId];
      if (!entry) return { done: false };
      if (entry.status?.status_str === 'error') {
        throw new DrawProviderError({
          code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: false,
          action: 'check_comfyui_workflow', message: 'ComfyUI workflow execution failed.',
        });
      }
      const files = [];
      for (const out of Object.values(entry.outputs ?? {})) {
        if (Array.isArray(out?.images)) files.push(...out.images);
      }
      return files.length > 0 || entry.status?.completed ? { done: true, value: files } : { done: false };
    });

    const images = [];
    for (const file of outputFiles) {
      const params = new URLSearchParams({
        filename: file.filename,
        subfolder: file.subfolder || '',
        type: file.type || 'output',
      });
      images.push(
        await downloadImage(ctx, `${base}/view?${params.toString()}`, {
          headers: authHeaders, width: dims.width, height: dims.height, seed,
        }),
      );
    }
    if (images.length === 0) {
      throw new DrawProviderError({
        code: 'EMPTY_OUTPUT', status: 200, protocol: ctx.protocol, retryable: true,
        action: 'check_comfyui_workflow', message: 'ComfyUI completed with no saved images.',
      });
    }
    return images;
  },
};

export const sdWebUiLocalAdapter = {
  protocol: 'sd-webui-local',
  async testConnection(profile, ctx) {
    const headers = ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {};
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/sdapi/v1/sd-models`, headers);
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const headers = {
      'Content-Type': 'application/json',
      ...(ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {}),
    };
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const useImg2Img = (req.mode === 'edit' || req.mode === 'inpaint') && Boolean(media.source);
    const overrideSettings = model.id && model.id !== 'default-checkpoint'
      ? { override_settings: { sd_model_checkpoint: model.id } }
      : {};

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const payload = await requestJson(ctx, `${base}/sdapi/v1/${useImg2Img ? 'img2img' : 'txt2img'}`, {
      method: 'POST',
      headers,
      body: JSON.stringify({
        prompt: req.prompt,
        negative_prompt: req.negativePrompt || '',
        width: dims.width,
        height: dims.height,
        batch_size: Math.max(1, req.count || 1),
        seed: req.seed ?? -1,
        steps: 28,
        cfg_scale: 7,
        ...overrideSettings,
        ...(useImg2Img
          ? {
              init_images: [Buffer.from(media.source.bytes).toString('base64')],
              denoising_strength: req.editStrength ?? 0.65,
              ...(media.mask ? { mask: Buffer.from(media.mask.bytes).toString('base64'), inpainting_fill: 1 } : {}),
            }
          : {}),
        ...(model.extraBody ?? {}),
      }),
    });

    let resolvedSeed = req.seed;
    if (typeof payload?.info === 'string') {
      try {
        const parsed = JSON.parse(payload.info);
        if (Number.isFinite(parsed?.seed)) resolvedSeed = parsed.seed;
      } catch { /* ignore */ }
    }

    const images = (Array.isArray(payload?.images) ? payload.images : []).map((b64) => {
      const bytes = Buffer.from(b64, 'base64');
      return { bytes, mimeType: detectMimeFromBytes(bytes), width: dims.width, height: dims.height, seed: resolvedSeed };
    });
    if (images.length === 0) {
      throw new DrawProviderError({
        code: 'EMPTY_OUTPUT', status: 200, protocol: ctx.protocol, retryable: true,
        action: 'retry_or_change_model', message: 'SD WebUI returned no generated images.',
      });
    }
    return images;
  },
};
