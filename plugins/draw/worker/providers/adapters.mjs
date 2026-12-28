/**
 * Unified HTTP Adapters for all 15 Mainstream Image Provider Protocols
 * plus explicit `mock-demo` test/preview protocol.
 *
 * Pure ESM (.mjs) using only Node built-ins (`node:buffer`) and injectable `fetchImpl`.
 */

import { Buffer } from 'node:buffer';
import { resolveDimensions } from './catalog.mjs';
import { comfyUiLocalAdapter, sdWebUiLocalAdapter } from './localAdapters.mjs';
import { buildEffectivePrompt } from './promptComposer.mjs';
import {
  DEFAULT_TEST_TIMEOUT_MS,
  DEFAULT_TIMEOUT_MS,
  DrawProviderError,
  assertApiKeyPresent,
  classifyHttpError,
  createAbortHelper,
  detectMimeFromBytes,
  doFetch,
  downloadImage,
  extractOpenAiLikeData,
  isLocalOrNoAuth,
  loadRequestMedia,
  mockDemoAdapter,
  pollUntilDone,
  probeEndpoint,
  redactSecret,
  requestJson,
  resolveProfileApiKey,
  stripTrailingSlash,
  toBlob,
  toDataUri,
} from './transport.mjs';

export { DrawProviderError, resolveProfileApiKey };

function emptyOutputError(protocol, message, action = 'retry_or_change_model') {
  return new DrawProviderError({
    code: 'EMPTY_OUTPUT', status: 200, protocol, retryable: true, action, message,
  });
}

/* -------------------------------------------------------------------------- */
/* 1 & 15. OpenAI Images & OpenAI-Compatible Gateways                         */
/* -------------------------------------------------------------------------- */

