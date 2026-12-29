/**
 * Shared TypeScript domain contracts for the `dimo.draw` Studio & Infinite Canvas UI.
 * Zero host internal imports (ADR-0069).
 */

export interface DrawWorkerClient {
  invoke<T = unknown>(handler: string, input?: unknown): Promise<T>;
}

export type DrawViewId = 'studio' | 'records' | 'gallery' | 'templates' | 'skills';

export type ResolutionTier = '1K' | '2K' | '4K';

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
  | 'openai-compatible'
  | 'mock-demo';

export interface ModelCapabilities {
  textToImage: boolean;
  imageEdit: boolean;
  maskInpaint: boolean;
  upscale: boolean;
  transparentBg: boolean;
  vectorSvg: boolean;
  supportsSeed: boolean;
  maxReferenceImages: number;
  maxBatchCount: number;
  supportedRatios: string[];
  supportedResolutions: ResolutionTier[];
}

export interface ConfiguredImageModel {
  id: string;
  label: string;
  enabled: boolean;
  capabilities: ModelCapabilities;
  extraBody?: Record<string, unknown>;
}

export interface ImageProviderProfile {
  id: string;
  name: string;
  protocol: ImageProviderProtocol;
  enabled: boolean;
  baseUrl: string;
  secretRef: string;
  authType?: 'bearer' | 'api-key-header' | 'query' | 'none';
  extraHeaders?: Record<string, string>;
  timeoutSec?: number;
  maxConcurrency?: number;
  comfyWorkflowTemplate?: string;
  models: ConfiguredImageModel[];
}

export interface ProviderPreset {
  protocol: ImageProviderProtocol;
  name: string;
  description: string;
  baseUrl: string;
  authType: 'bearer' | 'api-key-header' | 'query' | 'none';
  authHeader?: string;
  authPrefix?: string;
  envVars: string[];
  isLocal: boolean;
  models: ConfiguredImageModel[];
}

export interface DrawPluginConfig {
  defaultGenerateProfileId: string;
  defaultGenerateModelId: string;
  defaultEditProfileId: string;
  defaultEditModelId: string;
  defaultUpscaleProfileId: string;
  defaultUpscaleModelId: string;
  maxConcurrency: number;
  requestTimeoutSec: number;
  autoSaveSnapshotMs: number;
  defaultExportDir: string;
  providerProfiles: ImageProviderProfile[];
}

export interface ComposerDrawParams {
  profileId: string;
  modelId: string;
  ratio: string;
  resolution: ResolutionTier;
  count: number;
  transparentBg: boolean;
  lockSeed?: boolean;
  seed: number | null;
  editStrength: number;
}

export interface CanvasViewport {
  x: number;
  y: number;
  zoom: number;
}

export interface CanvasImageNode {
  nodeId: string;
  imageId: string;
  x: number;
  y: number;
  width: number;
  height: number;
  batchId?: string;
  hidden?: boolean;
}

export interface NormalizedAnnotation {
  index: number;
  kind: 'rect' | 'brush' | 'pin';
  rect?: { x: number; y: number; w: number; h: number };
  brushPath?: [number, number][];
  brushRadius?: number;
  point?: { x: number; y: number };
  note: string;
}

export interface AnnotationPayload {
  sourceImageId: string;
  sourceTitle: string;
  maskDataUrl: string;
  annotatedPreviewDataUrl: string;
  annotations: NormalizedAnnotation[];
}

export interface PendingAttachment {
  id: string;
  kind: 'asset' | 'annotation' | 'batch-ref' | 'upload';
  imageId?: string;
  blobId?: string;
  label: string;
  previewUrl?: string;
  dataUrl?: string;
  mimeType?: string;
  maskDataUrl?: string;
  annotatedPreviewDataUrl?: string;
  annotations?: NormalizedAnnotation[];
}

export interface MessageAttachment {
  kind: 'asset' | 'annotation' | 'batch-ref' | 'upload';
  imageId?: string;
  blobId: string;
  label: string;
  previewUrl?: string;
  maskBlobId?: string;
  annotatedPreviewBlobId?: string;
  annotations?: NormalizedAnnotation[];
}

export interface OutputContainerItem {
  imageId?: string;
  status: 'queued' | 'running' | 'done' | 'error';
  errorMessage?: string;
}

export interface OutputContainer {
  batchId: string;
  status: 'running' | 'completed' | 'partial_failed' | 'failed';
  total: number;
  completed: number;
  paramsSnapshot: ComposerDrawParams;
  items: OutputContainerItem[];
}

export interface DrawingMessage {
  id: string;
  role: 'user' | 'assistant' | 'system';
  kind?: 'context-reset';
  createdAt: string;
  text: string;
  skillIds?: string[];
  attachments?: MessageAttachment[];
  outputContainer?: OutputContainer;
}

export interface AnnotationDraft {
  imageId: string;
  annotations: NormalizedAnnotation[];
}

export interface DrawingRecord {
  id: string;
  title: string;
  origin: 'studio' | 'cli';
  callerConversationId?: string | null;
  createdAt: string;
  updatedAt: string;
  params: ComposerDrawParams;
  viewport: CanvasViewport;
  nodes: CanvasImageNode[];
  canvasFilter: 'all' | 'starred';
  messages: DrawingMessage[];
  annotationDraft?: AnnotationDraft | null;
}

export type DrawingRecordSnapshot = DrawingRecord;

export interface GalleryProvenance {
  recordId: string;
  messageId: string;
  parentImageId?: string;
  profileId: string;
  modelId: string;
  prompt: string;
  skillIds: string[];
  resolution: ResolutionTier;
  seed?: number;
}

export interface GalleryItem {
  id: string;
  kind: 'asset' | 'output';
  title: string;
  blobId: string;
  thumbBlobId: string;
  mimeType: string;
  width: number;
  height: number;
  ratio: string;
  starred: boolean;
  tags: string[];
  createdAt: string;
  provenance?: GalleryProvenance;
  thumbUrl?: string;
  imageUrl?: string;
}

export interface DrawingTemplateVariable {
  key: string;
  label?: string;
  placeholder?: string;
  defaultValue?: string;
}

export interface DrawingTemplate {
  id: string;
  name: string;
  description: string;
  category: string;
  promptTemplate: string;
  variables: Array<string | DrawingTemplateVariable>;
  defaultParams: ComposerDrawParams;
  skillIds: string[];
  createdAt?: string;
  updatedAt?: string;
}

export interface DrawingSkill {
  id: string;
  name: string;
  category: string;
  rule: string;
  summary?: string;
  tags?: string[];
  updatedAt?: string;
}

export interface BootstrapPayload {
  config: DrawPluginConfig;
  records: DrawingRecord[];
  gallery: GalleryItem[];
  templates: DrawingTemplate[];
  skills: DrawingSkill[];
  presets?: ProviderPreset[];
  blobUrls?: Record<string, string>;
  activeRecordId?: string;
}
