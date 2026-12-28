// Dependency-free sRGB <-> OKLCH color math with gamut clamping and WCAG contrast helpers.

interface Rgb {
  r: number
  g: number
  b: number
}

interface Oklch {
  l: number
  c: number
  h: number
}

const HEX_RE = /^#?([0-9a-f]{6})$/i

export function normalizeHex(input: string): string | null {
  const match = HEX_RE.exec(input.trim())
  return match ? `#${match[1].toLowerCase()}` : null
}

function hexToRgb(hex: string): Rgb {
  const normalized = normalizeHex(hex) ?? '#000000'
  return {
    r: parseInt(normalized.slice(1, 3), 16),
    g: parseInt(normalized.slice(3, 5), 16),
    b: parseInt(normalized.slice(5, 7), 16)
  }
}

function rgbToHex({ r, g, b }: Rgb): string {
  const byte = (n: number) =>
    Math.max(0, Math.min(255, Math.round(n)))
      .toString(16)
      .padStart(2, '0')
  return `#${byte(r)}${byte(g)}${byte(b)}`
}

export function hexWithAlpha(hex: string, alpha: number): string {
  const { r, g, b } = hexToRgb(hex)
  const clamped = Math.max(0, Math.min(1, alpha))
  return `rgba(${r}, ${g}, ${b}, ${Number(clamped.toFixed(3))})`
}

export function hexWithAlphaHex(hex: string, alpha: number): string {
  const base = normalizeHex(hex) ?? '#000000'
  const byte = Math.max(0, Math.min(255, Math.round(alpha * 255)))
    .toString(16)
    .padStart(2, '0')
  return `${base}${byte}`
}

function srgbChannelToLinear(u8: number): number {
  const s = Math.max(0, Math.min(255, u8)) / 255
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
}

function linearChannelToSrgbU8(linear: number): number {
  const c = Math.max(0, Math.min(1, linear))
  const s = c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055
  return Math.round(Math.max(0, Math.min(1, s)) * 255)
}

function rgbToOklch({ r, g, b }: Rgb): Oklch {
  const lr = srgbChannelToLinear(r)
  const lg = srgbChannelToLinear(g)
  const lb = srgbChannelToLinear(b)

  const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb)
  const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb)
  const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb)

  const L = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s
  const a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s
  const b_ = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s

  const c = Math.hypot(a, b_)
  let h = (Math.atan2(b_, a) * 180) / Math.PI
  if (h < 0) h += 360
  return { l: Math.max(0, Math.min(1, L)), c, h: c < 1e-5 ? 0 : h }
}

export function hexToOklch(hex: string): Oklch {
  return rgbToOklch(hexToRgb(hex))
}

function oklchToLinearSrgb(l: number, c: number, hRad: number): [number, number, number] {
  const a = c * Math.cos(hRad)
  const b = c * Math.sin(hRad)
  const l_ = l + 0.3963377774 * a + 0.2158037573 * b
  const m_ = l - 0.1055613458 * a - 0.0638541728 * b
  const s_ = l - 0.0894841775 * a - 1.291485548 * b
  const l3 = l_ * l_ * l_
  const m3 = m_ * m_ * m_
  const s3 = s_ * s_ * s_
  return [
    4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
    -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
    -0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3
  ]
}

function inGamut([r, g, b]: [number, number, number]): boolean {
  return r >= 0 && r <= 1 && g >= 0 && g <= 1 && b >= 0 && b <= 1
}

export function oklchToHex(l: number, c: number, hDeg: number): string {
  const clampedL = Math.max(0, Math.min(1, l))
  const clampedC = Math.max(0, c)
  const hRad = (((hDeg % 360) + 360) % 360) * (Math.PI / 180)
  let rgb = oklchToLinearSrgb(clampedL, clampedC, hRad)
  if (!inGamut(rgb)) {
    let lo = 0
    let hi = clampedC
    for (let i = 0; i < 12; i++) {
      const mid = (lo + hi) * 0.5
      if (inGamut(oklchToLinearSrgb(clampedL, mid, hRad))) lo = mid
      else hi = mid
    }
    rgb = oklchToLinearSrgb(clampedL, lo, hRad)
  }
  return rgbToHex({
    r: linearChannelToSrgbU8(rgb[0]),
    g: linearChannelToSrgbU8(rgb[1]),
    b: linearChannelToSrgbU8(rgb[2])
  })
}

export function mixHex(aHex: string, bHex: string, weightB: number): string {
  const t = Math.max(0, Math.min(1, weightB))
  const a = hexToRgb(aHex)
  const b = hexToRgb(bHex)
  return rgbToHex({
    r: a.r * (1 - t) + b.r * t,
    g: a.g * (1 - t) + b.g * t,
    b: a.b * (1 - t) + b.b * t
  })
}

export function mixOklch(aHex: string, bHex: string, weightB: number): string {
  const t = Math.max(0, Math.min(1, weightB))
  const a = hexToOklch(aHex)
  const b = hexToOklch(bHex)
  const aRad = (a.h * Math.PI) / 180
  const bRad = (b.h * Math.PI) / 180
  const ax = a.c * Math.cos(aRad)
  const ay = a.c * Math.sin(aRad)
  const x = ax + (b.c * Math.cos(bRad) - ax) * t
  const y = ay + (b.c * Math.sin(bRad) - ay) * t
  const c = Math.hypot(x, y)
  const h = c < 1e-5 ? a.h : ((Math.atan2(y, x) * 180) / Math.PI + 360) % 360
  return oklchToHex(a.l + (b.l - a.l) * t, c, h)
}

export function relativeLuminance(hex: string): number {
  const { r, g, b } = hexToRgb(hex)
  return 0.2126 * srgbChannelToLinear(r) + 0.7152 * srgbChannelToLinear(g) + 0.0722 * srgbChannelToLinear(b)
}

export function contrastRatio(aHex: string, bHex: string): number {
  const la = relativeLuminance(aHex)
  const lb = relativeLuminance(bHex)
  const hi = Math.max(la, lb)
  const lo = Math.min(la, lb)
  return (hi + 0.05) / (lo + 0.05)
}

/** Shifts OKLCH lightness away from `bgHex` until `contrastRatio >= minContrast`, falling back to black/white if unreachable. */
export function ensureContrast(
  l: number,
  c: number,
  h: number,
  bgHex: string,
  minContrast: number,
  direction: 'lighter' | 'darker'
): string {
  const initial = oklchToHex(l, c, h)
  if (contrastRatio(initial, bgHex) >= minContrast) return initial

  const extreme = direction === 'lighter' ? '#ffffff' : '#000000'
  if (contrastRatio(extreme, bgHex) < minContrast) return extreme

  let candidate = extreme
  let lo = direction === 'lighter' ? l : 0
  let hi = direction === 'lighter' ? 1 : l
  for (let i = 0; i < 14; i++) {
    const mid = (lo + hi) * 0.5
    const hex = oklchToHex(mid, c, h)
    if (contrastRatio(hex, bgHex) >= minContrast) {
      candidate = hex
      if (direction === 'lighter') hi = mid
      else lo = mid
    } else {
      if (direction === 'lighter') lo = mid
      else hi = mid
    }
  }
  return candidate
}
