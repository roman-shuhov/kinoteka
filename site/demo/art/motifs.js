// Motifs for the demo's posters and backdrops: one simple, bold picture per film, drawn on a 1000 × 1000 square.
// Each takes the poster's inks: p.bg (paper), p.ink (main ink), p.acc (accent), p.soft (a quiet third).
// They are original drawings for the demo, not copies of the films' own posters.

const S = (strings, ...v) => strings.reduce((a, s, i) => a + s + (i < v.length ? v[i] : ''), '');
const circle = (cx, cy, r, fill, extra = '') => `<circle cx="${cx}" cy="${cy}" r="${r}" fill="${fill}" ${extra}/>`;
const poly = (pts, fill, extra = '') => `<polygon points="${pts}" fill="${fill}" ${extra}/>`;
const rect = (x, y, w, h, fill, extra = '') => `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="${fill}" ${extra}/>`;
const line = (x1, y1, x2, y2, stroke, w, extra = '') => `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="${stroke}" stroke-width="${w}" ${extra}/>`;

// A deterministic random, so every render of a poster is the same.
function rng(seed) {
  let s = seed >>> 0;
  return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296);
}

function stars(n, seed, color, area = [0, 0, 1000, 1000], max = 4) {
  const r = rng(seed);
  let out = '';
  for (let i = 0; i < n; i++) {
    const x = area[0] + r() * area[2], y = area[1] + r() * area[3], s = 0.8 + r() * max;
    out += circle(x.toFixed(1), y.toFixed(1), s.toFixed(1), color, `opacity="${(0.45 + r() * 0.55).toFixed(2)}"`);
  }
  return out;
}

function rooftops(p, y, color, seed = 7) {
  // Paris roofs and chimneys along a line.
  const r = rng(seed);
  let d = `M0 1000 L0 ${y}`;
  let x = 0;
  while (x < 1000) {
    const w = 60 + r() * 90, h = 30 + r() * 80, top = y - h;
    d += ` L${x} ${top + 20} L${x + w * 0.2} ${top} L${x + w * 0.8} ${top} L${x + w} ${top + 20}`;
    if (r() > 0.4) {
      const cx = x + w * (0.3 + r() * 0.4);
      d += ` L${cx} ${top} L${cx} ${top - 28} L${cx + 14} ${top - 28} L${cx + 14} ${top}`;
    }
    x += w;
  }
  d += ` L1000 ${y} L1000 1000 Z`;
  return `<path d="${d}" fill="${color}"/>`;
}

