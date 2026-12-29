import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  createPluginTestHarness,
  createWorkerHarness,
} from '@dimoai/plugin-sdk/testing';
import {
  DEFAULT_DRAW_CONFIG,
  PLUGIN_ID,
  computeGridNodePosition,
  extractSkillTokens,
  interpolateTemplatePrompt,
  normalizeDrawConfig,
} from '../shared/contracts.mjs';
import { validateAnnotations } from '../worker/imaging/annotations.mjs';
import { runBoundedBatch } from '../worker/imaging/batchQueue.mjs';
import {
  DrawProviderError,
  PROVIDER_PRESETS,
  buildEffectivePrompt,
  createProfileFromPreset,
  executeImageGeneration,
  resolveDimensions,
  testProviderConnection,
  validateProviderProfiles,
} from '../worker/providers/index.mjs';
import { createDrawWorkerDefinition } from '../worker/index.mjs';

const PLUGIN_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ONE_PIXEL_PNG_BASE64 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';
const ONE_PIXEL_PNG_DATA_URL = `data:image/png;base64,${ONE_PIXEL_PNG_BASE64}`;

async function makeTempDir(prefix) {
  return await fs.mkdtemp(path.join(os.tmpdir(), prefix));
}

function makeJsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json' },
  });
}

test('real on-disk manifest, CLI contract, README, and content index satisfy v4 schema', async () => {
  const manifest = JSON.parse(
    await fs.readFile(path.join(PLUGIN_ROOT, '.dimo-plugin', 'plugin.json'), 'utf8')
  );
  assert.equal(manifest.manifestVersion, 4);
  assert.equal(manifest.apiVersion, '2.0');
  assert.equal(manifest.id, PLUGIN_ID);
  assert.equal(manifest.publisher, 'dimo');
  assert.equal(manifest.readme, 'README.md');

  const readme = await fs.readFile(path.join(PLUGIN_ROOT, 'README.md'), 'utf8');
  assert.match(readme, /^---\r?\nsummary:\s*.+/);

  const index = JSON.parse(
    await fs.readFile(path.join(PLUGIN_ROOT, '.dimo-plugin', 'content.index.json'), 'utf8')
  );
  assert.equal(index.schemaVersion, 1);
  assert.ok(index.items.length >= 2);

  const cliDoc = JSON.parse(
    await fs.readFile(path.join(PLUGIN_ROOT, 'contents', 'cli', 'draw.json'), 'utf8')
  );
  assert.equal(cliDoc.schemaVersion, 1);
  assert.ok(cliDoc.commands.length >= 14);
  for (const cmd of cliDoc.commands) {
    assert.equal(cmd.binding?.type, 'worker');
    assert.match(cmd.binding?.handler || '', /^cli\./);
  }
});

test('shared contract helpers handle CJK skill tokens, templates, and config bounds', () => {
  assert.deepEqual(
    extractSkillTokens('套用 $极简瑞士构图 和 $低饱和工业灰调，不要把 $100 或 $$skip 当技能'),
    ['极简瑞士构图', '低饱和工业灰调']
  );

  const prompt = interpolateTemplatePrompt('为 {{产品名}} 设计 {{风格}} 主视觉', {
    产品名: 'Dimo Studio',
    风格: '工业极简',
  });
  assert.equal(prompt, '为 Dimo Studio 设计 工业极简 主视觉');

  const cfg = normalizeDrawConfig({
    ...DEFAULT_DRAW_CONFIG,
    maxConcurrency: 99,
    requestTimeoutSec: 3,
  });
  assert.equal(cfg.maxConcurrency, 8);
  assert.equal(cfg.requestTimeoutSec, 15);
  assert.deepEqual(computeGridNodePosition(3), { x: 356, y: 266 });
});

