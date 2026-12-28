import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { describe, test } from 'node:test'
import { contrastRatio, hexToOklch } from './color'
import { deriveTheme } from './derive'
import { DARK_PRESETS, LIGHT_PRESETS } from './presets'

describe('deriveTheme contrast & surface invariants', () => {
  test('all built-in dark and light presets pass core contrast floors', () => {
    for (const preset of [...DARK_PRESETS, ...LIGHT_PRESETS]) {
      const theme = deriveTheme(preset, preset.polarity)
      assert.equal(theme.polarity, preset.polarity)

      const { palette } = theme
      assert.ok(contrastRatio(palette.fg, palette.ground) >= 4.5, `${preset.id} fg contrast`)
      assert.ok(
        contrastRatio(palette.bright, palette.ground) >= contrastRatio(palette.fg, palette.ground),
        `${preset.id} bright >= fg contrast`
      )
      assert.ok(contrastRatio(palette.muted, palette.surface) >= 3.8, `${preset.id} muted contrast`)
      assert.ok(contrastRatio(palette.onAccent, palette.accent) >= 4.5, `${preset.id} onAccent contrast`)
      assert.ok(contrastRatio(palette.onAccent, palette.accentDim) >= 4.5, `${preset.id} onAccent on accentDim`)
      assert.ok(contrastRatio(palette.danger, palette.ground) >= 4.5, `${preset.id} danger contrast`)
      assert.ok(contrastRatio(palette.success, palette.ground) >= 4.5, `${preset.id} success contrast`)
      assert.ok(contrastRatio(palette.warning, palette.ground) >= 4.5, `${preset.id} warning contrast`)
      assert.ok(contrastRatio(palette.info, palette.ground) >= 4.5, `${preset.id} info contrast`)
    }
  })

  test('handles extreme pure white, pure black, and tricky mid-luminance backgrounds without failing open', () => {
    const pureWhite = deriveTheme({ background: '#ffffff', foreground: '#111111', accent: '#facc15' }, 'light')
    assert.equal(pureWhite.polarity, 'light')
    assert.equal(pureWhite.palette.onAccent, '#000000')
    assert.notEqual(pureWhite.palette.surface, pureWhite.palette.ground)
    assert.notEqual(pureWhite.palette.surface, pureWhite.palette.raised)

    const pureBlack = deriveTheme({ background: '#000000', foreground: '#ffffff', accent: '#1d4ed8' }, 'dark')
    assert.equal(pureBlack.polarity, 'dark')
    assert.equal(pureBlack.palette.onAccent, '#ffffff')
    assert.notEqual(pureBlack.palette.surface, pureBlack.palette.ground)
    assert.notEqual(pureBlack.palette.raised, pureBlack.palette.surface)

    // Saturated mid-luminance and mid-gray backgrounds must keep >= 4.5:1 fg and preserve surface order.
    for (const bg of ['#0066ff', '#008866', '#757575', '#808080', '#686868']) {
      const theme = deriveTheme({ background: bg, foreground: '#808080', accent: '#b44bc3' }, 'dark')
      assert.ok(contrastRatio(theme.palette.fg, theme.palette.ground) >= 4.5, `${bg} fg contrast`)
      assert.ok(contrastRatio(theme.palette.onAccent, theme.palette.accent) >= 4.5, `${bg} onAccent contrast`)
      const groundL = hexToOklch(theme.palette.ground).l
      const surfaceL = hexToOklch(theme.palette.surface).l
      if (theme.polarity === 'dark') {
        assert.ok(surfaceL > groundL, `${bg} dark surface lifts above ground`)
      } else {
        assert.ok(surfaceL < groundL, `${bg} light surface steps below ground`)
      }
    }
  })

  test('light-mode xterm ANSI keeps brightWhite light and distinct bright hues', () => {
    const light = deriveTheme(LIGHT_PRESETS[0], 'light')
    assert.ok(contrastRatio(light.xterm.brightWhite!, light.xterm.black!) >= 10)
    assert.ok(contrastRatio(light.xterm.brightWhite!, light.xterm.green!) >= 4.5)
    assert.notEqual(light.xterm.blue, light.xterm.brightBlue)
    assert.notEqual(light.xterm.magenta, light.xterm.brightMagenta)
    assert.notEqual(light.xterm.cyan, light.xterm.brightCyan)
  })

  test('src/app.css Default Dark fallbacks stay in sync with deriveTheme', () => {
    const cssPath = path.resolve(import.meta.dirname, '../../../app.css')
    const css = fs.readFileSync(cssPath, 'utf8')
    const vars = deriveTheme(DARK_PRESETS[0], 'dark').cssVars
    for (const [name, expected] of Object.entries(vars)) {
      if (name.startsWith('--logo-')) continue
      const match = css.match(new RegExp(`${name.replace(/-/g, '\\-')}:\\s*([^;]+);`))
      assert.ok(match, `missing fallback ${name} in src/app.css`)
      assert.equal(match[1].trim(), expected, `fallback mismatch for ${name}`)
    }
  })
})