export const MOTIFS = {
  'trip-to-the-moon': (p) => S`
    ${stars(70, 3, p.soft)}
    ${circle(500, 470, 330, p.ink)}
    ${circle(380, 360, 42, p.bg, 'opacity=".18"')}${circle(640, 600, 60, p.bg, 'opacity=".15"')}${circle(560, 300, 26, p.bg, 'opacity=".2"')}
    <path d="M330 560 Q500 690 660 560" fill="none" stroke="${p.bg}" stroke-width="16" stroke-linecap="round" opacity=".55"/>
    ${circle(400, 440, 22, p.bg, 'opacity=".6"')}
    <g transform="translate(610 430) rotate(-28)">
      ${poly('0,-34 150,0 0,34', p.acc)}${rect(-70, -34, 72, 68, p.acc)}
      ${line(-70, -34, -130, -70, p.acc, 10)}${line(-70, 34, -130, 70, p.acc, 10)}
    </g>
    ${circle(610, 430, 52, 'none', `stroke="${p.bg}" stroke-width="10" opacity=".7"`)}`,

  caligari: (p) => S`
    ${poly('0,1000 0,620 210,540 260,1000', p.ink)}
    ${poly('1000,1000 1000,480 760,600 700,1000', p.ink)}
    ${poly('300,1000 380,420 470,380 430,1000', p.soft)}
    ${poly('520,1000 600,250 700,310 650,1000', p.ink)}
    ${poly('610,300 690,200 720,330', p.acc)}
    ${poly('180,240 420,140 380,320 150,360', p.acc)}
    <path d="M60 900 L240 760 L240 800 L420 660 L420 700 L600 560" fill="none" stroke="${p.bg}" stroke-width="14"/>
    ${poly('430,200 455,150 470,210', p.bg)}${poly('480,215 500,165 512,222', p.bg)}`,

  'the-kid': (p) => S`
    <ellipse cx="500" cy="560" rx="330" ry="58" fill="${p.ink}"/>
    <path d="M300 560 C300 300 360 250 500 250 C640 250 700 300 700 560 Z" fill="${p.ink}"/>
    ${rect(300, 500, 400, 34, p.acc)}
    <g transform="translate(640 760)">
      <path d="M-120 40 C-120 -40 -70 -70 0 -70 C70 -70 120 -40 120 40 Z" fill="${p.soft}"/>
      <ellipse cx="40" cy="40" rx="160" ry="26" fill="${p.soft}"/>
      ${circle(0, -66, 14, p.soft)}
    </g>`,

  nosferatu: (p) => S`
    <path d="M0 1000 L0 900 L120 900 L120 800 L240 800 L240 700 L360 700 L360 600 L480 600 L480 500 L600 500 L600 400 L720 400 L720 300 L1000 300 L1000 1000 Z" fill="${p.soft}"/>
    <path d="M150 980 C190 760 260 600 330 470 C350 430 372 420 392 440 L430 330 L452 450 L480 300 L502 452 L534 318 L548 470 L590 380 L584 500 C620 520 610 560 570 580 C470 640 360 800 330 1000 Z" fill="${p.ink}"/>
    ${circle(780, 170, 70, p.acc)}`,

  'mabuse-1': (p) => {
    let rings = '';
    for (let r = 420; r > 0; r -= 42) rings += circle(500, 470, r, 'none', `stroke="${r % 84 === 0 ? p.acc : p.ink}" stroke-width="18"`);
    return S`${rings}
      <ellipse cx="500" cy="470" rx="120" ry="60" fill="${p.bg}"/>${circle(500, 470, 46, p.ink)}${circle(500, 470, 16, p.acc)}
      <g transform="translate(160 800) rotate(-14)">${rect(0, 0, 150, 210, p.bg, `stroke="${p.ink}" stroke-width="8" rx="12"`)}<text x="75" y="130" font-family="Playfair Display" font-weight="900" font-size="110" text-anchor="middle" fill="${p.acc}">♠</text></g>
      <g transform="translate(700 760) rotate(12)">${rect(0, 0, 150, 210, p.bg, `stroke="${p.ink}" stroke-width="8" rx="12"`)}<text x="75" y="130" font-family="Playfair Display" font-weight="900" font-size="110" text-anchor="middle" fill="${p.acc}">♦</text></g>`;
  },

  'mabuse-2': (p) => {
    let rings = '';
    for (let r = 420; r > 0; r -= 42) rings += circle(500, 430, r, 'none', `stroke="${p.ink}" stroke-width="${r % 84 === 0 ? 22 : 10}" opacity="${r % 84 === 0 ? 1 : 0.6}"`);
    const flames = Array.from({ length: 9 }, (_, i) => {
      const x = 40 + i * 115, h = 160 + ((i * 37) % 5) * 45;
      return `<path d="M${x - 70} 1000 C${x - 70} ${1000 - h * 0.5} ${x - 10} ${1000 - h * 0.7} ${x} ${1000 - h} C${x + 10} ${1000 - h * 0.7} ${x + 70} ${1000 - h * 0.5} ${x + 70} 1000 Z" fill="${p.acc}"/>`;
    }).join('');
    return S`${rings}<ellipse cx="500" cy="430" rx="120" ry="60" fill="${p.bg}"/>${circle(500, 430, 46, p.acc)}${flames}`;
  },

  'safety-last': (p) => {
    let grid = '';
    for (let x = 140; x <= 860; x += 90) grid += line(x, 300, x, 1000, p.soft, 6);
    for (let y = 340; y <= 1000; y += 80) grid += line(120, y, 880, y, p.soft, 6);
    return S`${rect(120, 300, 760, 700, p.ink)}${grid}
      ${circle(500, 230, 150, p.acc)}${circle(500, 230, 120, p.bg)}
      ${Array.from({ length: 12 }, (_, i) => { const a = (i / 12) * Math.PI * 2; return line(500 + Math.cos(a) * 100, 230 + Math.sin(a) * 100, 500 + Math.cos(a) * 116, 230 + Math.sin(a) * 116, p.ink, 8); }).join('')}
      ${line(500, 230, 500, 140, p.ink, 12, 'stroke-linecap="round"')}${line(500, 230, 590, 300, p.ink, 12, 'stroke-linecap="round"')}
      <g transform="translate(590 300)">${line(0, 0, 0, 60, p.ink, 6)}${circle(0, 80, 18, p.ink)}${line(0, 96, 0, 170, p.ink, 10)}${line(0, 110, -40, 150, p.ink, 6)}${line(0, 170, -24, 230, p.ink, 7)}${line(0, 170, 26, 228, p.ink, 7)}</g>`;
  },

  'sherlock-jr': (p) => S`
    ${rect(170, 180, 660, 470, p.soft)}${rect(200, 210, 600, 410, p.bg)}
    ${rect(130, 650, 740, 40, p.ink)}
    <g fill="${p.ink}">${Array.from({ length: 8 }, (_, i) => rect(120 + i * 100, 720, 60, 220, p.ink)).join('')}</g>
    <g transform="translate(520 300)">${circle(0, 0, 26, p.ink)}${rect(-22, 28, 44, 140, p.ink)}${line(-10, 168, -40, 270, p.ink, 18)}${line(10, 168, 60, 260, p.ink, 18)}${line(-20, 60, -90, 120, p.ink, 14)}</g>
    ${circle(330, 420, 110, 'none', `stroke="${p.acc}" stroke-width="22"`)}${line(250, 500, 160, 600, p.acc, 34, 'stroke-linecap="round"')}`,

  aelita: (p) => S`
    ${circle(560, 430, 330, p.acc)}
    ${poly('180,900 420,220 520,900', p.ink)}
    ${poly('420,220 640,120 600,300', p.soft)}
    ${circle(420, 220, 70, p.bg)}${circle(420, 220, 36, p.ink)}
    ${rect(640, 560, 260, 40, p.ink)}${rect(700, 620, 200, 40, p.ink)}${rect(760, 680, 140, 40, p.ink)}
    ${[120, 190, 260].map((r) => `<path d="M760 ${300 - r} A${r} ${r} 0 0 1 ${760 + r} 300" fill="none" stroke="${p.bg}" stroke-width="14"/>`).join('')}`,

  'gold-rush': (p) => S`
    ${stars(40, 11, p.bg, [0, 0, 1000, 420], 3)}
    ${circle(780, 220, 80, p.acc)}
    ${poly('0,1000 0,620 220,360 420,620 560,470 780,700 1000,540 1000,1000', p.ink)}
    ${poly('220,360 290,450 250,440 210,480 170,430', p.bg)}${poly('560,470 610,530 570,520 540,550 515,520', p.bg)}
    <g transform="translate(470 560) rotate(-8)">${rect(-90, -60, 180, 120, p.soft)}${poly('-110,-60 0,-140 110,-60', p.soft)}${rect(-25, -10, 50, 70, p.ink)}${rect(40, -120, 26, 50, p.soft)}</g>`,

  'seven-chances': (p) => {
    let rings = '';
    const r = rng(17);
    for (let i = 0; i < 7; i++) rings += circle((140 + i * 120).toFixed(0), (820 + (r() - 0.5) * 70).toFixed(0), 44, 'none', `stroke="${p.acc}" stroke-width="16"`);
    return S`${circle(500, 400, 300, p.ink)}${circle(500, 400, 262, p.bg)}
      ${Array.from({ length: 12 }, (_, i) => { const a = (i / 12) * Math.PI * 2; return circle(500 + Math.cos(a) * 225, 400 + Math.sin(a) * 225, i % 3 === 0 ? 16 : 8, p.ink); }).join('')}
      ${line(500, 400, 500, 210, p.ink, 18, 'stroke-linecap="round"')}${line(500, 400, 395, 490, p.ink, 18, 'stroke-linecap="round"')}${circle(500, 400, 22, p.acc)}${rings}`;
  },

  potemkin: (p) => S`
    ${poly('0,0 1000,0 1000,300 0,700', p.acc)}
    <g transform="rotate(-12 500 500)">
      ${poly('120,560 880,560 800,660 200,660', p.ink)}
      ${rect(300, 440, 360, 120, p.ink)}${rect(360, 300, 50, 140, p.ink)}${rect(450, 280, 50, 160, p.ink)}${rect(540, 310, 50, 130, p.ink)}
      ${line(660, 470, 900, 420, p.ink, 18)}${line(260, 470, 80, 440, p.ink, 18)}
    </g>
    ${Array.from({ length: 9 }, (_, i) => rect(0, 760 + i * 28, 1000, 14, p.soft, `opacity="${0.35 + i * 0.07}"`)).join('')}`,

  'the-general': (p) => {
    const spokes = Array.from({ length: 16 }, (_, i) => { const a = (i / 16) * Math.PI * 2; return line(470, 520, 470 + Math.cos(a) * 270, 520 + Math.sin(a) * 270, p.ink, 18); }).join('');
    return S`${poly('0,1000 440,700 560,700 1000,1000', p.soft)}
      ${line(380, 760, 120, 1000, p.ink, 20)}${line(620, 760, 880, 1000, p.ink, 20)}
      ${circle(470, 520, 320, p.ink)}${circle(470, 520, 290, p.bg)}${spokes}${circle(470, 520, 70, p.ink)}${circle(470, 520, 30, p.acc)}
      ${line(470, 520, 860, 430, p.acc, 34, 'stroke-linecap="round"')}${circle(860, 430, 34, p.acc)}`;
  },

  faust: (p) => S`
    <path d="M0 0 L1000 0 L1000 560 C820 420 700 640 520 520 C360 420 260 600 0 470 Z" fill="${p.ink}"/>
    <path d="M140 120 C300 260 420 300 520 320 C620 300 760 230 900 90" fill="none" stroke="${p.soft}" stroke-width="10" opacity=".6"/>
    ${rooftops(p, 860, p.ink, 23)}
    ${circle(500, 720, 110, p.acc, 'opacity=".9"')}
    ${Array.from({ length: 10 }, (_, i) => { const a = Math.PI + (i / 9) * Math.PI; return line(500 + Math.cos(a) * 140, 720 + Math.sin(a) * 140, 500 + Math.cos(a) * 230, 720 + Math.sin(a) * 230, p.acc, 8, 'opacity=".8"'); }).join('')}`,

  metropolis: (p) => {
    const rays = Array.from({ length: 19 }, (_, i) => { const a = Math.PI + (i / 18) * Math.PI; return line(500, 560, 500 + Math.cos(a) * 700, 560 + Math.sin(a) * 700, p.soft, 6, 'opacity=".55"'); }).join('');
    const tower = (x, w, top, steps) => {
      let d = `M${x} 1000 L${x} ${top + steps * 30}`;
      for (let s = 0; s < steps; s++) d += ` L${x + s * 12} ${top + (steps - s) * 30} L${x + (s + 1) * 12} ${top + (steps - s) * 30}`;
      d += ` L${x + w - steps * 12} ${top} `;
      for (let s = steps; s > 0; s--) d += ` L${x + w - (s - 1) * 12} ${top + (steps - s + 1) * 30}`;
      d += ` L${x + w} 1000 Z`;
      return `<path d="${d}" fill="${p.ink}"/>`;
    };
    let windows = '';
    for (let y = 520; y < 1000; y += 36) for (let x = 432; x < 568; x += 28) windows += rect(x, y, 12, 18, p.acc, 'opacity=".85"');
    return S`${rays}${tower(80, 150, 470, 3)}${tower(250, 120, 330, 4)}${tower(630, 120, 360, 4)}${tower(770, 150, 500, 3)}
      ${tower(410, 180, 180, 6)}${windows}${rect(496, 60, 8, 130, p.acc)}${circle(500, 60, 16, p.acc)}`;
  },

  sunrise: (p) => S`
    ${circle(500, 600, 260, p.acc)}
    ${Array.from({ length: 13 }, (_, i) => { const a = Math.PI + (i / 12) * Math.PI; return line(500 + Math.cos(a) * 290, 600 + Math.sin(a) * 290, 500 + Math.cos(a) * 470, 600 + Math.sin(a) * 470, p.acc, 10); }).join('')}
    ${rect(0, 600, 1000, 400, p.ink)}
    ${Array.from({ length: 8 }, (_, i) => rect(170 + i * 14, 640 + i * 36, 660 - i * 28, 8, p.acc, `opacity="${0.75 - i * 0.08}"`)).join('')}
    <g transform="translate(330 900)">${poly('-110,0 110,0 80,36 -80,36', p.bg)}${line(-10, 0, -10, -120, p.bg, 8)}${poly('-6,-118 70,-20 -6,-20', p.bg)}</g>`,

  'the-circus': (p) => {
    let stripes = '';
    for (let i = 0; i < 8; i++) stripes += poly(`500,250 ${120 + i * 95},760 ${167 + i * 95},760`, i % 2 ? p.bg : p.acc);
    return S`${stars(50, 5, p.bg, [0, 0, 1000, 300], 3)}${poly('500,250 120,760 880,760', p.acc)}${stripes}
      ${rect(120, 760, 760, 240, p.acc)}${rect(430, 830, 140, 170, p.ink)}${rect(496, 150, 8, 110, p.bg)}${poly('504,150 580,175 504,200', p.bg)}
      ${line(0, 360, 1000, 300, p.bg, 5)}<g transform="translate(640 315)">${circle(0, -56, 14, p.bg)}${line(0, -42, 0, 0, p.bg, 8)}${line(-60, -32, 60, -36, p.bg, 5)}</g>`;
  },

  'joan-of-arc': (p) => S`
    ${circle(500, 360, 210, p.acc)}
    ${rect(470, 120, 60, 880, p.ink)}${rect(300, 300, 400, 56, p.ink)}
    <path d="M380 1000 C400 820 440 760 500 740 C560 760 600 820 620 1000 Z" fill="${p.ink}"/>`,

  'movie-camera': (p) => S`
    ${poly('0,1000 0,560 1000,160 1000,1000', p.acc)}
    ${line(500, 520, 250, 1000, p.ink, 26)}${line(500, 520, 750, 1000, p.ink, 26)}${line(500, 520, 500, 1000, p.ink, 26)}
    ${rect(330, 330, 340, 230, p.ink)}${circle(420, 280, 90, p.ink)}${circle(580, 280, 90, p.ink)}${circle(420, 280, 46, p.bg)}${circle(580, 280, 46, p.bg)}
    ${circle(500, 445, 150, p.bg)}${circle(500, 445, 120, p.ink)}${circle(500, 445, 74, p.bg)}
    <ellipse cx="500" cy="445" rx="62" ry="30" fill="${p.ink}"/>${circle(500, 445, 22, p.acc)}`,

  'woman-in-the-moon': (p) => {
    let lattice = '';
    for (let y = 300; y < 1000; y += 70) lattice += line(250, y, 350, y + 70, p.soft, 8) + line(350, y, 250, y + 70, p.soft, 8);
    return S`${stars(60, 9, p.soft)}${circle(760, 250, 150, p.acc)}${circle(826, 214, 132, p.bg)}
      ${line(250, 300, 250, 1000, p.soft, 10)}${line(350, 300, 350, 1000, p.soft, 10)}${lattice}
      <g transform="translate(520 60)">
        <path d="M0 140 C52 220 62 330 62 640 L-62 640 C-62 330 -52 220 0 140 Z" fill="${p.soft}"/>
        ${poly('-62,560 -128,720 -62,680', p.soft)}${poly('62,560 128,720 62,680', p.soft)}
        ${circle(0, 380, 24, p.bg)}${circle(0, 380, 12, p.acc)}
        <path d="M-46 660 C-42 780 -12 840 0 930 C12 840 42 780 46 660 Z" fill="${p.acc}"/>
      </g>`;
  },

  'big-buck-bunny': (p) => S`
    ${circle(170, 160, 80, p.acc)}
    ${poly('0,1000 0,700 300,600 620,690 1000,600 1000,1000', p.soft)}
    <g transform="translate(520 470)">
      <ellipse cx="-70" cy="-330" rx="44" ry="150" fill="${p.ink}" transform="rotate(-12 -70 -330)"/>
      <ellipse cx="60" cy="-335" rx="44" ry="150" fill="${p.ink}" transform="rotate(10 60 -335)"/>
      <ellipse cx="-70" cy="-330" rx="18" ry="110" fill="${p.bg}" opacity=".55" transform="rotate(-12 -70 -330)"/>
      <ellipse cx="0" cy="140" rx="260" ry="250" fill="${p.ink}"/>
      <ellipse cx="0" cy="-110" rx="170" ry="140" fill="${p.ink}"/>
      <ellipse cx="0" cy="190" rx="150" ry="150" fill="${p.bg}" opacity=".5"/>
      ${circle(-60, -130, 22, p.bg)}${circle(60, -130, 22, p.bg)}${circle(-56, -126, 10, '#222')}${circle(56, -126, 10, '#222')}
      <ellipse cx="0" cy="-70" rx="26" ry="16" fill="${p.acc}"/>
    </g>
    <g transform="translate(800 300) rotate(-14)">
      <ellipse cx="-34" cy="-18" rx="36" ry="26" fill="${p.acc}"/><ellipse cx="34" cy="-18" rx="36" ry="26" fill="${p.acc}"/>
      <ellipse cx="-26" cy="22" rx="24" ry="18" fill="${p.acc}"/><ellipse cx="26" cy="22" rx="24" ry="18" fill="${p.acc}"/>
      ${rect(-5, -34, 10, 70, p.ink, 'rx="5"')}
    </g>`,

  fantomas: (p) => S`
    ${rooftops(p, 820, p.soft, 31)}
    <path d="M280 1000 C280 760 330 640 500 600 C670 640 720 760 720 1000 Z" fill="${p.ink}"/>
    ${rect(430, 520, 140, 110, p.ink)}
    <ellipse cx="500" cy="470" rx="150" ry="140" fill="${p.ink}"/>
    ${rect(370, 170, 260, 230, p.ink)}<ellipse cx="500" cy="400" rx="240" ry="34" fill="${p.ink}"/>
    ${rect(350, 430, 300, 70, p.acc)}<ellipse cx="445" cy="465" rx="34" ry="18" fill="${p.bg}"/><ellipse cx="555" cy="465" rx="34" ry="18" fill="${p.bg}"/>
    ${circle(445, 465, 9, p.ink)}${circle(555, 465, 9, p.ink)}`,

  'les-vampires': (p) => S`
    ${circle(700, 260, 150, p.soft)}
    ${rooftops(p, 800, p.ink, 41)}
    <path d="M500 520 C440 430 330 400 180 430 C240 460 250 500 230 540 C300 520 360 540 390 600 C420 560 460 560 500 600 C540 560 580 560 610 600 C640 540 700 520 770 540 C750 500 760 460 820 430 C670 400 560 430 500 520 Z" fill="${p.ink}"/>
    ${poly('478,500 490,460 500,490 510,460 522,500', p.ink)}
    ${circle(486, 520, 5, p.acc)}${circle(514, 520, 5, p.acc)}`,

  // A machine as big as a world: one great wheel, its teeth, and the cable that runs through everything.
  'elephants-dream': (p) => {
    const teeth = Array.from({ length: 16 }, (_, i) => rect(468, 90, 64, 90, p.soft, `rx="8" transform="rotate(${i * 22.5} 500 470)"`)).join('');
    return S`${teeth}${circle(500, 470, 330, p.soft)}${circle(500, 470, 250, p.bg)}
      ${circle(500, 470, 250, 'none', `stroke="${p.ink}" stroke-width="10" stroke-dasharray="40 26"`)}
      ${circle(500, 470, 130, p.acc)}${circle(500, 470, 56, p.ink)}
      <path d="M-20 900 C180 780 300 960 500 850 C700 740 820 900 1020 800" stroke="${p.ink}" stroke-width="70" fill="none" stroke-linecap="round"/>
      <path d="M-20 900 C180 780 300 960 500 850 C700 740 820 900 1020 800" stroke="${p.acc}" stroke-width="14" fill="none" stroke-dasharray="2 46" stroke-linecap="round"/>`;
  },

  // A dragon's wing over the snowfields, and a moon.
  sintel: (p) => S`
    ${circle(730, 230, 110, p.soft)}${stars(46, 17, p.soft, [0, 0, 1000, 520], 2.6)}
    ${poly('0,1000 0,760 160,640 300,740 480,560 660,730 820,600 1000,700 1000,1000', p.ink)}
    ${poly('0,1000 0,860 220,780 420,860 640,780 860,860 1000,820 1000,1000', p.soft, 'opacity=".9"')}
    <path d="M300 640 C330 520 420 420 520 380 L560 300 L590 390 C680 360 780 380 840 440 C760 440 720 470 690 520 C640 500 600 520 580 570 C540 540 500 560 480 610 C440 590 380 600 300 640 Z" fill="${p.acc}"/>
    <path d="M520 380 C470 480 430 560 380 620 M590 390 C570 480 560 520 560 560 M690 520 C670 470 650 450 610 430" stroke="${p.ink}" stroke-width="8" fill="none" opacity=".5"/>`,

  // The eye of the machines over a bridge in the city.
  'tears-of-steel': (p) => S`
    ${rect(0, 780, 1000, 220, p.ink)}${rect(0, 640, 1000, 34, p.ink)}
    ${Array.from({ length: 7 }, (_, i) => rect(70 + i * 140, 674, 26, 106, p.ink)).join('')}
    ${Array.from({ length: 6 }, (_, i) => `<path d="M${96 + i * 140} 780 A44 44 0 0 1 ${184 + i * 140} 780" fill="${p.bg}"/>`).join('')}
    ${circle(500, 360, 230, p.ink)}${circle(500, 360, 170, p.soft)}${circle(500, 360, 120, p.ink)}
    ${circle(500, 360, 70, p.acc)}${circle(500, 360, 24, p.ink)}${circle(470, 330, 12, p.bg, 'opacity=".8"')}
    ${rect(260, 350, 480, 18, p.ink)}`,

  // Antlers of the old spirit rising behind the mountains, and the sun of a new season.
  spring: (p) => S`
    ${circle(500, 330, 190, p.acc, 'opacity=".9"')}
    <g stroke="${p.ink}" stroke-width="22" stroke-linecap="round" fill="none">
      <path d="M500 700 C500 560 470 470 400 380 M460 520 C410 500 360 470 330 420 M430 430 C420 380 430 330 450 290"/>
      <path d="M500 700 C500 560 530 470 600 380 M540 520 C590 500 640 470 670 420 M570 430 C580 380 570 330 550 290"/>
    </g>
    ${poly('0,1000 0,720 200,560 360,700 520,600 680,720 840,580 1000,680 1000,1000', p.soft)}
    ${poly('0,1000 0,860 260,780 500,860 760,790 1000,860 1000,1000', p.ink)}
    <g fill="${p.ink}"><ellipse cx="420" cy="810" rx="16" ry="22"/>${rect(410, 826, 20, 40, p.ink)}<ellipse cx="462" cy="846" rx="22" ry="12"/></g>`,

  // Mushroom folk in the grove: sweet, until somebody treads on one.
  'sprite-fright': (p) => {
    const shroom = (x, y, k, cap) => S`
      ${rect(x - 34 * k, y - 10 * k, 68 * k, 150 * k, p.soft, `rx="${26 * k}"`)}
      <path d="M${x - 130 * k} ${y} C${x - 120 * k} ${y - 140 * k} ${x + 120 * k} ${y - 140 * k} ${x + 130 * k} ${y} Z" fill="${cap}"/>
      ${circle(x - 50 * k, y - 50 * k, 14 * k, p.soft)}${circle(x + 30 * k, y - 76 * k, 10 * k, p.soft)}${circle(x + 66 * k, y - 34 * k, 12 * k, p.soft)}
      ${circle(x - 14 * k, y + 44 * k, 8 * k, p.ink)}${circle(x + 14 * k, y + 44 * k, 8 * k, p.ink)}`;
    return S`${Array.from({ length: 7 }, (_, i) => rect(40 + i * 140, 0, 46, 760, p.ink, 'opacity=".55"')).join('')}
      ${rect(0, 820, 1000, 180, p.ink)}
      ${shroom(260, 700, 0.9, p.acc)}${shroom(520, 660, 1.4, p.acc)}${shroom(780, 720, 0.8, p.acc)}
      ${circle(150, 180, 6, p.soft)}${circle(860, 240, 5, p.soft)}${circle(700, 120, 4, p.soft)}`;
  },

  // A battery nearly empty, and the spark that is worth breaking in for.
  charge: (p) => S`
    ${Array.from({ length: 9 }, (_, i) => rect(i * 120 - 20, 0, 60, 1000, p.ink, 'opacity=".5"')).join('')}
    ${rect(320, 210, 360, 640, p.soft, 'rx="44"')}${rect(440, 160, 120, 64, p.soft, 'rx="18"')}
    ${rect(350, 240, 300, 580, p.bg, 'rx="28"')}${rect(372, 690, 256, 108, p.acc, 'rx="16"')}
    ${poly('560,300 400,560 500,560 440,800 640,480 530,480 600,300', p.acc)}`,

  // A shuttle with one wing more than it should have, climbing anyway.
  'wing-it': (p) => S`
    ${circle(180, 170, 70, p.soft)}${circle(240, 190, 50, p.soft)}${circle(130, 200, 46, p.soft)}
    ${circle(800, 760, 90, p.soft, 'opacity=".9"')}${circle(700, 830, 70, p.soft, 'opacity=".8"')}${circle(880, 860, 60, p.soft, 'opacity=".7"')}
    <g transform="translate(470 470) rotate(-35)">
      <ellipse cx="0" cy="0" rx="110" ry="260" fill="${p.soft}"/>
      <path d="M-110 -40 C-60 -330 60 -330 110 -40 Z" fill="${p.acc}"/>
      ${circle(0, -40, 48, p.ink)}${circle(0, -40, 32, p.bg)}
      ${poly('-110,90 -250,250 -100,200', p.acc)}${poly('110,90 230,150 100,200', p.acc)}${poly('100,0 300,-40 110,80', p.ink)}
      <path d="M-60 260 C-40 380 40 380 60 260 Z" fill="${p.acc}"/><path d="M-30 270 C-20 330 20 330 30 270 Z" fill="${p.soft}"/>
    </g>`,

  caminandes: (p) => S`
    ${circle(780, 200, 90, p.acc)}
    ${poly('0,1000 0,640 260,520 520,660 760,560 1000,640 1000,1000', p.soft)}
    ${rect(0, 820, 1000, 70, p.ink)}${Array.from({ length: 6 }, (_, i) => rect(40 + i * 170, 850, 90, 10, p.bg)).join('')}
    <g transform="translate(420 520)" fill="${p.ink}">
      <ellipse cx="0" cy="130" rx="150" ry="85"/>${rect(80, -60, 56, 190, p.ink, 'rx="26"')}
      <ellipse cx="128" cy="-70" rx="62" ry="40"/>${poly('92,-100 100,-160 116,-104', p.ink)}${poly('124,-104 136,-166 146,-100', p.ink)}
      ${rect(-120, 190, 30, 130, p.ink)}${rect(-60, 200, 30, 120, p.ink)}${rect(40, 200, 30, 120, p.ink)}${rect(100, 190, 30, 130, p.ink)}
      ${circle(150, -80, 8, p.bg)}
    </g>`,
};