test('provider catalog covers all 15 mainstream protocols with non-fail-fast validation', () => {
  assert.equal(PROVIDER_PRESETS.length, 15);
  const protocols = new Set(PROVIDER_PRESETS.map((p) => p.protocol));
  for (const required of [
    'openai-images',
    'google-gemini-image',
    'bfl-flux',
    'volcengine-ark',
    'dashscope-wanx',
    'xai-imagine',
    'ideogram',
    'recraft',
    'stability-v2',
    'fal-ai',
    'replicate',
    'openrouter-image',
    'comfyui-local',
    'sd-webui-local',
    'openai-compatible',
  ]) {
    assert.ok(protocols.has(required), `Missing protocol preset: ${required}`);
  }

  const dim = resolveDimensions('16:9', '2K');
  assert.equal(dim.width, 2048);
  assert.equal(dim.height, 1152);

  // Exhaustive (non-fail-fast) validation collects ALL defects in one pass
  const bad = validateProviderProfiles([
    { id: '', name: '', protocol: 'unknown-proto', baseUrl: 'not-a-url', models: [] },
    { id: 'dup', name: 'A', protocol: 'openai-images', baseUrl: 'https://user:pass@evil.test', models: [] },
    { id: 'dup', name: 'B', protocol: 'comfyui-local', baseUrl: 'http://127.0.0.1:8188', comfyWorkflowTemplate: '{bad json', models: [] },
  ]);
  assert.equal(bad.valid, false);
  assert.ok(bad.issues.length >= 6, `Expected exhaustive issues, got ${bad.issues.length}`);
});

test('adapters execute OpenAI, Gemini Nano Banana Pro, BFL FLUX async, Recraft SVG, and fail honestly on missing key', async () => {
  // Missing API key fails honestly (never silently swaps to mock)
  const openaiProfile = createProfileFromPreset('openai-images', { id: 'oa-1' });
  await assert.rejects(
    () =>
      executeImageGeneration(
        openaiProfile,
        openaiProfile.models[0],
        { mode: 'generate', prompt: 'minimal desk', ratio: '16:9', resolution: '2K', count: 1 },
        { env: {}, fetchImpl: async () => makeJsonResponse({}) }
      ),
    (err) => err instanceof DrawProviderError && err.code === 'MISSING_API_KEY'
  );

  // Google Gemini Nano Banana Pro multimodal generation
  const geminiProfile = createProfileFromPreset('google-gemini-image', { id: 'gem-1' });
  const geminiOut = await executeImageGeneration(
    geminiProfile,
    geminiProfile.models[0],
    { mode: 'generate', prompt: 'tahoe hardware studio shot', ratio: '16:9', resolution: '2K', count: 1 },
    {
      secretsClient: { get: async () => 'test-gemini-key' },
      env: {},
      fetchImpl: async (url) => {
        assert.match(String(url), /generateContent/);
        return makeJsonResponse({
          candidates: [
            {
              content: {
                parts: [{ inlineData: { mimeType: 'image/png', data: ONE_PIXEL_PNG_BASE64 } }],
              },
            },
          ],
        });
      },
    }
  );
  assert.equal(geminiOut.length, 1);
  assert.equal(geminiOut[0].mimeType, 'image/png');

  // BFL FLUX async submit + poll
  const fluxProfile = createProfileFromPreset('bfl-flux', { id: 'flux-1' });
  let pollHits = 0;
  const fluxOut = await executeImageGeneration(
    fluxProfile,
    fluxProfile.models[0],
    { mode: 'generate', prompt: 'industrial grey laptop', ratio: '16:9', resolution: '2K', count: 1 },
    {
      secretsClient: { get: async () => 'test-bfl-key' },
      env: {},
      pollIntervalMs: 1,
      fetchImpl: async (url) => {
        const u = String(url);
        if (u.includes('get_result')) {
          pollHits += 1;
          return makeJsonResponse(
            pollHits < 2
              ? { status: 'Pending' }
              : { status: 'Ready', result: { sample: 'https://cdn.bfl.test/out.png' } }
          );
        }
        if (u.includes('cdn.bfl.test')) {
          return new Response(Buffer.from(ONE_PIXEL_PNG_BASE64, 'base64'), {
            status: 200,
            headers: { 'content-type': 'image/png' },
          });
        }
        return makeJsonResponse({ id: 'task-1', polling_url: 'https://api.bfl.ai/v1/get_result?id=task-1' });
      },
    }
  );
  assert.equal(fluxOut.length, 1);
  assert.equal(pollHits, 2);

  // Recraft native SVG + connectivity test
  const recraftProfile = createProfileFromPreset('recraft', { id: 'rc-1' });
  const svgModel = recraftProfile.models.find((m) => m.capabilities.vectorSvg);
  assert.ok(svgModel);
  const svgOut = await executeImageGeneration(
    recraftProfile,
    svgModel,
    { mode: 'generate', prompt: 'minimal app icon', ratio: '1:1', resolution: '1K', count: 1 },
    {
      secretsClient: { get: async () => 'test-recraft-key' },
      env: {},
      fetchImpl: async (url) => {
        if (String(url).includes('svg.recraft.test')) {
          return new Response('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"></svg>', {
            status: 200,
            headers: { 'content-type': 'image/svg+xml' },
          });
        }
        return makeJsonResponse({ data: [{ url: 'https://svg.recraft.test/icon.svg' }] });
      },
    }
  );
  assert.equal(svgOut[0].mimeType, 'image/svg+xml');

  const conn = await testProviderConnection(recraftProfile, {
    secretsClient: { get: async () => 'test-recraft-key' },
    env: {},
    fetchImpl: async () => makeJsonResponse({ ok: true }),
  });
  assert.equal(conn.ok, true);
});