function makeOpenAiAdapter(protocol) {
  return {
    protocol,
    async testConnection(profile, ctx) {
      const base = stripTrailingSlash(profile.baseUrl);
      const headers = ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {};
      return probeEndpoint(ctx, `${base}/models`, headers);
    },
    async execute(profile, model, req, ctx) {
      const base = stripTrailingSlash(profile.baseUrl);
      const headers = ctx.apiKey ? { Authorization: `Bearer ${ctx.apiKey}` } : {};
      const dims = resolveDimensions(req.ratio, req.resolution);
      const isGptImage = /^gpt-image/i.test(model.id);
      const size = /dall-e-3/i.test(model.id) ? dims.dalle3Size : dims.openaiSize;
      const media = await loadRequestMedia(req, ctx.readBlob);
      const useEdit = (req.mode === 'edit' || req.mode === 'inpaint') && Boolean(media.source);

      ctx.onProgress({ stage: 'submitting', percent: 15 });

      if (useEdit) {
        const form = new FormData();
        form.append('model', model.id);
        form.append('prompt', req.prompt);
        form.append('n', String(Math.max(1, req.count || 1)));
        form.append('size', size);

        if (isGptImage) {
          const imagesToSend = [media.source];
          if (media.annotatedPreview) imagesToSend.push(media.annotatedPreview);
          for (const extra of media.references) {
            if (extra !== media.source) imagesToSend.push(extra);
          }
          imagesToSend.forEach((img, i) => {
            form.append(imagesToSend.length > 1 ? 'image[]' : 'image', toBlob(img), `image-${i}.png`);
          });
          if (req.transparentBg) {
            form.append('background', 'transparent');
            form.append('output_format', 'png');
          }
        } else {
          form.append('image', toBlob(media.source), 'image.png');
          form.append('response_format', 'b64_json');
        }
        if (media.mask) form.append('mask', toBlob(media.mask), 'mask.png');

        const payload = await requestJson(ctx, `${base}/images/edits`, { method: 'POST', headers, body: form });
        return extractOpenAiLikeData(ctx, payload, dims);
      }

      const body = {
        model: model.id,
        prompt: req.prompt,
        n: Math.max(1, req.count || 1),
        size,
        ...(isGptImage
          ? {
              background: req.transparentBg ? 'transparent' : 'auto',
              output_format: 'png',
              quality: req.resolution === '2K' || req.resolution === '4K' ? 'high' : 'auto',
            }
          : { response_format: 'b64_json' }),
        ...(model.extraBody ?? {}),
      };
      const payload = await requestJson(ctx, `${base}/images/generations`, {
        method: 'POST',
        headers: { ...headers, 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      return extractOpenAiLikeData(ctx, payload, dims);
    },
  };
}

/* -------------------------------------------------------------------------- */
/* 2. Google Gemini (:generateContent) & Imagen (:predict)                    */
/* -------------------------------------------------------------------------- */

const googleGeminiAdapter = {
  protocol: 'google-gemini-image',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/models`, { 'x-goog-api-key': ctx.apiKey });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const headers = { 'x-goog-api-key': ctx.apiKey, 'Content-Type': 'application/json' };
    const dims = resolveDimensions(req.ratio, req.resolution);
    const isImagen = /^imagen/i.test(model.id) || model.id.includes('/imagen');

    ctx.onProgress({ stage: 'submitting', percent: 15 });

    if (isImagen) {
      const body = {
        instances: [{ prompt: req.prompt }],
        parameters: {
          sampleCount: Math.max(1, req.count || 1),
          aspectRatio: req.ratio || '1:1',
          ...(req.negativePrompt ? { negativePrompt: req.negativePrompt } : {}),
          ...(req.seed != null ? { seed: req.seed } : {}),
          ...(model.extraBody ?? {}),
        },
      };
      const payload = await requestJson(
        ctx,
        `${base}/models/${encodeURIComponent(model.id)}:predict`,
        { method: 'POST', headers, body: JSON.stringify(body) },
      );
      const images = (Array.isArray(payload?.predictions) ? payload.predictions : [])
        .filter((p) => p?.bytesBase64Encoded)
        .map((p) => {
          const bytes = Buffer.from(p.bytesBase64Encoded, 'base64');
          return { bytes, mimeType: p.mimeType || detectMimeFromBytes(bytes), width: dims.width, height: dims.height, seed: req.seed };
        });
      if (images.length === 0) throw emptyOutputError(ctx.protocol, 'Google Imagen returned no image predictions.');
      return images;
    }

    const media = await loadRequestMedia(req, ctx.readBlob);
    const parts = [];
    const pushInline = (bin) => parts.push({
      inlineData: { mimeType: bin.mimeType || 'image/png', data: Buffer.from(bin.bytes).toString('base64') },
    });
    if (media.source) pushInline(media.source);
    if (media.annotatedPreview) pushInline(media.annotatedPreview);
    for (const extra of media.references) if (extra !== media.source) pushInline(extra);
    parts.push({ text: req.prompt });

    const body = {
      contents: [{ role: 'user', parts }],
      generationConfig: {
        responseModalities: ['TEXT', 'IMAGE'],
        imageConfig: {
          aspectRatio: req.ratio || '1:1',
          ...(req.resolution ? { imageSize: req.resolution } : {}),
        },
        ...(req.seed != null ? { seed: req.seed } : {}),
        ...(req.count > 1 ? { candidateCount: req.count } : {}),
        ...(model.extraBody ?? {}),
      },
    };
    const payload = await requestJson(
      ctx,
      `${base}/models/${encodeURIComponent(model.id)}:generateContent`,
      { method: 'POST', headers, body: JSON.stringify(body) },
    );

    const images = [];
    for (const cand of Array.isArray(payload?.candidates) ? payload.candidates : []) {
      for (const part of Array.isArray(cand?.content?.parts) ? cand.content.parts : []) {
        const inline = part?.inlineData ?? part?.inline_data;
        if (inline?.data) {
          const bytes = Buffer.from(inline.data, 'base64');
          images.push({
            bytes,
            mimeType: inline.mimeType || inline.mime_type || detectMimeFromBytes(bytes),
            width: dims.width,
            height: dims.height,
            seed: req.seed,
          });
        }
      }
    }
    if (images.length === 0) throw emptyOutputError(ctx.protocol, 'Google Gemini returned no image parts.', 'revise_prompt');
    return images;
  },
};

/* -------------------------------------------------------------------------- */
/* 3. Black Forest Labs FLUX (Async Submit + Poll)                            */
/* -------------------------------------------------------------------------- */

const bflFluxAdapter = {
  protocol: 'bfl-flux',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/get_result?id=__healthcheck__`, { 'x-key': ctx.apiKey }, {
      acceptNonAuthErrors: true,
    });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const usesRatio = /kontext|ultra/i.test(model.id);
    const isFill = /fill/i.test(model.id);

    const body = {
      prompt: req.prompt,
      output_format: 'png',
      ...(usesRatio ? { aspect_ratio: req.ratio || '1:1' } : { width: dims.width, height: dims.height }),
      ...(req.seed != null ? { seed: req.seed } : {}),
      ...(media.source
        ? isFill
          ? { image: Buffer.from(media.source.bytes).toString('base64') }
          : { input_image: Buffer.from(media.source.bytes).toString('base64') }
        : {}),
      ...(media.mask ? { mask: Buffer.from(media.mask.bytes).toString('base64') } : {}),
      ...(model.extraBody ?? {}),
    };

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const submitted = await requestJson(ctx, `${base}/${model.id}`, {
      method: 'POST',
      headers: { 'x-key': ctx.apiKey, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });

    const pollUrl = submitted.polling_url || `${base}/get_result?id=${encodeURIComponent(submitted.id)}`;
    const result = await pollUntilDone(ctx, async () => {
      const st = await requestJson(ctx, pollUrl, { method: 'GET', headers: { 'x-key': ctx.apiKey } });
      if (st.status === 'Ready') return { done: true, value: st.result };
      if (st.status === 'Content Moderated' || st.status === 'Request Moderated') {
        throw new DrawProviderError({
          code: 'CONTENT_POLICY', status: 422, protocol: ctx.protocol, retryable: false,
          action: 'revise_prompt', message: `BFL FLUX rejected request: ${st.status}`,
        });
      }
      if (st.status === 'Error' || st.status === 'Failed' || st.status === 'Task not found') {
        throw new DrawProviderError({
          code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: true,
          action: 'retry_later', message: `BFL FLUX generation failed: ${st.status}`,
        });
      }
      return { done: false };
    });

    if (!result?.sample) throw emptyOutputError(ctx.protocol, 'BFL FLUX completed without a sample image URL.');
    return [await downloadImage(ctx, result.sample, { width: dims.width, height: dims.height, seed: req.seed })];
  },
};

/* -------------------------------------------------------------------------- */
/* 4. Volcengine Ark (Seedream / SeedEdit)                                    */
/* -------------------------------------------------------------------------- */

const volcengineArkAdapter = {
  protocol: 'volcengine-ark',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/models`, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const body = {
      model: model.id,
      prompt: req.prompt,
      size: dims.sizeString,
      response_format: 'b64_json',
      watermark: false,
      ...(req.count > 1 ? { n: req.count } : {}),
      ...(req.seed != null ? { seed: req.seed } : {}),
      ...(media.references.length === 1
        ? { image: toDataUri(media.references[0]) }
        : media.references.length > 1
          ? { image: media.references.map(toDataUri) }
          : {}),
      ...(media.mask ? { mask: toDataUri(media.mask) } : {}),
      ...(model.extraBody ?? {}),
    };
    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const payload = await requestJson(ctx, `${base}/images/generations`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${ctx.apiKey}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    return extractOpenAiLikeData(ctx, payload, dims);
  },
};

/* -------------------------------------------------------------------------- */
/* 5. Alibaba DashScope (Qwen-Image & Wanx Async Task API)                    */
/* -------------------------------------------------------------------------- */

const dashscopeWanxAdapter = {
  protocol: 'dashscope-wanx',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/tasks/__healthcheck__`, {
      Authorization: `Bearer ${ctx.apiKey}`,
    }, { acceptNonAuthErrors: true });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const isEdit = /edit/i.test(model.id) || req.mode === 'edit' || req.mode === 'inpaint';
    const endpoint = isEdit
      ? `${base}/services/aigc/image2image/image-synthesis`
      : `${base}/services/aigc/text2image/image-synthesis`;

    const body = {
      model: model.id,
      input: {
        prompt: req.prompt,
        ...(req.negativePrompt ? { negative_prompt: req.negativePrompt } : {}),
        ...(media.source
          ? { base_image_url: toDataUri(media.source), function: media.mask ? 'description_edit_with_mask' : 'description_edit' }
          : {}),
        ...(media.mask ? { mask_image_url: toDataUri(media.mask) } : {}),
      },
      parameters: {
        size: `${dims.width}*${dims.height}`,
        n: Math.max(1, req.count || 1),
        ...(req.seed != null ? { seed: req.seed } : {}),
        ...(model.extraBody ?? {}),
      },
    };

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const submitted = await requestJson(ctx, endpoint, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${ctx.apiKey}`,
        'Content-Type': 'application/json',
        'X-DashScope-Async': 'enable',
      },
      body: JSON.stringify(body),
    });

    const taskId = submitted?.output?.task_id;
    if (!taskId) {
      throw new DrawProviderError({
        code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: true,
        action: 'retry_later', message: 'DashScope did not return a task_id.',
      });
    }

    const results = await pollUntilDone(ctx, async () => {
      const task = await requestJson(ctx, `${base}/tasks/${encodeURIComponent(taskId)}`, {
        method: 'GET',
        headers: { Authorization: `Bearer ${ctx.apiKey}` },
      });
      const st = task?.output?.task_status;
      if (st === 'SUCCEEDED') return { done: true, value: task.output.results ?? [] };
      if (st === 'FAILED' || st === 'CANCELED') {
        throw new DrawProviderError({
          code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: st !== 'CANCELED',
          action: 'retry_later', message: `DashScope task ${st}: ${redactSecret(task?.output?.message || '', ctx.apiKey)}`,
        });
      }
      return { done: false };
    });

    const images = [];
    for (const entry of results) {
      if (entry?.url) images.push(await downloadImage(ctx, entry.url, { width: dims.width, height: dims.height, seed: req.seed }));
    }
    if (images.length === 0) throw emptyOutputError(ctx.protocol, 'DashScope task succeeded with zero output URLs.');
    return images;
  },
};

/* -------------------------------------------------------------------------- */
/* 6. xAI Grok Imagine                                                        */
/* -------------------------------------------------------------------------- */

const xaiImagineAdapter = {
  protocol: 'xai-imagine',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/models`, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const payload = await requestJson(ctx, `${base}/images/generations`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${ctx.apiKey}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({
        model: model.id,
        prompt: req.prompt,
        n: Math.max(1, req.count || 1),
        response_format: 'b64_json',
        ...(req.ratio ? { aspect_ratio: req.ratio } : {}),
        ...(model.extraBody ?? {}),
      }),
    });
    return extractOpenAiLikeData(ctx, payload, dims);
  },
};

