// The one theme, styles/theme.css: text and controls stay easy to see on it. Every pair of
// colours that the styles really use is named here.

import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { test } from 'node:test'

const read = (path: string) => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')
const theme = read('styles/theme.css')
const colours = Object.fromEntries([...theme.matchAll(/--([\w-]+): (#[0-9a-f]+);/g)].map((found) => [found[1], found[2]]))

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
  ['accent', surfaces], ['focus', surfaces],
  ['white', ['control']], ['ink', ['accent']],
  ['red', ['red-bg', 'panel']], ['amber', ['amber-bg']], ['green', ['green-bg']], ['green-mark', ['panel']]
]

for (const [what, pairs, least] of [['text', text, 4.5], ['marks', marks, 3]] as const) {
  test(`${what} have a contrast of at least ${least}:1`, () => {
    const low = pairs.flatMap(([front, backs]) => backs.map((back) => {
      assert.ok(colours[front] && colours[back], `${front} on ${back}`)
      const ratio = contrast(colours[front], colours[back])
      return ratio < least ? `${front} on ${back}: ${ratio.toFixed(2)}` : ''
    })).filter(Boolean)
    assert.deepEqual(low, [])
  })
}

test('a selection shows on white, black and grey pictures', () => {
  // Its marks are a light and a dark line beside each other.
  for (const picture of ['#ffffff', '#000000', '#808080', '#767676', '#959595']) {
    const best = Math.max(contrast(colours.white, picture), contrast(colours['mark-dark'], picture))
    assert.ok(best >= 3, `${picture}: ${best.toFixed(2)}`)
  }
})

test('there is one theme, light, and it holds every colour of the styles', () => {
  assert.match(theme, /color-scheme: light;/)
  const sheets = ['styles/app.css', 'components/history.css', 'components/editor/editor.css']
  for (const sheet of sheets) assert.deepEqual(read(sheet).match(/#[0-9a-f]{3,8}(?![\w-])|rgba?\(|prefers-color-scheme/gi), null, sheet)
  for (const file of readdirSync(new URL('../src/components', import.meta.url)).filter((name) => name.endsWith('.tsx'))) {
    assert.deepEqual(read(`components/${file}`).match(/['"]#[0-9a-f]{3,8}['"]|rgba?\(/gi), null, file)
  }
  for (const used of new Set(sheets.flatMap((sheet) => [...read(sheet).matchAll(/var\(--([\w-]+)\)/g)].map((found) => found[1])))) {
    assert.ok(colours[used], `--${used} is not in theme.css`)
  }
  // What is seen before the styles are there.
  assert.ok(readFileSync(new URL('../index.html', import.meta.url), 'utf8').includes(`background: ${colours.bg}`))
})

test('the marks over a picture of a video show, even over a white one', () => {
  // --badge is see-through black: what it gives over white is the worst case.
  const alpha = parseInt(colours.badge.length === 5 ? colours.badge[4].repeat(2) : colours.badge.slice(7), 16) / 255
  const channel = Math.round(255 * (1 - alpha)).toString(16).padStart(2, '0')
  assert.ok(contrast(colours.white, `#${channel.repeat(3)}`) >= 3)
})
