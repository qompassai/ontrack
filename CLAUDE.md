# CLAUDE.md — ontrack

`AGENTS.md` in this repo is the primary instruction file. Read it first;
this file only adds Claude Code notes specific to ontrack.

## What this repo is

ONTrack is a field route optimizer for technicians and service or
delivery crews: import a list of stops, get an efficient driving order
back, and open it in a maps app. It is not a medication tracker. Two
native apps share one Rust core library — a desktop app with an egui
GUI (Linux, Windows, macOS) and an Android NativeActivity app with a
Slint UI, distributed via Google Play and F-Droid. An MCP surface
(`server.json`, `ai.qompass/ontrack`) exposes the same core: parse stop
lists, geocode, build distance matrices, optimize, and export route
CSVs, with a live MCP Apps status board.

## Claude Code notes

- The Cargo workspace is `crates/ontrack-core`, `crates/ontrack-desktop`,
  and `crates/ontrack-mobile`. Route logic belongs in the core; the
  desktop and mobile crates are surfaces over it.
- `flake.nix` provides the pinned dev shell and validation apps
  (gates, publish-check, debug-smoke, release); see `docs/FLAKE.md`
  and `docs/BUILD.md`. `bacon.toml` is set up for watch-driven work.
- This repo already carries agent configuration directories (`.claude`,
  `.agents`, `.opencode`) — check them before adding agent-facing
  configuration of your own.
- Hard boundary, also stated in the flake: signing, keystore
  generation, and store submission scripts are human-gated and are
  intentionally absent from the flake's automated apps. Never run
  them, and never generate signing keys.
- Store-facing material has its own homes: `fastlane/`, `fdroiddata/`,
  `playstore/`, and the submission checklists in `docs/`. Keep
  metadata changes there rather than in app code.
- Check `TODO.md` and `.ai/memory/current.md` before release work —
  project memory records known open UI bugs and Owner-only remainders
  that should not be rediscovered from scratch.
