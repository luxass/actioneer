# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.1](https://github.com/luxass/actioneer/compare/v0.3.0...v0.3.1) - 2026-12-29

### 🐛 Bug Fixes

- *(ci)* build the Apple Silicon release on a supported runner ([#53](https://github.com/luxass/actioneer/pull/53)) (by @luxass-devbox[bot])

### Contributors

* @luxass-devbox[bot]

## [0.3.0](https://github.com/luxass/actioneer/compare/v0.2.0...v0.3.0) - 2026-12-29

### 🐛 Bug Fixes

- *(scan)* report the actual version bump in update plans ([#47](https://github.com/luxass/actioneer/pull/47)) (by @luxass-devbox[bot])
- *(ci)* use stable Rust for Release Plz baseline checks ([#45](https://github.com/luxass/actioneer/pull/45)) (by @luxass-devbox[bot])
- *(ci)* use setup-rust v1.0.19 for Windows tool installation ([#42](https://github.com/luxass/actioneer/pull/42)) (by @luxass-devbox[bot])
- *(github)* refresh stale cache entries and validate commit pins ([#38](https://github.com/luxass/actioneer/pull/38)) (by @luxass-devbox[bot])
- *(scan)* fall back to eligible aged releases ([#30](https://github.com/luxass/actioneer/pull/30)) (by @luxass)
- *(audit)* report verifiable SHA provenance ([#33](https://github.com/luxass/actioneer/pull/33)) (by @luxass)
- *(scan)* skip remote checks for local workflows ([#32](https://github.com/luxass/actioneer/pull/32)) (by @luxass)
- *(ci)* repair release test command ([#29](https://github.com/luxass/actioneer/pull/29)) (by @luxass)
- *(cli)* honor apply execution modes ([#31](https://github.com/luxass/actioneer/pull/31)) (by @luxass)

### 💼 Other

- checkpoint before checking out rewrite/from-spec (by @luxass)

### 📚 Documentation

- simplify rewrite rules model (by @luxass)
- add rewrite specification (by @luxass)

### 🚀 Features

- *(engine)* update inline YAML action references ([#50](https://github.com/luxass/actioneer/pull/50)) (by @luxass-devbox[bot])
- *(tui)* adapt the update picker to terminal size ([#46](https://github.com/luxass/actioneer/pull/46)) (by @luxass-devbox[bot])
- *(scan)* filter actions by repository or subpath ([#51](https://github.com/luxass/actioneer/pull/51)) (by @luxass-devbox[bot])
- *(scan)* offer compatible updates for pre-1.0 actions ([#49](https://github.com/luxass/actioneer/pull/49)) (by @luxass-devbox[bot])
- *(scan)* preserve pin styles and update composite actions ([#43](https://github.com/luxass/actioneer/pull/43)) (by @luxass-devbox[bot])
- *(tui)* keep selections visible across terminal resizes ([#40](https://github.com/luxass/actioneer/pull/40)) (by @luxass-devbox[bot])
- *(scan)* update remote reusable workflows and guard bulk writes ([#39](https://github.com/luxass/actioneer/pull/39)) (by @luxass-devbox[bot])
- complete workflow pin auditing architecture ([#28](https://github.com/luxass/actioneer/pull/28)) (by @luxass)

### 🧪 Testing

- *(scan)* cover concurrent edits and mixed pin rewrites ([#48](https://github.com/luxass/actioneer/pull/48)) (by @luxass-devbox[bot])

### Contributors

* @luxass-devbox[bot]
* @renovate[bot]
* @luxass

## [0.2.0](https://github.com/luxass/actioneer/compare/v0.1.17...v0.2.0) - 2026-06-13

### 🚀 Features

- add minimum release age guard ([#26](https://github.com/luxass/actioneer/pull/26)) (by @luxass)
- add --filter flag to target specific actions non-interactively ([#25](https://github.com/luxass/actioneer/pull/25)) (by @luxass)

### 🚜 Refactor

- extract shared command pipeline, expand tests, enforce e2e in CI ([#20](https://github.com/luxass/actioneer/pull/20)) (by @luxass)

### Contributors

* @luxass

## [0.1.17](https://github.com/luxass/actioneer/compare/v0.1.16...v0.1.17) - 2026-06-11

### 🐛 Bug Fixes

- tidy update output ([#19](https://github.com/luxass/actioneer/pull/19)) (by @luxass)

### 💼 Other

- Refactor module layout and test harnesses ([#14](https://github.com/luxass/actioneer/pull/14)) (by @luxass)
- flat module layout, single Action type ([#13](https://github.com/luxass/actioneer/pull/13)) (by @luxass)

### 🚜 Refactor

- restructure ActionReference and WorkflowEdit ([#16](https://github.com/luxass/actioneer/pull/16)) (by @luxass)
- split action references from resolved updates ([#15](https://github.com/luxass/actioneer/pull/15)) (by @luxass)

### Contributors

* @luxass
