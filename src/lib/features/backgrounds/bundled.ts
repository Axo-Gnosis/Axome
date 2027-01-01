export interface BundledBackground {
  readonly id: string
  readonly name: string
  readonly load: () => Promise<string>
}

export const BUNDLED_BACKGROUNDS: readonly BundledBackground[] = [
  {
    id: 'tidal-stipple',
    name: 'Tidal Stipple',
    load: () => import('$lib/assets/backgrounds/tidal-stipple.html?raw').then((m) => m.default)
  },
  {
    id: 'alpine-firewatch',
    name: 'Alpine Firewatch',
    load: () => import('$lib/assets/backgrounds/alpine-firewatch.html?raw').then((m) => m.default)
  },
  {
    id: 'botanical-glasshouse',
    name: 'Conservatory Atrium',
    load: () => import('$lib/assets/backgrounds/botanical-glasshouse.html?raw').then((m) => m.default)
  },
  {
    id: 'harbor-lanterns',
    name: 'Harbor Lanterns',
    load: () => import('$lib/assets/backgrounds/harbor-lanterns.html?raw').then((m) => m.default)
  },
  {
    id: 'rain-koi-pond',
    name: 'Rain & Koi Pond',
    load: () => import('$lib/assets/backgrounds/rain-koi-pond.html?raw').then((m) => m.default)
  },
  {
    id: 'starfall-astrolabe',
    name: 'Starfall Astrolabe',
    load: () => import('$lib/assets/backgrounds/starfall-astrolabe.html?raw').then((m) => m.default)
  }
]

const BUNDLED_BY_ID = new Map(BUNDLED_BACKGROUNDS.map((entry) => [entry.id, entry]))

export function isBundledBackground(id: string): boolean {
  return BUNDLED_BY_ID.has(id)
}

export function getBundledBackground(id: string): BundledBackground | undefined {
  return BUNDLED_BY_ID.get(id)
}
