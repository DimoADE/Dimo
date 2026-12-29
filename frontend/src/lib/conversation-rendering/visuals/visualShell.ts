import {
  buildVisualCsp,
  newVisualToken,
  type VisualCspMode,
} from './visualCsp';

export const VISUAL_FRAME_NAME_PREFIX = 'dimo-chat-visual:';
export const VISUAL_SANDBOX_FLAGS = 'allow-scripts allow-forms';

export type VisualThemeTokens = {
  isDark: boolean;
  colorScheme: 'light' | 'dark';
  background: string;
  foreground: string;
  card: string;
  cardForeground: string;
  muted: string;
  mutedForeground: string;
  border: string;
  primary: string;
  primaryForeground: string;
  accent: string;
  accentForeground: string;
  destructive: string;
  radius: string;
  fontSans: string;
  fontMono: string;
  chart1: string;
  chart2: string;
  chart3: string;
  chart4: string;
  chart5: string;
};

export const DEFAULT_VISUAL_THEME: VisualThemeTokens = {
  isDark: false,
  colorScheme: 'light',
  background: 'Canvas',
  foreground: 'CanvasText',
  card: 'Canvas',
  cardForeground: 'CanvasText',
  muted: 'Canvas',
  mutedForeground: 'GrayText',
  border: 'ButtonBorder',
  primary: 'Highlight',
  primaryForeground: 'HighlightText',
  accent: 'Highlight',
  accentForeground: 'HighlightText',
  destructive: 'LinkText',
  radius: '0.625rem',
  fontSans: 'system-ui, -apple-system, BlinkMacSystemFont, sans-serif',
  fontMono: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
  chart1: 'Highlight',
  chart2: 'LinkText',
  chart3: 'CanvasText',
  chart4: 'GrayText',
  chart5: 'ButtonBorder',
};

export type VisualFrameMessage =
  | { type: 'height'; height: number }
  | { type: 'open-link'; href: string }
  | { type: 'open-image'; src: string; alt: string }
  | { type: 'pong'; nonce: string };

export function newVisualChannel(): string {
  return newVisualToken();
}

export function isCompleteHtmlDocument(code: string): boolean {
  return /^\s*(?:<!doctype\s+html|<html[\s>])/i.test(code);
}

export function isHtmlCodeLanguage(language?: string | null): boolean {
  const normalized = language?.trim().toLowerCase();
  return normalized === 'html' || normalized === 'htm';
}

export function isSafeHttpUrl(raw: string): string | null {
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
      return parsed.href;
    }
    return null;
  } catch {
    return null;
  }
}

export function isSafePreviewImageUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/^data:image\/[a-z0-9.+-]+;base64,[a-z0-9+/=]+$/i.test(trimmed)) {
    return trimmed;
  }
  if (/^data:image\/svg\+xml,/i.test(trimmed)) {
    return trimmed;
  }
  return isSafeHttpUrl(trimmed);
}

function sanitizeCssValue(value: string, fallback: string): string {
  const cleaned = value.replace(/[;{}<>\r\n]/g, '').trim();
  return cleaned || fallback;
}

export function buildVisualThemeCss(theme: VisualThemeTokens): string {
  const v = (val: string, fb: string) => sanitizeCssValue(val, fb);
  return [
    ':root {',
    `  color-scheme: ${theme.colorScheme === 'dark' ? 'dark' : 'light'};`,
    `  --background: ${v(theme.background, 'Canvas')};`,
    `  --foreground: ${v(theme.foreground, 'CanvasText')};`,
    `  --card: ${v(theme.card, 'Canvas')};`,
    `  --card-foreground: ${v(theme.cardForeground, 'CanvasText')};`,
    `  --muted: ${v(theme.muted, 'Canvas')};`,
    `  --muted-foreground: ${v(theme.mutedForeground, 'GrayText')};`,
    `  --border: ${v(theme.border, 'ButtonBorder')};`,
    `  --primary: ${v(theme.primary, 'Highlight')};`,
    `  --primary-foreground: ${v(theme.primaryForeground, 'HighlightText')};`,
    `  --accent: ${v(theme.accent, 'Highlight')};`,
    `  --accent-foreground: ${v(theme.accentForeground, 'HighlightText')};`,
    `  --destructive: ${v(theme.destructive, 'LinkText')};`,
    `  --radius: ${v(theme.radius, DEFAULT_VISUAL_THEME.radius)};`,
    `  --font-sans: ${v(theme.fontSans, DEFAULT_VISUAL_THEME.fontSans)};`,
    `  --font-mono: ${v(theme.fontMono, DEFAULT_VISUAL_THEME.fontMono)};`,
    `  --chart-1: ${v(theme.chart1, 'Highlight')};`,
    `  --chart-2: ${v(theme.chart2, 'LinkText')};`,
    `  --chart-3: ${v(theme.chart3, 'CanvasText')};`,
    `  --chart-4: ${v(theme.chart4, 'GrayText')};`,
    `  --chart-5: ${v(theme.chart5, 'ButtonBorder')};`,
    '}',
    'html, body {',
    '  margin: 0;',
    '  padding: 0;',
    '  height: auto !important;',
    '  min-height: 0 !important;',
    '  background: transparent;',
    '  color: var(--foreground);',
    '  font-family: var(--font-sans);',
    '  -webkit-font-smoothing: antialiased;',
    '}',
    'body { display: flow-root; }',
    '*, *::before, *::after { box-sizing: border-box; }',
    'img, svg, canvas, video { max-width: 100%; }',
  ].join('\n');
}