/* -------------------------------------------------------------------------- */
/* 7. Ideogram v3 (/generate & /edit multipart)                               */
/* -------------------------------------------------------------------------- */

const ideogramAdapter = {
  protocol: 'ideogram',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/generate`, { 'Api-Key': ctx.apiKey }, {
      acceptNonAuthErrors: true,
    });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const speed = model.id === 'V_3_TURBO' ? 'TURBO' : model.id === 'V_3_QUALITY' ? 'QUALITY' : 'DEFAULT';
    const isEdit = (req.mode === 'inpaint' || req.mode === 'edit') && Boolean(media.source) && Boolean(media.mask);

    const form = new FormData();
    form.append('prompt', req.prompt);
    form.append('rendering_speed', speed);
    form.append('num_images', String(Math.max(1, req.count || 1)));
    if (req.seed != null) form.append('seed', String(req.seed));
    if (req.negativePrompt) form.append('negative_prompt', req.negativePrompt);

    const url = isEdit ? `${base}/edit` : `${base}/generate`;
    if (isEdit) {
      form.append('image', toBlob(media.source), 'image.png');
      form.append('mask', toBlob(media.mask), 'mask.png');
    } else {
      form.append('aspect_ratio', dims.ideogramRatio);
    }

    const styleRefs = media.references.filter((r) => r.role === 'style' || (!isEdit && r !== media.source));
    styleRefs.forEach((ref, i) => form.append('style_reference_images', toBlob(ref), `style-${i}.png`));

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const payload = await requestJson(ctx, url, { method: 'POST', headers: { 'Api-Key': ctx.apiKey }, body: form });
    return extractOpenAiLikeData(ctx, payload, dims);
  },
};

/* -------------------------------------------------------------------------- */
/* 8. Recraft (Raster & Native SVG + Inpaint / ImageToImage)                  */
/* -------------------------------------------------------------------------- */

const recraftAdapter = {
  protocol: 'recraft',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/users/me`, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const headers = { Authorization: `Bearer ${ctx.apiKey}` };
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const isSvg = model.id === 'recraftv3_svg' || Boolean(model.capabilities?.vectorSvg);
    const apiModel = model.id === 'recraftv3_svg' ? 'recraftv3' : model.id;
    const fallbackMime = isSvg ? 'image/svg+xml' : 'image/png';

    ctx.onProgress({ stage: 'submitting', percent: 15 });

    if (req.mode === 'inpaint' && media.source && media.mask) {
      const form = new FormData();
      form.append('image', toBlob(media.source), 'image.png');
      form.append('mask', toBlob(media.mask), 'mask.png');
      form.append('prompt', req.prompt);
      form.append('model', apiModel);
      form.append('n', String(Math.max(1, req.count || 1)));
      form.append('response_format', 'b64_json');
      const payload = await requestJson(ctx, `${base}/images/inpaint`, { method: 'POST', headers, body: form });
      return extractOpenAiLikeData(ctx, payload, dims, fallbackMime);
    }

    if (req.mode === 'edit' && media.source) {
      const form = new FormData();
      form.append('image', toBlob(media.source), 'image.png');
      form.append('prompt', req.prompt);
      form.append('strength', String(req.editStrength ?? 0.65));
      form.append('model', apiModel);
      form.append('n', String(Math.max(1, req.count || 1)));
      form.append('response_format', 'b64_json');
      const payload = await requestJson(ctx, `${base}/images/imageToImage`, { method: 'POST', headers, body: form });
      return extractOpenAiLikeData(ctx, payload, dims, fallbackMime);
    }

    const payload = await requestJson(ctx, `${base}/images/generations`, {
      method: 'POST',
      headers: { ...headers, 'Content-Type': 'application/json' },
      body: JSON.stringify({
        prompt: req.prompt,
        model: apiModel,
        size: dims.recraftSize,
        n: Math.max(1, req.count || 1),
        response_format: 'b64_json',
        ...(isSvg ? { style: 'vector_illustration' } : {}),
        ...(model.extraBody ?? {}),
      }),
    });
    return extractOpenAiLikeData(ctx, payload, dims, fallbackMime);
  },
};

