// Inspection recipes from Node.js, on the same fixtures and expectations
// as the Rust tests (tests/fixtures/recipe). No model: external steps take
// the stored answers.
const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const path = require('node:path')
const test = require('node:test')

const {
  applyRecipe,
  dryRunRecipe,
  exportRecipe,
  indexDocument,
  planRecipe,
  recipeMetrics,
  replayRecipe,
  validateRecipe,
} = require('../index.js')

const fixtures = path.join(__dirname, '..', '..', '..', 'tests', 'fixtures', 'recipe')
const read = (name) => JSON.parse(readFileSync(path.join(fixtures, name), 'utf8'))
const cases = read('cases.json')

async function documents(files) {
  const result = {}
  for (const [role, file] of Object.entries(files)) {
    result[role] = await indexDocument(path.join(fixtures, file), { documentId: cases.documentIds[file] })
  }
  return result
}

const display = (value) => {
  if (!value) return undefined
  if (value.type === 'quantity') return `${format(value.value)} ${value.unit}`
  if (value.type === 'number') return format(value.value)
  return String(value.value)
}
// As the engine displays numbers: integers plainly, others to six decimals.
const format = (number) => (Number.isInteger(number) ? String(number) : String(Number(number.toFixed(6))))

test('every fixture run resolves, extracts and proposes as in Rust', async () => {
  for (const expected of cases.runs) {
    const options = expected.external ? { external: read(expected.external) } : undefined
    const run = planRecipe(read(expected.recipe), await documents(expected.documents), options)
    assert.equal(run.status, expected.status, expected.name)
    for (const [step, text] of Object.entries(expected.targets)) {
      const target = run.targets.find((entry) => entry.stepId === step)
      assert.equal(target.status, 'resolved', `${expected.name} ${step}`)
      assert.equal(target.text, text, `${expected.name} ${step}`)
    }
    for (const [step, status] of Object.entries(expected.targetStatus)) {
      assert.equal(run.targets.find((entry) => entry.stepId === step).status, status, `${expected.name} ${step}`)
    }
    for (const [step, value] of Object.entries(expected.values)) {
      const record = run.steps.find((entry) => entry.stepId === step)
      assert.equal(display(record.value), value, `${expected.name} ${step}`)
    }
    assert.deepEqual(run.proposals.map((proposal) => proposal.stepId), expected.proposals, expected.name)
    for (const reason of expected.reasons) {
      assert.ok(run.reasons.some((said) => said.includes(reason)), `${expected.name}: ${reason}`)
    }
  }
})

test('validateRecipe reports unsupported steps instead of skipping them', () => {
  const recipe = read('recipes/pump-inspection.recipe.json')
  assert.equal(validateRecipe(recipe).valid, true)
  const broken = { ...recipe, steps: [...recipe.steps, { id: 'shell', type: 'script' }] }
  const report = validateRecipe(broken)
  assert.equal(report.valid, false)
  assert.deepEqual(report.unsupportedSteps, ['script'])
  const wrong = validateRecipe(recipe, { minimumPressure: { value: 0.1, unit: 'MPa' } })
  assert.ok(wrong.issues.some((issue) => issue.code === 'invalid_variable'))
})

test('dry run, apply once, resend, and a stale plan is refused', async () => {
  const recipe = read('recipes/pump-inspection.recipe.json')
  const docs = await documents({ report: 'documents/report-b.pdf', spec: 'documents/spec.xlsx' })
  const { run, dryRun } = dryRunRecipe(recipe, docs)
  assert.equal(dryRun.wouldAdd.length, 1)
  assert.equal(dryRun.annotationsChanged, false)
  const sidecar = { schemaVersion: '1.0', documentId: 'fixture-report-b', revision: 0, annotations: [] }
  const first = applyRecipe(run, sidecar, docs)
  assert.equal(first.report.applied.length, 1)
  assert.equal(first.annotations.revision, 1)
  assert.equal(sidecar.annotations.length, 0)
  const again = applyRecipe(run, first.annotations, docs)
  assert.equal(again.report.applied.length, 0)
  assert.equal(again.report.alreadyApplied.length, 1)
  assert.deepEqual(again.annotations, first.annotations)
  const other = await documents({ report: 'documents/report-a.pdf', spec: 'documents/spec.xlsx' })
  assert.throws(() => applyRecipe(run, sidecar, other), /stale_document/)
  const changed = { ...first.annotations, revision: 5 }
  assert.throws(() => applyRecipe(run, changed, docs), /stale_annotations/)
})

test('replay reproduces a run from its stored external answer', async () => {
  const recipe = read('recipes/remarks-review.recipe.json')
  const docs = await documents({ report: 'documents/report-b.pdf' })
  const waiting = planRecipe(recipe, docs)
  assert.equal(waiting.status, 'blocked')
  assert.equal(waiting.pendingExternal[0].inputsDigest, read('external/remarks-report-b.json')[0].inputsDigest)
  const run = planRecipe(recipe, docs, { external: read('external/remarks-report-b.json') })
  assert.equal(run.proposals[0].annotation.origin.type, 'ai')
  const replay = replayRecipe(run, recipe, docs)
  assert.equal(replay.reproduced, true, replay.differences.join('; '))
  const metrics = recipeMetrics([run, waiting])
  assert.equal(metrics.completed, 1)
  assert.equal(metrics.blocked, 1)
})

test('exportRecipe leaves the demonstration logs out', () => {
  const exported = exportRecipe(read('pump-inspection.package.json'))
  assert.equal(exported.demonstrations, undefined)
  assert.equal(exported.demonstrationSummaries[0].id, 'demo-1')
  assert.ok(!JSON.stringify(exported).includes('pointer'))
  const full = exportRecipe(read('pump-inspection.package.json'), true)
  assert.equal(full.demonstrations.length, 1)
})