function escapeInlineScriptJson(value: unknown): string {
  return JSON.stringify(value).replace(/<\//g, '<\\/');
}

function buildVisualBootstrapScript(channel: string, nonce: string): string {
  const safeChannel = escapeInlineScriptJson(channel);
  const scriptBody = `(function(){
var CH=${safeChannel};
try{var cs=document.currentScript;if(cs){cs.removeAttribute('nonce');if(cs.parentNode){cs.parentNode.removeChild(cs);}}}catch(e){}
try{window.open=function(){return null;};}catch(e){}
try{var deadRtc=function(){throw new Error('Disabled in visual sandbox');};window.RTCPeerConnection=deadRtc;window.webkitRTCPeerConnection=deadRtc;window.mozRTCPeerConnection=deadRtc;}catch(e){}
try{
  if(window.navigation&&typeof window.navigation.addEventListener==='function'){
    window.navigation.addEventListener('navigate',function(ev){
      try{
        if(!ev.hashChange&&ev.cancelable){ev.preventDefault();}
      }catch(err){}
    });
  }
}catch(e){}
try{
  if(typeof Element!=='undefined'&&Element.prototype&&Element.prototype.scrollIntoView){
    Element.prototype.scrollIntoView=function(opts){
      try{
        var rect=this.getBoundingClientRect();
        var top=rect.top+(window.scrollY||0);
        if(typeof window.scrollTo==='function'){
          window.scrollTo({top:Math.max(0,top-16),behavior:(opts&&typeof opts==='object'&&opts.behavior)||'auto'});
        }
      }catch(err){}
    };
  }
}catch(e){}
document.addEventListener('submit',function(ev){
  try{if(ev.cancelable){ev.preventDefault();}}catch(e){}
},true);
function post(payload){
  try{
    if(window.parent&&window.parent!==window){
      payload.channel=CH;
      window.parent.postMessage(payload,'*');
    }
  }catch(e){}
}
function measureHeight(){
  try{
    var body=document.body;
    if(!body)return 0;
    var cs=window.getComputedStyle?window.getComputedStyle(body):null;
    var mt=cs?parseFloat(cs.marginTop)||0:0;
    var mb=cs?parseFloat(cs.marginBottom)||0:0;
    var bodyRect=body.getBoundingClientRect();
    var rectHeight=Math.ceil((bodyRect.height||0)+mt+mb);
    var h=Math.max(
      rectHeight,
      Math.ceil((body.scrollHeight||0)+mt+mb),
      Math.ceil((body.offsetHeight||0)+mt+mb)
    );
    return h;
  }catch(e){return 0;}
}
var lastReported=0;
var rafPending=false;
function scheduleReport(){
  if(rafPending)return;
  rafPending=true;
  var run=function(){
    rafPending=false;
    var h=measureHeight();
    if(h>0&&h!==lastReported){
      lastReported=h;
      post({type:'dimo-visual:height',height:h});
    }
  };
  if(typeof requestAnimationFrame==='function'){requestAnimationFrame(run);}else{setTimeout(run,16);}
}
function applyTheme(theme){
  if(!theme||typeof theme!=='object')return;
  var root=document.documentElement;
  if(!root)return;
  if(theme.isDark){root.classList.add('dark');}else{root.classList.remove('dark');}
  root.style.colorScheme=theme.colorScheme==='dark'?'dark':'light';
  var map={
    '--background':theme.background,
    '--foreground':theme.foreground,
    '--card':theme.card,
    '--card-foreground':theme.cardForeground,
    '--muted':theme.muted,
    '--muted-foreground':theme.mutedForeground,
    '--border':theme.border,
    '--primary':theme.primary,
    '--primary-foreground':theme.primaryForeground,
    '--accent':theme.accent,
    '--accent-foreground':theme.accentForeground,
    '--destructive':theme.destructive,
    '--radius':theme.radius,
    '--font-sans':theme.fontSans,
    '--font-mono':theme.fontMono,
    '--chart-1':theme.chart1,
    '--chart-2':theme.chart2,
    '--chart-3':theme.chart3,
    '--chart-4':theme.chart4,
    '--chart-5':theme.chart5
  };
  for(var k in map){
    if(Object.prototype.hasOwnProperty.call(map,k)&&typeof map[k]==='string'&&map[k]){
      root.style.setProperty(k,map[k]);
    }
  }
}
window.addEventListener('message',function(ev){
  try{
    var d=ev.data;
    if(!d||typeof d!=='object'||d.channel!==CH)return;
    if(d.type==='dimo-visual:ping'&&typeof d.nonce==='string'){
      post({type:'dimo-visual:pong',nonce:d.nonce});
      return;
    }
    if(d.type==='dimo-visual:theme'){
      applyTheme(d.theme);
      scheduleReport();
    }
  }catch(e){}
});
document.addEventListener('click',function(ev){
  try{
    if(!ev.isTrusted)return;
    var target=ev.target;
    if(!target||typeof target.closest!=='function')return;
    var anchor=target.closest('a[href]');
    if(anchor){
      var rawHref=anchor.getAttribute('href')||'';
      if(rawHref.charAt(0)==='#'){return;}
      ev.preventDefault();
      var resolved=anchor.href||rawHref;
      if(/^https?:\\/\\//i.test(resolved)){
        post({type:'dimo-visual:open-link',href:resolved});
      }
      return;
    }
    if(!target.closest('button,input,select,textarea,label,[role="button"]')){
      var img=target.closest('img[src]');
      if(img&&img.src){
        post({type:'dimo-visual:open-image',src:img.currentSrc||img.src,alt:img.alt||''});
      }
    }
  }catch(e){}
},true);
function attachObservers(){
  if(typeof ResizeObserver!=='undefined'){
    try{
      var ro=new ResizeObserver(scheduleReport);
      if(document.documentElement)ro.observe(document.documentElement);
      if(document.body)ro.observe(document.body);
    }catch(e){}
  }
  if(typeof MutationObserver!=='undefined'&&document.documentElement){
    try{
      new MutationObserver(scheduleReport).observe(document.documentElement,{
        childList:true,subtree:true,attributes:true,attributeFilter:['style','class','open','hidden']
      });
    }catch(e){}
  }
  if(document.fonts&&document.fonts.ready&&typeof document.fonts.ready.then==='function'){
    document.fonts.ready.then(scheduleReport,function(){});
  }
  scheduleReport();
  setTimeout(scheduleReport,60);
  setTimeout(scheduleReport,260);
}
window.addEventListener('load',scheduleReport);
window.addEventListener('resize',scheduleReport);
if(document.readyState==='loading'){
  document.addEventListener('DOMContentLoaded',attachObservers);
}else{
  attachObservers();
}
})();`;
  return `<script nonce="${nonce}">${scriptBody}</script>`;
}

export type BuildVisualDocumentOptions = {
  html: string;
  channel: string;
  cspMode: VisualCspMode;
  theme: VisualThemeTokens;
  nonce?: string;
  /**
   * Optional `<base href="...">` injected before author markup.
   * Defaults to `'about:srcdoc'` for `srcDoc` rendering; pass `null` when
   * serving the document via a dedicated non-local scheme (`dimo-visual://`).
   */
  baseHref?: string | null;
};

export type BuiltVisualDocument = {
  html: string;
  csp: string;
};

/**
 * Wraps or instruments an HTML document and returns both the final HTML and
 * its generated CSP policy string:
 * 1. Optional `<base href="...">` prepended first so author markup cannot hijack base URLs.
 * 2. Fail-closed `<meta http-equiv="Content-Security-Policy">` before any author tags.
 * 3. Live host Tahoe theme CSS variables & safe viewport defaults.
 * 4. Nonce-authorized ES5 bootstrap script for height reporting, link/image mediation,
 *    navigation/popup/WebRTC containment, and live theme hot-sync.
 */
export function buildVisualDocumentPayload(
  options: BuildVisualDocumentOptions
): BuiltVisualDocument {
  const { html, channel, cspMode, theme } = options;
  const nonce = options.nonce ?? newVisualToken();
  const csp = buildVisualCsp(cspMode, nonce);
  const themeCss = buildVisualThemeCss(theme);
  const bootstrap = buildVisualBootstrapScript(channel, nonce);
  const darkClass = theme.isDark ? ' class="dark"' : '';
  const baseHref =
    options.baseHref === undefined ? 'about:srcdoc' : options.baseHref;

  const preamble = [
    ...(baseHref ? [`<base href="${baseHref}">`] : []),
    `<meta http-equiv="Content-Security-Policy" content="${csp}">`,
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    `<style id="dimo-visual-theme">${themeCss}</style>`,
    bootstrap,
  ].join('\n');

  const trimmed = html.trim();
  if (!trimmed) {
    return {
      html: `<!DOCTYPE html><html${darkClass}><head>${preamble}</head><body></body></html>`,
      csp,
    };
  }

  if (isCompleteHtmlDocument(trimmed)) {
    let doc = trimmed;
    if (theme.isDark) {
      doc = doc.replace(/<html(\b[^>]*)>/i, (full, attrs: string) => {
        if (/\bclass\s*=\s*["'][^"']*\bdark\b/i.test(attrs)) return full;
        if (/\bclass\s*=\s*"([^"]*)"/i.test(attrs)) {
          return `<html${attrs.replace(/\bclass\s*=\s*"([^"]*)"/i, 'class="$1 dark"')}>`;
        }
        if (/\bclass\s*=\s*'([^']*)'/i.test(attrs)) {
          return `<html${attrs.replace(/\bclass\s*=\s*'([^']*)'/i, "class='$1 dark'")}>`;
        }
        return `<html${attrs} class="dark">`;
      });
    }
    if (/<head\b[^>]*>/i.test(doc)) {
      return {
        html: doc.replace(
          /<head\b[^>]*>/i,
          (openHead) => `${openHead}\n${preamble}`
        ),
        csp,
      };
    }
    if (/<html\b[^>]*>/i.test(doc)) {
      return {
        html: doc.replace(
          /<html\b[^>]*>/i,
          (openHtml) => `${openHtml}\n<head>\n${preamble}\n</head>`
        ),
        csp,
      };
    }
    return {
      html: `<!DOCTYPE html><html${darkClass}><head>${preamble}</head><body>${doc}</body></html>`,
      csp,
    };
  }

  return {
    html: [
      '<!DOCTYPE html>',
      `<html${darkClass}>`,
      '<head>',
      preamble,
      '<style id="dimo-visual-fragment-pad">body{padding:12px;}</style>',
      '</head>',
      '<body>',
      trimmed,
      '</body>',
      '</html>',
    ].join('\n'),
    csp,
  };
}

