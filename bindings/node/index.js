'use strict'

// Loads the native module for this system through native.js, which NAPI-RS
// writes. This file is written by hand: when nothing loads, it says why and
// what to do on this system, where native.js has one message for every cause.

const { explain } = require('./load-error.js')

try {
  require('./native.js')
} catch (error) {
  throw explain(error)
}

// Kept as a plain re-export, so that `import { preview } from 'document-svg'`
// finds the names.
module.exports = require('./native.js')
