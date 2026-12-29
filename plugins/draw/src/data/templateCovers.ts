/**
 * Bespoke offline visual artwork covers for built-in and custom Draw Studio templates.
 * Each built-in SVG viewBox matches its template's exact native aspect ratio
 * (`16:9`, `1:1`, `3:4`, `4:3`, `21:9`) so Masonry display preserves natural proportions with zero distortion.
 */

function toSvgDataUri(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg.trim())}`;
}

const BUILTIN_TEMPLATE_COVERS: Record<string, string> = {
  // 1. Product Hero (16:9 -> 640x360)
  'tpl-product-hero': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f2f2f0"/>
          <stop offset="100%" stop-color="#dcdcd8"/>
        </linearGradient>
        <linearGradient id="body" x1="0" y1="0" x2="1" y2="0.4">
          <stop offset="0%" stop-color="#3a3d42"/>
          <stop offset="35%" stop-color="#686d75"/>
          <stop offset="68%" stop-color="#282b30"/>
          <stop offset="100%" stop-color="#191b1f"/>
        </linearGradient>
        <radialGradient id="glow" cx="35%" cy="20%" r="62%">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.85"/>
          <stop offset="100%" stop-color="#ffffff" stop-opacity="0"/>
        </radialGradient>
        <linearGradient id="plinth" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#e9e8e4"/>
          <stop offset="100%" stop-color="#cfcec8"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <rect width="640" height="360" fill="url(#glow)"/>
      <ellipse cx="326" cy="276" rx="166" ry="22" fill="#000" opacity="0.11"/>
      <rect x="116" y="260" width="408" height="100" rx="16" fill="url(#plinth)"/>
      <rect x="226" y="70" width="188" height="196" rx="32" fill="url(#body)"/>
      <rect x="238" y="82" width="164" height="172" rx="24" fill="none" stroke="#ffffff" stroke-opacity="0.16" stroke-width="2"/>
      <circle cx="320" cy="146" r="42" fill="#17191d" stroke="#8a9099" stroke-opacity="0.45" stroke-width="2.5"/>
      <circle cx="320" cy="146" r="22" fill="#2c3037"/>
      <circle cx="310" cy="136" r="6" fill="#ffffff" opacity="0.28"/>
      <rect x="276" y="214" width="88" height="7" rx="3.5" fill="#a8afb8" opacity="0.45"/>
      <circle cx="378" cy="218" r="3.5" fill="#86b300"/>
    </svg>
  `),

  // 2. UI App Icon (1:1 -> 480x480)
  'tpl-ui-icon-pack': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 480">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f7f7f8"/>
          <stop offset="100%" stop-color="#e5e7eb"/>
        </linearGradient>
        <linearGradient id="tile" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#2c2f36"/>
          <stop offset="100%" stop-color="#14161a"/>
        </linearGradient>
        <linearGradient id="prism" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff"/>
          <stop offset="55%" stop-color="#cbd5e1"/>
          <stop offset="100%" stop-color="#64748b"/>
        </linearGradient>
      </defs>
      <rect width="480" height="480" fill="url(#bg)"/>
      <rect x="108" y="108" width="264" height="264" rx="64" fill="#000" opacity="0.12" transform="translate(0,14)"/>
      <rect x="108" y="108" width="264" height="264" rx="64" fill="url(#tile)"/>
      <rect x="114" y="114" width="252" height="252" rx="58" fill="none" stroke="#ffffff" stroke-opacity="0.16" stroke-width="2"/>
      <polygon points="240,160 318,298 162,298" fill="url(#prism)" opacity="0.95"/>
      <polygon points="240,160 318,298 240,264" fill="#94a3b8" opacity="0.55"/>
      <circle cx="240" cy="256" r="24" fill="#3b82f6" opacity="0.82"/>
      <circle cx="233" cy="249" r="7.5" fill="#ffffff" opacity="0.65"/>
    </svg>
  `),

  // 3. Editorial Poster (3:4 -> 480x640)
  'tpl-editorial-poster': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#1e2229"/>
          <stop offset="100%" stop-color="#111318"/>
        </linearGradient>
        <linearGradient id="beam" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#e2e8f0" stop-opacity="0.9"/>
          <stop offset="100%" stop-color="#64748b" stop-opacity="0.12"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <rect x="56" y="64" width="152" height="14" rx="7" fill="#e2e8f0" opacity="0.86"/>
      <rect x="56" y="92" width="88" height="7" rx="3.5" fill="#94a3b8" opacity="0.55"/>
      <circle cx="240" cy="340" r="158" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="1.5"/>
      <circle cx="240" cy="340" r="106" fill="url(#beam)"/>
      <rect x="134" y="234" width="212" height="212" rx="106" fill="none" stroke="#ffffff" stroke-opacity="0.24" stroke-width="1.5"/>
      <rect x="276" y="458" width="148" height="98" rx="16" fill="#d97757" opacity="0.9"/>
      <line x1="56" y1="556" x2="246" y2="556" stroke="#ffffff" stroke-opacity="0.2" stroke-width="1.5"/>
    </svg>
  `),

  // 4. Minimalist Architecture Daylight (4:3 -> 640x480)
  'tpl-architecture-daylight': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 480">
      <defs>
        <linearGradient id="wall" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ede8df"/>
          <stop offset="100%" stop-color="#cfc7ba"/>
        </linearGradient>
        <linearGradient id="sun" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#fffdf8" stop-opacity="0.92"/>
          <stop offset="100%" stop-color="#e8dcc8" stop-opacity="0.25"/>
        </linearGradient>
      </defs>
      <rect width="640" height="480" fill="url(#wall)"/>
      <rect x="0" y="362" width="640" height="118" fill="#bfb6a8"/>
      <path d="M112,362 L112,172 A94,94 0 0,1 300,172 L300,362 Z" fill="#9e9587"/>
      <path d="M144,362 L144,184 A72,72 0 0,1 288,184 L288,362 Z" fill="#e8e2d7"/>
      <polygon points="288,64 552,196 456,418 158,362" fill="url(#sun)"/>
      <rect x="434" y="0" width="206" height="362" fill="#c7bfb1" opacity="0.5"/>
      <polygon points="434,362 640,362 640,480 364,480" fill="#a89f90" opacity="0.55"/>
    </svg>
  `),

  // 5. Wabi-Sabi Botanical Ceramic (3:4 -> 480x640)
  'tpl-botanical-ceramic': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#f5f1e8"/>
          <stop offset="100%" stop-color="#e3dacb"/>
        </linearGradient>
        <linearGradient id="vase" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stop-color="#d9cfc0"/>
          <stop offset="42%" stop-color="#f2ece2"/>
          <stop offset="100%" stop-color="#b8ac99"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <rect x="0" y="492" width="480" height="148" fill="#d8cebe"/>
      <ellipse cx="246" cy="516" rx="92" ry="17" fill="#7a6f5e" opacity="0.22"/>
      <path d="M240,316 C236,240 274,186 336,120" fill="none" stroke="#5c6b53" stroke-width="4.5" stroke-linecap="round"/>
      <path d="M240,316 C222,250 188,208 156,174" fill="none" stroke="#6d7c63" stroke-width="3.6" stroke-linecap="round"/>
      <ellipse cx="326" cy="144" rx="22" ry="9.5" transform="rotate(-32 326 144)" fill="#708462"/>
      <ellipse cx="290" cy="192" rx="19" ry="8.5" transform="rotate(18 290 192)" fill="#849876"/>
      <ellipse cx="182" cy="190" rx="19" ry="8.5" transform="rotate(-24 182 190)" fill="#7d906f"/>
      <ellipse cx="212" cy="238" rx="17" ry="7.5" transform="rotate(28 212 238)" fill="#667859"/>
      <path d="M198,308 C198,308 154,378 164,452 C172,498 202,516 240,516 C278,516 308,498 316,452 C326,378 282,308 282,308 Z" fill="url(#vase)"/>
      <ellipse cx="240" cy="308" rx="42" ry="8.5" fill="#c7bba8"/>
    </svg>
  `),

  // 6. Isometric Frosted Glass Modules (16:9 -> 640x360)
  'tpl-isometric-glass': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f8fafc"/>
          <stop offset="100%" stop-color="#e2e8f0"/>
        </linearGradient>
        <linearGradient id="g1" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.92"/>
          <stop offset="100%" stop-color="#cbd5e1" stop-opacity="0.65"/>
        </linearGradient>
        <linearGradient id="g2" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#93c5fd" stop-opacity="0.68"/>
          <stop offset="100%" stop-color="#3b82f6" stop-opacity="0.32"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <polygon points="320,308 486,226 320,144 154,226" fill="#94a3b8" opacity="0.22"/>
      <polygon points="320,280 476,204 320,128 164,204" fill="url(#g1)" stroke="#ffffff" stroke-width="2"/>
      <polygon points="320,224 462,154 320,84 178,154" fill="url(#g2)" stroke="#ffffff" stroke-opacity="0.8" stroke-width="2"/>
      <polygon points="320,168 428,114 320,60 212,114" fill="url(#g1)" stroke="#ffffff" stroke-width="2"/>
      <circle cx="320" cy="114" r="16" fill="#1e293b" opacity="0.85"/>
    </svg>
  `),

  // 7. Minimalist Luxury Packaging (4:3 -> 640x480)
  'tpl-packaging-minimal': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 480">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#eceae5"/>
          <stop offset="100%" stop-color="#d8d4cb"/>
        </linearGradient>
        <linearGradient id="amber" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stop-color="#6b3e1e"/>
          <stop offset="45%" stop-color="#a66432"/>
          <stop offset="100%" stop-color="#472610"/>
        </linearGradient>
      </defs>
      <rect width="640" height="480" fill="url(#bg)"/>
      <rect x="0" y="356" width="640" height="124" fill="#cfcabf"/>
      <ellipse cx="264" cy="374" rx="88" ry="15" fill="#000" opacity="0.12"/>
      <ellipse cx="412" cy="374" rx="66" ry="13" fill="#000" opacity="0.14"/>
      <rect x="180" y="140" width="154" height="230" rx="10" fill="#f7f5f0" stroke="#d5d0c5" stroke-width="1.5"/>
      <rect x="204" y="198" width="106" height="98" rx="4" fill="#ebe7de"/>
      <rect x="364" y="196" width="96" height="174" rx="18" fill="url(#amber)"/>
      <rect x="388" y="150" width="48" height="46" rx="6" fill="#232323"/>
      <rect x="380" y="244" width="64" height="72" rx="4" fill="#f5f2eb" opacity="0.92"/>
    </svg>
  `),

  // 8. Rainy Cyberpunk Neon Reflections (21:9 -> 640x274)
  'tpl-cyber-reflection': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 274">
      <defs>
        <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#0b1120"/>
          <stop offset="60%" stop-color="#17253a"/>
          <stop offset="100%" stop-color="#0a0f1c"/>
        </linearGradient>
        <radialGradient id="cyan" cx="30%" cy="46%" r="36%">
          <stop offset="0%" stop-color="#38bdf8" stop-opacity="0.72"/>
          <stop offset="100%" stop-color="#38bdf8" stop-opacity="0"/>
        </radialGradient>
        <radialGradient id="amber" cx="72%" cy="42%" r="32%">
          <stop offset="0%" stop-color="#fb923c" stop-opacity="0.68"/>
          <stop offset="100%" stop-color="#fb923c" stop-opacity="0"/>
        </radialGradient>
      </defs>
      <rect width="640" height="274" fill="url(#sky)"/>
      <rect width="640" height="274" fill="url(#cyan)"/>
      <rect width="640" height="274" fill="url(#amber)"/>
      <rect x="52" y="24" width="110" height="162" fill="#0f172a"/>
      <rect x="478" y="14" width="124" height="172" fill="#0f172a"/>
      <rect x="178" y="84" width="52" height="8" rx="4" fill="#38bdf8"/>
      <rect x="412" y="76" width="64" height="8" rx="4" fill="#fb923c"/>
      <rect x="0" y="176" width="640" height="98" fill="#090e1a" opacity="0.82"/>
      <ellipse cx="220" cy="218" rx="115" ry="13" fill="#38bdf8" opacity="0.28"/>
      <ellipse cx="442" cy="216" rx="108" ry="12" fill="#fb923c" opacity="0.26"/>
      <rect x="220" y="152" width="200" height="34" rx="17" fill="#1e293b"/>
      <rect x="236" y="167" width="28" height="5" rx="2.5" fill="#e0f2fe"/>
      <rect x="376" y="167" width="28" height="5" rx="2.5" fill="#fb923c"/>
    </svg>
  `),

  // 9. Modern Ink Wash Mountain Landscape (16:9 -> 640x360)
  'tpl-ink-landscape': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="paper" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#f7f5f0"/>
          <stop offset="100%" stop-color="#e8e4da"/>
        </linearGradient>
        <linearGradient id="m1" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#4a5058" stop-opacity="0.42"/>
          <stop offset="100%" stop-color="#f7f5f0" stop-opacity="0"/>
        </linearGradient>
        <linearGradient id="m2" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#1f242b" stop-opacity="0.72"/>
          <stop offset="100%" stop-color="#2b313a" stop-opacity="0.06"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#paper)"/>
      <circle cx="486" cy="92" r="22" fill="#c94a38" opacity="0.86"/>
      <path d="M0,210 Q140,118 290,184 T640,152 L640,360 L0,360 Z" fill="url(#m1)"/>
      <path d="M0,276 Q180,172 356,238 T640,214 L640,360 L0,360 Z" fill="url(#m2)"/>
      <path d="M0,320 Q240,286 450,312 T640,302 L640,360 L0,360 Z" fill="#181b20" opacity="0.82"/>
    </svg>
  `),

  // 10. Editorial Fashion Studio (3:4 -> 480x640)
  'tpl-fashion-studio': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#efede9"/>
          <stop offset="100%" stop-color="#d7d2ca"/>
        </linearGradient>
        <linearGradient id="coat" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#faf8f5"/>
          <stop offset="100%" stop-color="#c9c2b6"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <ellipse cx="340" cy="280" rx="170" ry="260" fill="#ffffff" opacity="0.35"/>
      <circle cx="240" cy="176" r="42" fill="#2c2a29"/>
      <path d="M148,248 C148,226 188,216 240,216 C292,216 332,226 332,248 L374,640 L106,640 Z" fill="url(#coat)"/>
      <path d="M240,216 L278,350 L240,326 L202,350 Z" fill="#2c2a29" opacity="0.86"/>
      <line x1="240" y1="326" x2="240" y2="640" stroke="#9e9689" stroke-width="2" opacity="0.5"/>
    </svg>
  `),

  // 11. Overhead Food Editorial (1:1 -> 480x480)
  'tpl-food-overhead': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 480">
      <defs>
        <linearGradient id="table" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f2efe9"/>
          <stop offset="100%" stop-color="#ddd8ce"/>
        </linearGradient>
      </defs>
      <rect width="480" height="480" fill="url(#table)"/>
      <rect x="28" y="28" width="136" height="424" rx="8" fill="#e6e0d4"/>
      <circle cx="238" cy="252" r="132" fill="#000" opacity="0.08" transform="translate(8,10)"/>
      <circle cx="238" cy="252" r="132" fill="#faf9f5" stroke="#d5cfc4" stroke-width="2"/>
      <circle cx="238" cy="252" r="94" fill="#f0ede6"/>
      <circle cx="238" cy="252" r="62" fill="#829b6d"/>
      <circle cx="238" cy="252" r="52" fill="#6b8257"/>
      <ellipse cx="238" cy="244" rx="34" ry="18" fill="#ebe5d5" opacity="0.72"/>
      <circle cx="394" cy="110" r="50" fill="#faf9f5" stroke="#d5cfc4" stroke-width="2"/>
      <circle cx="394" cy="110" r="35" fill="#7c5032"/>
      <ellipse cx="388" cy="104" rx="16" ry="11" fill="#e6d6c3" opacity="0.65"/>
    </svg>
  `),

  // 12. Abstract Silk Fluid Wallpaper (16:9 -> 640x360)
  'tpl-abstract-wave': toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f8fafc"/>
          <stop offset="100%" stop-color="#dbeafe"/>
        </linearGradient>
        <linearGradient id="w1" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.95"/>
          <stop offset="50%" stop-color="#93c5fd" stop-opacity="0.65"/>
          <stop offset="100%" stop-color="#3b82f6" stop-opacity="0.45"/>
        </linearGradient>
        <linearGradient id="w2" x1="0" y1="1" x2="1" y2="0">
          <stop offset="0%" stop-color="#e2e8f0" stop-opacity="0.9"/>
          <stop offset="100%" stop-color="#60a5fa" stop-opacity="0.35"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <path d="M-20,256 C120,130 280,312 440,174 C530,96 610,132 660,100 L660,380 L-20,380 Z" fill="url(#w1)"/>
      <path d="M-20,304 C150,196 310,336 490,214 C560,164 620,196 660,172 L660,380 L-20,380 Z" fill="url(#w2)"/>
    </svg>
  `),
};

function makeFallbackCover(seedText: string): string {
  let hash = 0;
  for (let i = 0; i < seedText.length; i += 1) {
    hash = (hash * 31 + seedText.charCodeAt(i)) >>> 0;
  }
  const palettes = [
    ['#f4f4f5', '#d4d4d8', '#3f3f46', '#71717a'],
    ['#f5f3ef', '#ddd6ca', '#57534e', '#a8a29e'],
    ['#f1f5f9', '#cbd5e1', '#334155', '#64748b'],
    ['#f0f5f3', '#cbd9d3', '#365347', '#739485'],
  ];
  const [c1, c2, c3, c4] = palettes[hash % palettes.length];
  const cx = 220 + (hash % 200);
  const cy = 120 + ((hash >> 4) % 120);
  return toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="${c1}"/>
          <stop offset="100%" stop-color="${c2}"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <circle cx="${cx}" cy="${cy}" r="110" fill="${c3}" opacity="0.22"/>
      <rect x="${640 - cx - 76}" y="${300 - cy}" width="160" height="160" rx="26" fill="${c4}" opacity="0.26"/>
    </svg>
  `);
}