/* -------------------------------------------------------------------------- */
/* 9. Stability AI v2 (SD3.5 / Ultra / Core / Inpaint / Conservative Upscale) */
/* -------------------------------------------------------------------------- */

const stabilityV2Adapter = {
  protocol: 'stability-v2',
  async testConnection(profile, ctx) {
    let url;
    try {
      url = `${new URL(profile.baseUrl).origin}/v1/user/balance`;
    } catch {
      url = `${stripTrailingSlash(profile.baseUrl)}/v1/user/balance`;
    }
    return probeEndpoint(ctx, url, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const form = new FormData();
    form.append('prompt', req.prompt);
    form.append('output_format', 'png');
    if (req.negativePrompt) form.append('negative_prompt', req.negativePrompt);
    if (req.seed != null) form.append('seed', String(req.seed));

    let endpoint;
    if (req.mode === 'upscale' && media.source) {
      endpoint = `${base}/upscale/conservative`;
      form.append('image', toBlob(media.source), 'image.png');
    } else if (req.mode === 'inpaint' && media.source && media.mask) {
      endpoint = `${base}/edit/inpaint`;
      form.append('image', toBlob(media.source), 'image.png');
      form.append('mask', toBlob(media.mask), 'mask.png');
    } else if (/ultra/i.test(model.id)) {
      endpoint = `${base}/generate/ultra`;
      form.append('aspect_ratio', req.ratio || '1:1');
      if (media.source) {
        form.append('image', toBlob(media.source), 'image.png');
        form.append('strength', String(req.editStrength ?? 0.65));
      }
    } else if (/core/i.test(model.id)) {
      endpoint = `${base}/generate/core`;
      form.append('aspect_ratio', req.ratio || '1:1');
    } else {
      endpoint = `${base}/generate/sd3`;
      form.append('model', model.id);
      if (media.source) {
        form.append('mode', 'image-to-image');
        form.append('image', toBlob(media.source), 'image.png');
        form.append('strength', String(req.editStrength ?? 0.65));
      } else {
        form.append('aspect_ratio', req.ratio || '1:1');
      }
    }

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const res = await doFetch(ctx, endpoint, {
      method: 'POST',
      headers: { Authorization: `Bearer ${ctx.apiKey}`, Accept: 'application/json' },
      body: form,
    });
    if (!res.ok) throw classifyHttpError(res.status, await res.text().catch(() => ''), ctx.protocol, ctx.apiKey);

    const contentType = (res.headers.get('content-type') || '').toLowerCase();
    if (contentType.startsWith('image/')) {
      const bytes = Buffer.from(await res.arrayBuffer());
      return [{ bytes, mimeType: contentType.split(';')[0], width: dims.width, height: dims.height, seed: req.seed }];
    }
    const payload = await res.json();
    if (!payload?.image) throw emptyOutputError(ctx.protocol, 'Stability AI returned no image payload.');
    const bytes = Buffer.from(payload.image, 'base64');
    return [{ bytes, mimeType: detectMimeFromBytes(bytes), width: dims.width, height: dims.height, seed: payload.seed ?? req.seed }];
  },
};

/* -------------------------------------------------------------------------- */
/* 10. fal.ai Queue API                                                       */
/* -------------------------------------------------------------------------- */

const falAiAdapter = {
  protocol: 'fal-ai',
  async testConnection(profile, ctx) {
    return probeEndpoint(
      ctx,
      `${stripTrailingSlash(profile.baseUrl)}/fal-ai/flux-pro/v1.1-ultra/requests/__healthcheck__/status`,
      { Authorization: `Key ${ctx.apiKey}` },
      { acceptNonAuthErrors: true },
    );
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    let result = await requestJson(ctx, `${base}/${model.id}`, {
      method: 'POST',
      headers: { Authorization: `Key ${ctx.apiKey}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({
        prompt: req.prompt,
        image_size: { width: dims.width, height: dims.height },
        aspect_ratio: req.ratio || '1:1',
        num_images: Math.max(1, req.count || 1),
        ...(req.seed != null ? { seed: req.seed } : {}),
        ...(media.source ? { image_url: toDataUri(media.source) } : {}),
        ...(media.mask ? { mask_url: toDataUri(media.mask) } : {}),
        ...(model.extraBody ?? {}),
      }),
    });

    if (!Array.isArray(result?.images) && !result?.image?.url && result?.request_id) {
      const statusUrl = result.status_url || `${base}/${model.id}/requests/${result.request_id}/status`;
      const responseUrl = result.response_url || `${base}/${model.id}/requests/${result.request_id}`;
      await pollUntilDone(ctx, async () => {
        const st = await requestJson(ctx, statusUrl, { method: 'GET', headers: { Authorization: `Key ${ctx.apiKey}` } });
        if (st.status === 'COMPLETED') return { done: true, value: st };
        if (st.status === 'FAILED') {
          throw new DrawProviderError({
            code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: true,
            action: 'retry_later', message: `fal.ai job failed: ${redactSecret(st.error || '', ctx.apiKey)}`,
          });
        }
        return { done: false };
      });
      result = await requestJson(ctx, responseUrl, { method: 'GET', headers: { Authorization: `Key ${ctx.apiKey}` } });
    }

    const entries = Array.isArray(result?.images) ? result.images : result?.image?.url ? [result.image] : [];
    const images = [];
    for (const item of entries) {
      if (item?.url) {
        images.push(await downloadImage(ctx, item.url, { width: item.width || dims.width, height: item.height || dims.height, seed: result?.seed ?? req.seed }));
      }
    }
    if (images.length === 0) throw emptyOutputError(ctx.protocol, 'fal.ai completed with no images.');
    return images;
  },
};

/* -------------------------------------------------------------------------- */
/* 11. Replicate Predictions API (Prefer: wait + poll)                        */
/* -------------------------------------------------------------------------- */

const replicateAdapter = {
  protocol: 'replicate',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/account`, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const hasVersion = model.id.includes(':');
    const url = hasVersion ? `${base}/predictions` : `${base}/models/${model.id}/predictions`;
    const input = {
      prompt: req.prompt,
      aspect_ratio: req.ratio || '1:1',
      ...(req.seed != null ? { seed: req.seed } : {}),
      ...(req.count > 1 ? { num_outputs: req.count } : {}),
      ...(media.source ? { input_image: toDataUri(media.source), image: toDataUri(media.source) } : {}),
      ...(media.mask ? { mask: toDataUri(media.mask) } : {}),
      ...(model.extraBody ?? {}),
    };

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    let pred = await requestJson(ctx, url, {
      method: 'POST',
      headers: { Authorization: `Bearer ${ctx.apiKey}`, 'Content-Type': 'application/json', Prefer: 'wait=60' },
      body: JSON.stringify(hasVersion ? { version: model.id.split(':')[1], input } : { input }),
    });

    if (pred.status !== 'succeeded') {
      const pollUrl = pred?.urls?.get || `${base}/predictions/${pred.id}`;
      pred = await pollUntilDone(ctx, async () => {
        const st = await requestJson(ctx, pollUrl, { method: 'GET', headers: { Authorization: `Bearer ${ctx.apiKey}` } });
        if (st.status === 'succeeded') return { done: true, value: st };
        if (st.status === 'failed' || st.status === 'canceled') {
          throw new DrawProviderError({
            code: 'UPSTREAM_ERROR', status: 500, protocol: ctx.protocol, retryable: st.status !== 'canceled',
            action: 'retry_later', message: `Replicate prediction ${st.status}: ${redactSecret(st.error || '', ctx.apiKey)}`,
          });
        }
        return { done: false };
      });
    }

    const urls = Array.isArray(pred.output) ? pred.output : typeof pred.output === 'string' ? [pred.output] : [];
    const images = [];
    for (const imgUrl of urls) {
      if (typeof imgUrl === 'string' && imgUrl) {
        images.push(await downloadImage(ctx, imgUrl, { width: dims.width, height: dims.height, seed: req.seed }));
      }
    }
    if (images.length === 0) throw emptyOutputError(ctx.protocol, 'Replicate prediction succeeded with no output URLs.');
    return images;
  },
};

/* -------------------------------------------------------------------------- */
/* 12. OpenRouter Multimodal Image Generation                                 */
/* -------------------------------------------------------------------------- */

const openRouterImageAdapter = {
  protocol: 'openrouter-image',
  async testConnection(profile, ctx) {
    return probeEndpoint(ctx, `${stripTrailingSlash(profile.baseUrl)}/models`, { Authorization: `Bearer ${ctx.apiKey}` });
  },
  async execute(profile, model, req, ctx) {
    const base = stripTrailingSlash(profile.baseUrl);
    const dims = resolveDimensions(req.ratio, req.resolution);
    const media = await loadRequestMedia(req, ctx.readBlob);
    const content = [];
    if (media.source) content.push({ type: 'image_url', image_url: { url: toDataUri(media.source) } });
    if (media.annotatedPreview) content.push({ type: 'image_url', image_url: { url: toDataUri(media.annotatedPreview) } });
    for (const extra of media.references) {
      if (extra !== media.source) content.push({ type: 'image_url', image_url: { url: toDataUri(extra) } });
    }
    content.push({ type: 'text', text: req.prompt });

    ctx.onProgress({ stage: 'submitting', percent: 15 });
    const payload = await requestJson(ctx, `${base}/chat/completions`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${ctx.apiKey}`, 'Content-Type': 'application/json', 'X-Title': 'Dimo Draw' },
      body: JSON.stringify({
        model: model.id,
        modalities: ['image', 'text'],
        messages: [{ role: 'user', content }],
        image_config: { aspect_ratio: req.ratio || '1:1' },
        ...(model.extraBody ?? {}),
      }),
    });

    const urls = [];
    for (const choice of Array.isArray(payload?.choices) ? payload.choices : []) {
      const msg = choice?.message;
      for (const img of Array.isArray(msg?.images) ? msg.images : []) {
        const u = img?.image_url?.url ?? img?.url;
        if (typeof u === 'string' && u) urls.push(u);
      }
      for (const part of Array.isArray(msg?.content) ? msg.content : []) {
        if (part?.type === 'image_url' && part?.image_url?.url) urls.push(part.image_url.url);
      }
    }
    const images = [];
    for (const u of urls) images.push(await downloadImage(ctx, u, { width: dims.width, height: dims.height, seed: req.seed }));
    if (images.length === 0) throw emptyOutputError(ctx.protocol, 'OpenRouter returned no images in multimodal response.', 'revise_prompt');
    return images;
  },
};

/* -------------------------------------------------------------------------- */
/* Adapter Registry & Public Execution Entrypoints                            */
/* -------------------------------------------------------------------------- */

const ADAPTER_REGISTRY = new Map([
  ['openai-images', makeOpenAiAdapter('openai-images')],
  ['openai-compatible', makeOpenAiAdapter('openai-compatible')],
  ['google-gemini-image', googleGeminiAdapter],
  ['bfl-flux', bflFluxAdapter],
  ['volcengine-ark', volcengineArkAdapter],
  ['dashscope-wanx', dashscopeWanxAdapter],
  ['xai-imagine', xaiImagineAdapter],
  ['ideogram', ideogramAdapter],
  ['recraft', recraftAdapter],
  ['stability-v2', stabilityV2Adapter],
  ['fal-ai', falAiAdapter],
  ['replicate', replicateAdapter],
  ['openrouter-image', openRouterImageAdapter],
  ['comfyui-local', comfyUiLocalAdapter],
  ['sd-webui-local', sdWebUiLocalAdapter],
  ['mock-demo', mockDemoAdapter],
]);

export function getAdapter(protocol) {
  return ADAPTER_REGISTRY.get(protocol) ?? null;
}

export async function testProviderConnection(profile, options = {}) {
  const {
    secretsClient = null,
    env = process.env,
    fetchImpl = globalThis.fetch,
    signal,
    timeoutMs = DEFAULT_TEST_TIMEOUT_MS,
  } = options;

  const adapter = getAdapter(profile?.protocol);
  if (!adapter) {
    return { ok: false, latencyMs: 0, status: 0, code: 'UNSUPPORTED_PROTOCOL', message: `Unsupported provider protocol "${String(profile?.protocol)}".` };
  }
  const apiKey = await resolveProfileApiKey(profile, secretsClient, env);
  if (!isLocalOrNoAuth(profile) && !apiKey) {
    return { ok: false, latencyMs: 0, status: 0, code: 'MISSING_API_KEY', message: `No API key configured for "${profile.name || profile.protocol}".` };
  }

  const abort = createAbortHelper(signal, timeoutMs);
  try {
    return await adapter.testConnection(profile, {
      fetchImpl, protocol: profile.protocol, apiKey, extraHeaders: profile.extraHeaders,
      signal: abort.signal, isTimedOut: abort.isTimedOut, onProgress: () => {},
    });
  } finally {
    abort.cleanup();
  }
}

export async function executeImageGeneration(profile, model, req, options = {}) {
  const {
    secretsClient = null,
    env = process.env,
    fetchImpl = globalThis.fetch,
    signal,
    onProgress = () => {},
    readBlob = null,
    pollIntervalMs,
    privateSkills,
    timeoutMs,
  } = options;

  const adapter = getAdapter(profile?.protocol);
  if (!adapter) {
    throw new DrawProviderError({
      code: 'UNSUPPORTED_PROTOCOL', status: 0, protocol: String(profile?.protocol ?? ''),
      retryable: false, action: 'select_valid_provider',
      message: `Unsupported provider protocol "${String(profile?.protocol)}".`,
    });
  }

  const apiKey = await resolveProfileApiKey(profile, secretsClient, env);
  assertApiKeyPresent(profile, apiKey);

  const effectiveReq = { ...req };
  const needsCompose =
    !req._promptComposed &&
    ((Array.isArray(privateSkills) && privateSkills.length > 0) ||
      (Array.isArray(req.annotations) && req.annotations.length > 0) ||
      (req.mode === 'upscale' && !String(req.prompt || '').trim()));

  if (needsCompose) {
    const composed = buildEffectivePrompt({
      prompt: req.prompt,
      privateSkills: privateSkills ?? [],
      annotations: req.annotations ?? [],
      mode: req.mode || 'generate',
      negativePrompt: req.negativePrompt || '',
    });
    effectiveReq.prompt = composed.prompt;
    effectiveReq.negativePrompt = composed.negativePrompt;
    effectiveReq._promptComposed = true;
  }

  const resolvedTimeoutMs = Number.isFinite(timeoutMs)
    ? timeoutMs
    : Number.isFinite(profile.timeoutSec)
      ? profile.timeoutSec * 1000
      : DEFAULT_TIMEOUT_MS;

  const abort = createAbortHelper(signal, resolvedTimeoutMs);
  try {
    return await adapter.execute(profile, model, effectiveReq, {
      fetchImpl, protocol: profile.protocol, apiKey, extraHeaders: profile.extraHeaders,
      signal: abort.signal, isTimedOut: abort.isTimedOut, onProgress, readBlob, pollIntervalMs,
    });
  } finally {
    abort.cleanup();
  }
}
