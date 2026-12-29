// The large picture of the history: only the latest one wanted is asked for and shown.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createViews, superseded, type ViewJob } from '../src/components/views.ts'

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
const job = (id: number): ViewJob => ({ key: String(id), id, width: 10, height: 10 })

function setup(slow: number) {
  const asked: { id: number; ok: () => void; fail: (error: string) => void }[] = []
  const shown: string[] = []
  const views = createViews<ViewJob>(
    ({ id }) => new Promise((resolve, reject) => asked.push({ id, ok: () => resolve(new ArrayBuffer(id)), fail: reject })),
    (done, answer) => shown.push('error' in answer ? `${done.id}: ${answer.error}` : String(done.id)),
    slow
  )
  return { asked, shown, views, ids: () => asked.map((one) => one.id) }
}

test('quick moves ask for the first and the last one only, and show the last', async () => {
  const { asked, shown, views, ids } = setup(1000)
  for (let id = 1; id <= 9; id++) views.want(job(id))
  assert.deepEqual(ids(), [1])
  asked[0].ok()
  await wait(1)
  assert.deepEqual(ids(), [1, 9])
  asked[1].ok()
  await wait(1)
  assert.deepEqual(shown, ['9'])
  views.close()
})

test('a late answer does not replace a newer one, and only a few are left waiting', async () => {
  const { asked, shown, views, ids } = setup(10)
  for (let id = 1; id <= 8; id++) {
    views.want(job(id))
    await wait(25)
  }
  assert.deepEqual(ids(), [1, 2, 3, 4])
  asked[0].ok()
  await wait(1)
  assert.deepEqual(ids(), [1, 2, 3, 4, 8])
  asked[4].ok()
  await wait(1)
  asked[1].ok()
  asked[2].fail('it is gone')
  await wait(1)
  assert.deepEqual(shown, ['8'])
  views.close()
})

test('one that was superseded is asked for again when it is wanted', async () => {
  const { asked, shown, views, ids } = setup(10)
  views.want(job(1))
  await wait(25)
  views.want(job(2))
  views.want(job(1))
  // The second was asked for, and holds up the next for a moment.
  asked[0].fail(superseded)
  await wait(25)
  assert.deepEqual(ids(), [1, 2, 1])
  asked[2].fail('it is damaged')
  await wait(1)
  assert.deepEqual(shown, ['1: it is damaged'])
  views.close()
})