export const EMPTY_RECORD_PLACEHOLDER_16_9 = toSvgDataUri(`
  <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
    <defs>
      <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="#f5f5f4"/>
        <stop offset="100%" stop-color="#e7e5e4"/>
      </linearGradient>
      <pattern id="dots" width="24" height="24" patternUnits="userSpaceOnUse">
        <circle cx="12" cy="12" r="1.1" fill="#a8a29e" opacity="0.45"/>
      </pattern>
    </defs>
    <rect width="640" height="360" fill="url(#bg)"/>
    <rect width="640" height="360" fill="url(#dots)"/>
    <rect x="282" y="138" width="76" height="60" rx="12" fill="none" stroke="#78716c" stroke-width="2.2" opacity="0.5"/>
    <circle cx="305" cy="158" r="5.5" fill="#78716c" opacity="0.5"/>
    <path d="M292,186 L312,168 L325,180 L336,170 L348,186" fill="none" stroke="#78716c" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" opacity="0.5"/>
  </svg>
`);

export function resolveTemplateCoverUrl(tpl: { id: string; name?: string; previewImageUrl?: string }): string {
  if (typeof tpl.previewImageUrl === 'string' && tpl.previewImageUrl.trim()) {
    return tpl.previewImageUrl.trim();
  }
  return BUILTIN_TEMPLATE_COVERS[tpl.id] ?? makeFallbackCover(tpl.id || tpl.name || 'template');
}