export function buildVisualDocument(
  options: BuildVisualDocumentOptions
): string {
  return buildVisualDocumentPayload(options).html;
}

/**
 * Validates and parses an untrusted `postMessage` payload from a visual frame.
 * Callers MUST also verify `event.source === iframeRef.current?.contentWindow`.
 */
export function parseVisualFrameMessage(
  data: unknown,
  expectedChannel: string
): VisualFrameMessage | null {
  if (!data || typeof data !== 'object') return null;
  const record = data as Record<string, unknown>;
  if (record.channel !== expectedChannel) return null;

  switch (record.type) {
    case 'dimo-visual:height': {
      if (
        typeof record.height === 'number' &&
        Number.isFinite(record.height) &&
        record.height > 0
      ) {
        return { type: 'height', height: record.height };
      }
      return null;
    }
    case 'dimo-visual:open-link': {
      if (typeof record.href !== 'string') return null;
      const safe = isSafeHttpUrl(record.href);
      return safe ? { type: 'open-link', href: safe } : null;
    }
    case 'dimo-visual:open-image': {
      if (typeof record.src !== 'string') return null;
      const safe = isSafePreviewImageUrl(record.src);
      if (!safe) return null;
      const alt =
        typeof record.alt === 'string' ? record.alt.slice(0, 200) : '';
      return { type: 'open-image', src: safe, alt };
    }
    case 'dimo-visual:pong': {
      if (typeof record.nonce === 'string' && record.nonce.length > 0) {
        return { type: 'pong', nonce: record.nonce };
      }
      return null;
    }
    default:
      return null;
  }
}
