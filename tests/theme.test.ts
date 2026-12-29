// The three modes of styles/theme.css: text and controls stay easy to see in each. Every pair
// of colours that the styles really use is named here.

import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { test } from 'node:test'

const file = (path: string) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const read = (path: string) => file(`src/${path}`)
const theme = read('styles/theme.css')

const block = (selector: RegExp) => {
  const found = theme.match(new RegExp(`^${selector.source} \\{\n([\\s\\S]*?)^\\}`, 'm'))
  assert.ok(found, String(selector))
  return found[1]
}
const coloursOf = (text: string): Record<string, string> => Object.fromEntries([...text.matchAll(/--([\w-]+): (#[0-9a-f]+);/g)].map((found) => [found[1], found[2]]))
const modes = {
  light: block(/:root, \[data-theme=light\]/),
  grey: block(/\[data-theme=grey\]/),
  dark: block(/\[data-theme=dark\]/)
}
const shared = coloursOf(block(/:root/))
const names = Object.keys(modes) as (keyof typeof modes)[]
const colours = Object.fromEntries(names.map((mode) => [mode, { ...shared, ...coloursOf(modes[mode]) }])) as Record<keyof typeof modes, Record<string, string>>

const luminance = (colour: string) => {
  const hex = colour.length === 4 ? [...colour.slice(1)].map((c) => c + c).join('') : colour.slice(1)
  const [r, g, b] = [0, 2, 4].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255)
    .map((value) => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}
const contrast = (one: string, other: string) => {
  const [light, dark] = [luminance(one), luminance(other)].sort((a, b) => b - a)
  return (light + 0.05) / (dark + 0.05)
}

type Pairs = [front: string, backs: string[]][]
const surfaces = ['bg', 'panel', 'well', 'raised', 'hover', 'on']
const text: Pairs = [
  ['text', surfaces], ['soft', surfaces], ['muted', surfaces],
  ['ink', ['accent']], ['white', ['black']],
  ['red-ink', ['red', 'red-strong']],
  ['red-text', ['panel', 'raised', 'hover', 'red-bg']],
  ['red-soft', ['red-bg', 'panel', 'on']],
  ['amber-text', ['amber-bg', 'panel']],
  ['green-text', ['green-bg']]
]
// Edges of controls and pictures, focus, what is chosen, and icons that say something.
const marks: Pairs = [
  ['control', ['bg', 'panel', 'well', 'raised', 'hover']],
  // Focus is also on the ground of a message, around its buttons.
  ['accent', surfaces], ['focus', [...surfaces, 'red-bg', 'amber-bg', 'green-bg']],
  ['white', ['control']], ['ink', ['accent']],
  ['red', ['red-bg', 'panel']], ['amber', ['amber-bg']], ['green', ['green-bg']], ['green-mark', ['panel']]
]

for (const mode of names) {
  for (const [what, pairs, least] of [['text', text, 4.5], ['marks', marks, 3]] as const) {
    test(`${mode}: ${what} have a contrast of at least ${least}:1`, () => {
      const low = pairs.flatMap(([front, backs]) => backs.map((back) => {
        assert.ok(colours[mode][front] && colours[mode][back], `${front} on ${back}`)
        const ratio = contrast(colours[mode][front], colours[mode][back])
        return ratio < least ? `${front} on ${back}: ${ratio.toFixed(2)}` : ''
      })).filter(Boolean)
      assert.deepEqual(low, [])
    })
  }
  test(`${mode}: the edge of a picture and of a black or white swatch shows`, () => {
    // Around pictures: white ones on the light grounds, black ones on the dark.
    // White and black ones: swatches in every mode, and pictures on any of its grounds.
    for (const picture of ['#ffffff', '#000000']) assert.ok(contrast(colours[mode].control, picture) >= 3, picture)
    for (const back of ['panel', 'raised', 'well']) assert.ok(contrast(colours[mode].control, colours[mode][back]) >= 3, back)
  })
}

test('a selection shows on white, black and grey pictures', () => {
  // Its marks are a light and a dark line beside each other.
  for (const picture of ['#ffffff', '#000000', '#808080', '#767676', '#959595']) {
    const best = Math.max(contrast(shared.white, picture), contrast(shared['mark-dark'], picture))
    assert.ok(best >= 3, `${picture}: ${best.toFixed(2)}`)
  }
})

test('every mode defines the same names, and none of them those that no mode changes', () => {
  const defined = (text: string) => [...text.matchAll(/^\s*(--[\w-]+|color-scheme):/gm)].map((found) => found[1])
  for (const mode of names) assert.deepEqual(defined(modes[mode]), defined(modes.light), mode)
  for (const name of Object.keys(shared)) assert.ok(!defined(modes.light).includes(`--${name}`), name)
  assert.match(modes.light, /color-scheme: light;/)
  assert.match(modes.grey, /color-scheme: light;/)
  assert.match(modes.dark, /color-scheme: dark;/)
})

test('the colours are only in theme.css', () => {
  const sheets = ['styles/app.css', 'components/history.css', 'components/editor/editor.css']
  for (const sheet of sheets) assert.deepEqual(read(sheet).match(/#[0-9a-f]{3,8}(?![\w-])|rgba?\(|prefers-color-scheme/gi), null, sheet)
  for (const name of readdirSync(new URL('../src/components', import.meta.url)).filter((name) => name.endsWith('.tsx'))) {
    assert.deepEqual(read(`components/${name}`).match(/['"]#[0-9a-f]{3,8}['"]|rgba?\(/gi), null, name)
  }
  for (const used of new Set(sheets.flatMap((sheet) => [...read(sheet).matchAll(/var\(--([\w-]+)\)/g)].map((found) => found[1])))) {
    assert.ok(colours.light[used], `--${used} is not in theme.css`)
  }
})

test('what is seen before the styles are there has the backgrounds of theme.css', () => {
  const page = file('index.html')
  const rust = file('src-tauri/src/appearance.rs')
  const full = (colour: string) => colour.length === 4 ? `#${[...colour.slice(1)].map((c) => c + c).join('')}` : colour
  for (const mode of names) {
    const selector = mode === 'light' ? 'html' : `html\\[data-theme=${mode}\\]`
    assert.equal(page.match(new RegExp(`^\\s*${selector} \\{ background: (#[0-9a-f]+)`, 'm'))?.[1], colours[mode].bg, mode)
    const tones = rust.match(new RegExp(`Self::${mode[0].toUpperCase()}${mode.slice(1)} => \\(0x([0-9a-f]{6}), 0x([0-9a-f]{6})\\)`))
    assert.deepEqual(tones?.slice(1).map((hex) => `#${hex}`), [full(colours[mode].bg), full(colours[mode].panel)], mode)
  }
})

test('the marks over a picture of a video show, even over a white one', () => {
  // --badge is see-through black: what it gives over white is the worst case.
  const alpha = parseInt(shared.badge.length === 5 ? shared.badge[4].repeat(2) : shared.badge.slice(7), 16) / 255
  const channel = Math.round(255 * (1 - alpha)).toString(16).padStart(2, '0')
  assert.ok(contrast(shared.white, `#${channel.repeat(3)}`) >= 3)
})
