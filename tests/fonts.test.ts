// The font list leaves out families that the WebView does not know by their name.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { drawable, drawableFonts } from '../src/components/editor/fonts.ts'

// As a canvas: a name it knows has its own size, any other is drawn in the fallback.
const known: Record<string, string> = { 'Gill Sans Ultra Bold': '900', Consolas: '500', 'Times New Roman': '400' }
const measure = (font: string) => {
  const [, name, fallback] = /^100px (?:"(.*)", )?(monospace|serif)$/.exec(font)!
  return known[name] ?? (fallback === 'monospace' ? '500' : '400')
}

test('a family that would be drawn in a substitute is not listed', () => {
  const families = ['Gill Sans', 'Gill Sans Ultra Bold', 'Consolas', 'Times New Roman'].map((name) => ({ name }))
  assert.deepEqual(drawableFonts(families, measure).map(({ name }) => name), ['Gill Sans Ultra Bold', 'Consolas', 'Times New Roman'])
})

test('the font that a fallback happens to be is still listed', () => {
  assert.ok(drawable('Consolas', measure))
  assert.ok(drawable('Times New Roman', measure))
  assert.ok(!drawable('No such font', measure))
})