test('promptComposer, annotation validator, and bounded batch queue preserve partial results', async () => {
  const composed = buildEffectivePrompt({
    prompt: '金属机身主视觉',
    privateSkills: [{ id: 'sk-1', name: '工业灰调', rules: 'Use matte neutral #1B1B1B and #F4F4F4.' }],
    annotations: [{ index: 1, kind: 'rect', rect: { x: 0.1, y: 0.2, w: 0.3, h: 0.4 }, note: '增强倒角高光' }],
    mode: 'inpaint',
  });
  assert.match(composed.prompt, /工业灰调/);
  assert.match(composed.prompt, /#1/);
  assert.match(composed.prompt, /Do not render any red boxes/i);

  const badAnnos = validateAnnotations([
    { index: 1, kind: 'rect', rect: { x: 0.8, y: 0.8, w: 0.5, h: 0.5 }, note: '' },
    { index: 1, kind: 'pin', point: { x: 2, y: -1 }, note: '' },
  ]);
  assert.equal(badAnnos.valid, false);
  assert.ok(badAnnos.errors.length >= 4);

  const batchRes = await runBoundedBatch({
    items: ['a', 'b', 'c'],
    concurrency: 2,
    executeItem: async (item) => {
      if (item === 'b') throw new Error('Safety filter rejected');
      return `ok:${item}`;
    },
  });
  assert.equal(batchRes.status, 'partial_failed');
  assert.equal(batchRes.completed, 2);
  assert.equal(batchRes.failed, 1);
  assert.equal(batchRes.results[0].result, 'ok:a');
  assert.equal(batchRes.results[1].status, 'error');
  assert.equal(batchRes.results[2].result, 'ok:c');
});

test('worker harness end-to-end: secrets isolation, full record snapshots, gallery provenance, private skills, and CLI subagent records', async () => {
  const dataRoot = await makeTempDir('dimo-draw-worker-');
  const exportDir = await makeTempDir('dimo-draw-export-');
  try {
    const capturedRequests = [];
    const fetchImpl = async (url, init) => {
      assert.match(String(url), /images\/(generations|edits)/);
      capturedRequests.push({ url: String(url), body: init?.body });
      return makeJsonResponse({
        data: [{ b64_json: ONE_PIXEL_PNG_BASE64, revised_prompt: 'ok' }],
      });
    };

    const harness = await createWorkerHarness(
      createDrawWorkerDefinition({ dataRoot, fetchImpl, env: {} }),
      { context: { pluginId: PLUGIN_ID } }
    );

    // 1. Bootstrap seeds starter record, templates, and private skills isolated in dataRoot/skills/
    const boot = await harness.invoke('draw.bootstrap', {});
    assert.ok(boot.records.length >= 1);
    assert.ok(boot.skills.length >= 4);
    assert.ok(boot.templates.length >= 3);
    const skillFiles = await fs.readdir(path.join(dataRoot, 'skills'));
    assert.ok(skillFiles.some((f) => f.endsWith('.md')));

    // 2. Save OpenAI provider config with API key stored in secrets, NEVER in config.json
    const profile = createProfileFromPreset('openai-images', { id: 'oa-prod', name: 'OpenAI 生产' });
    const saved = await harness.invoke('draw.config.save', {
      config: {
        ...boot.config,
        defaultGenerateProfileId: profile.id,
        defaultGenerateModelId: profile.models[0].id,
        defaultEditProfileId: profile.id,
        defaultEditModelId: profile.models[0].id,
        providerProfiles: [{ ...profile, apiKey: 'sk-should-be-stripped' }],
      },
      secrets: { [profile.secretRef]: 'sk-real-secret-value' },
    });
    assert.equal(saved.ok, true);
    assert.equal(saved.secretStatus['oa-prod'].configured, true);
    const persistedConfigText = await fs.readFile(path.join(dataRoot, 'config.json'), 'utf8');
    assert.ok(!persistedConfigText.includes('sk-should-be-stripped'));
    assert.ok(!persistedConfigText.includes('sk-real-secret-value'));

    // 3. Studio generate with private skill ID injects inline `$技能名` token in user message & populates canvas + gallery outputs
    const gen = await harness.invoke('draw.generate', {
      recordId: boot.records[0].id,
      prompt: '暗灰金属桌面主机',
      skillIds: [boot.skills[0].id],
      params: { profileId: profile.id, modelId: profile.models[0].id, ratio: '16:9', resolution: '2K', count: 1 },
    });
    assert.equal(gen.newImages.length, 1);
    const userMsg = gen.record.messages.find((m) => m.role === 'user');
    assert.match(userMsg.text, new RegExp(`\\$${boot.skills[0].name}`));
    assert.equal(gen.record.nodes.length, 1);
    assert.equal(gen.newImages[0].kind, 'output');
    assert.equal(gen.newImages[0].provenance.recordId, boot.records[0].id);

    // 3b. Follow-up turn preserves multi-turn conversation context + visual reference continuity, and places new image adjacent to previous node
    const gen2 = await harness.invoke('draw.generate', {
      recordId: boot.records[0].id,
      prompt: '再做一张',
      params: { profileId: profile.id, modelId: profile.models[0].id, ratio: '16:9', resolution: '2K', count: 1 },
    });
    assert.equal(gen2.newImages.length, 1);
    assert.equal(gen2.record.nodes.length, 2);
    const [node1, node2] = gen2.record.nodes;
    assert.equal(node2.y, node1.y, 'Second image should sit on the same row next to the first image');
    assert.equal(node2.x - (node1.x + node1.width), 20, 'Second image should sit 20px adjacent to the first image');
    const secondReq = capturedRequests[capturedRequests.length - 1];
    assert.match(secondReq.url, /images\/edits/, 'Follow-up turn should carry previous visual reference into image edit');
    const secondPrompt = secondReq.body instanceof FormData ? String(secondReq.body.get('prompt') || '') : '';
    assert.match(secondPrompt, /暗灰金属桌面主机/, 'Follow-up prompt should preserve prior turn context');
    assert.match(secondPrompt, /再做一张/, 'Follow-up prompt should include current request');

    // 4. Full canvas viewport + node coordinate snapshot persistence
    await harness.invoke('draw.records.saveSnapshot', {
      recordId: boot.records[0].id,
      patch: {
        viewport: { x: 140, y: -60, zoom: 1.35 },
        nodes: [{ ...gen.record.nodes[0], x: 420, y: 180 }],
      },
    });
    const restored = await harness.invoke('draw.records.get', { id: boot.records[0].id });
    assert.deepEqual(restored.record.viewport, { x: 140, y: -60, zoom: 1.35 });
    assert.equal(restored.record.nodes[0].x, 420);

    // 5. Gallery separation: promote output to asset & export safely
    const promoted = await harness.invoke('draw.gallery.promote', { outputId: gen.newImages[0].id });
    assert.equal(promoted.item.kind, 'asset');
    const exported = await harness.invoke('draw.gallery.export', {
      imageId: gen.newImages[0].id,
      destPath: path.join(exportDir, 'hero.png'),
      baseDir: exportDir,
    });
    assert.equal(exported.ok, true);
    assert.ok((await fs.stat(exported.exportedPath)).size > 0);
    await assert.rejects(() =>
      harness.invoke('draw.gallery.export', {
        imageId: gen.newImages[0].id,
        destPath: '../escape.png',
        baseDir: exportDir,
      })
    );

    // 6. CLI subagent call (`cli.generate`) creates an independent `origin: 'cli'` record
    const cliRes = await harness.invoke('cli.generate', {
      prompt: '生成应用启动图标',
      skillIds: [boot.skills[1].id],
      ratio: '1:1',
      resolution: '2K',
      count: 1,
      exportPath: path.join(exportDir, 'cli-icon.png'),
      _dimoConversationId: 'conv-coding-42',
    });
    assert.equal(cliRes.ok, true);
    assert.notEqual(cliRes.recordId, boot.records[0].id);
    const cliRec = await harness.invoke('draw.records.get', { id: cliRes.recordId });
    assert.equal(cliRec.record.origin, 'cli');
    assert.equal(cliRec.record.callerConversationId, 'conv-coding-42');
    assert.equal(cliRec.record.nodes.length, 1);

    // 7. Add local asset via dataUrl
    const assetRes = await harness.invoke('draw.gallery.addAsset', {
      title: 'wireframe',
      dataUrl: ONE_PIXEL_PNG_DATA_URL,
      tags: ['线稿'],
    });
    assert.equal(assetRes.item.kind, 'asset');

    // 8. Private skill multi-file package inspector (SKILL.md + nested references + traversal guard)
    const pkgList = await harness.invoke('draw.skills.package.list', { id: boot.skills[0].id });
    assert.ok(pkgList.files.some((f) => f.path === 'SKILL.md'));
    assert.ok(pkgList.files.length >= 2);
    const createdPkgFile = await harness.invoke('draw.skills.package.writeFile', {
      id: boot.skills[0].id,
      path: 'references/palette.md',
      content: '# Palette\n- Neutral #F4F4F4\n',
    });
    assert.ok(createdPkgFile.files.some((f) => f.path === 'references/palette.md'));
    const readPkgFile = await harness.invoke('draw.skills.package.readFile', {
      id: boot.skills[0].id,
      path: 'references/palette.md',
    });
    assert.match(readPkgFile.content, /Neutral #F4F4F4/);
    await assert.rejects(() =>
      harness.invoke('draw.skills.package.readFile', {
        id: boot.skills[0].id,
        path: '../escape.md',
      })
    );
    await harness.invoke('draw.skills.package.deleteFile', {
      id: boot.skills[0].id,
      path: 'references/palette.md',
    });

    await harness.dispose();
  } finally {
    await fs.rm(dataRoot, { recursive: true, force: true });
    await fs.rm(exportDir, { recursive: true, force: true });
  }
});

test('in-host App entrypoint registers Kanban view, Settings page, and Commands with zero dispose residue', async () => {
  const mod = await import('../app/main.js');
  const plugin = mod.default;
  const harness = createPluginTestHarness({ pluginId: PLUGIN_ID });
  await harness.activate(plugin);

  assert.ok(
    harness.getKanbanViews().some((v) => v.id.includes('draw-studio') && v.hidesBottomDock === true),
    'Expected draw-studio Kanban view with hidesBottomDock=true'
  );
  assert.ok(
    harness.getSettingsPages().some((p) => p.id.includes('draw-settings')),
    'Expected draw-settings Settings page'
  );
  assert.ok(harness.getCommands().length >= 2, 'Expected at least 2 commands');

  await harness.dispose();
  assert.equal(harness.getKanbanViews().length, 0);
  assert.equal(harness.getSettingsPages().length, 0);
  assert.equal(harness.getCommands().length, 0);
});
