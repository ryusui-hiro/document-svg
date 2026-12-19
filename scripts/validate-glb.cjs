#!/usr/bin/env node
// Check .glb files with the Khronos glTF Validator (issue #424).
//
// Usage: GLTF_VALIDATOR_DIR=DIR node scripts/validate-glb.cjs FILE.glb...
//
// DIR is where `npm install gltf-validator@VERSION` put its node_modules, so
// the validator stays out of the repository's own dependencies. Every file
// must come back with no errors and no warnings; infos and hints are printed
// but allowed. The exit status is 1 when any file fails.
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const dir = process.env.GLTF_VALIDATOR_DIR || process.cwd();
const validator = require(require.resolve('gltf-validator', { paths: [path.resolve(dir)] }));

async function main(files) {
  if (files.length === 0) {
    console.error('usage: validate-glb.cjs FILE.glb...');
    return 2;
  }
  let failed = 0;
  for (const file of files) {
    const bytes = new Uint8Array(fs.readFileSync(file));
    const report = await validator.validateBytes(bytes, { maxIssues: 100 });
    const issues = report.issues;
    console.log(
      `${file}: validator ${report.validatorVersion}, ` +
        `${issues.numErrors} error(s), ${issues.numWarnings} warning(s), ` +
        `${issues.numInfos} info(s), ${issues.numHints} hint(s)`,
    );
    for (const message of issues.messages) {
      console.log(`  [${message.severity}] ${message.code} ${message.pointer || ''}: ${message.message}`);
    }
    if (issues.numErrors > 0 || issues.numWarnings > 0) {
      failed += 1;
    }
  }
  return failed > 0 ? 1 : 0;
}

main(process.argv.slice(2)).then(
  (status) => process.exit(status),
  (error) => {
    console.error(error);
    process.exit(1);
  },
);
