# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Long-form writing optimization has a concrete TODO in `docs/WRITING_SYSTEM_OPTIMIZATION_TODO.md`: ContextPackV2, writing contract, quality gate, serial state update, coherent skill reading, and UI observability.
- ContextPackV2 is implemented and exposed through `preview_chapter_context`; the writing page can preview chapter contract, previous-bridge, gaps, and token budget before generation.
- Basic Quality Gate is implemented through `check_write_quality`; the writing page can show/copy/debug-log a report after generation/manual checks, run warning-level opening-bridge/required-beat checks from the context preview, and skip automatic knowledge extraction when blocked.
- P4 state update modernization has a guarded candidate-delta loop: preview, deterministic/knowledge-aware validation, user selection, backend revalidation, confirmed write-in to knowledge entries, plot-thread history, main timeline events, character state snapshots, deterministic chapter status summaries, state-write error surfacing, chapter-level generation locks, and rollback/resync when chapter text diverges.
- Project initialization wizard now prefers compact JSON-only generation and can recover a confirmation draft from Markdown prose when a model omits/truncates JSON.
- Long context mode is available in Settings: it recommends official 1M-capable models and expands writing context packs without sending non-standard API parameters.
- Model max output tokens are configurable in Settings, defaulting to 32000, and are shared by chat, initialization, writing, summaries, knowledge extraction, and skill analysis calls.
- Model debug mode is implemented for common LLM request paths, with in-memory frontend logs and backend request/response/error/stream-complete events that omit API keys and include stream finish reasons.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Added P5 Stage 5 skill KB indexes: generated indexes now group entries by scene, emotion target, narrative function, and character relationship; retrieval scores execution instructions and index hits; the Skills page can filter KB entries by generated execution indexes.
- Added P5 Stage 4 execution-oriented Skill KB entries: generated/manual entries now carry applicable scenes and `execution_instruction_template`, source chapters are preserved, example passages are capped, search/list APIs return the instruction, and the Skills page shows it on expanded entries.
- Added P5 coherent reading stages: Stage 1 thin-read cache, Stage 2 rolling memory cache, coherent prompts that carry rolling context, Stage 3 style-summary source built from thin read + rolling memory + per-dimension KB samples instead of the old first-50 KB truncation, and frontend staged progress display.
- Added P5 Stage 0 chapter boundary tables: import/preview now produce filename/index/title/char-count/offset/confidence/hash records, confirmed imports cache `chapter_boundaries.yaml`, skill analysis reads boundary metadata into prompts, and the skill import UI previews/acknowledges boundaries.
- Added P5 skill analysis mode plumbing: skill meta now records schema version and `analysis_mode`, default analysis is coherent serial with one chapter/worker, fast parallel remains an advanced frontend option, progress reports the active mode, and cancellation explains cached resume behavior.

## Next Step
- Start P6 knowledge governance by adding source_refs/confidence/status to knowledge entries without promoting candidates into confirmed continuity facts.

## Verification Baseline
- `cargo test skill::tests` passed for P5 Stage 5 skill indexes and execution-instruction scoring: 7 tests.
- `cargo check` passed for P5 Stage 5 with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for P5 Stage 5 UI with the existing large Vite chunk warning.
- `git diff --check` passed for P5 Stage 5 with only Windows LF-to-CRLF warnings.
- `cargo test skill::tests` passed for P5 Stage 4 execution-instruction KB entries: 5 tests.
- `cargo check` passed for P5 Stage 4 with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for P5 Stage 4 UI with the existing large Vite chunk warning.
- `git diff --check` passed for P5 Stage 4 with only Windows LF-to-CRLF warnings.
- `cargo test skill::tests` passed for P5 coherent reading stages: 4 tests.
- `cargo check` passed for P5 coherent reading stages with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for P5 staged progress UI with the existing large Vite chunk warning.
- `git diff --check` passed for P5 coherent reading stages with only Windows LF-to-CRLF warnings.
- `cargo test skill::tests` passed for P5 Stage 0 chapter boundaries: 3 tests.
- `cargo check` passed for P5 Stage 0 with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for P5 Stage 0 UI with the existing large Vite chunk warning.
- `git diff --check` passed for P5 Stage 0 with only Windows LF-to-CRLF warnings.
- `cargo test state_delta` passed for StateDelta rollback/resync support: 14 tests.
- `cargo test agent_context` passed after rollback/resync changes: 4 tests.
- `cargo check` passed after rollback/resync changes with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for rollback/resync UI with the existing large Vite chunk warning.
- `git diff --check` passed for rollback/resync changes with only Windows LF-to-CRLF warnings.
- `cargo test chapter_generation_lock` passed: 2 tests.
- `cargo test state_delta` passed for StateDelta lock/error coverage: 12 tests.
- `cargo test agent_context` passed after chapter-lock changes: 4 tests.
- `cargo check` passed after chapter-lock changes with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test state_delta` passed for deterministic StateDelta summaries: 11 tests.
- `cargo test agent_context` passed for summary/latest-state visibility: 4 tests.
- `cargo test state_delta` passed for character-state StateDelta write-in: 10 tests.
- `cargo test agent_context` passed for next-chapter latest-state visibility: 4 tests.
- `cargo test state_delta` passed for StateDelta confirmation/write path: 10 tests.
- `cargo check` passed for StateDelta confirmation/write path with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for StateDelta confirmation/write UI with the existing large Vite chunk warning.
- `cargo test state_delta` passed for knowledge-aware StateDelta validation: 6 tests.
- `cargo check` passed for knowledge-aware StateDelta validation with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for knowledge-aware StateDelta validation with the existing large Vite chunk warning.
- `git diff --check` passed for knowledge-aware StateDelta validation with only Windows LF-to-CRLF warnings.
- `cargo test state_delta` passed for StateDelta validation: 2 tests.
- `cargo check` passed for StateDelta validation with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for StateDelta validation UI with the existing large Vite chunk warning.
- `cargo test state_delta` passed for StateDelta candidate parsing: 1 test.
- `cargo check` passed for StateDelta preview with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for StateDelta preview UI with the existing large Vite chunk warning.
- `npm run build` passed for QualityReport copy/debug-log UI with the existing large Vite chunk warning.
- `cargo test write_quality` passed for context-aware Quality Gate: 7 tests.
- `cargo check` passed for context-aware Quality Gate with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for context-aware Quality Gate UI with the existing large Vite chunk warning.
- `cargo test write_quality` passed for Quality Gate: 5 tests.
- `cargo check` passed for Quality Gate with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for Quality Gate UI with the existing large Vite chunk warning.
- `cargo test agent_context` passed for ContextPackV2 preview: 3 tests.
- `cargo check` passed for ContextPackV2 preview with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed for ContextPackV2 preview with the existing large Vite chunk warning.
- `npm run build` passed for configurable max output tokens with the existing large Vite chunk warning.
- `cargo check` passed for configurable max output tokens with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed for configurable max output tokens: 9 tests.
- `git diff --check` passed for configurable max output tokens with only Windows LF-to-CRLF warnings.
- `cargo check` passed for long context mode with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed for long context mode: 9 tests.
- `npm run build` passed for long context mode with the existing large Vite chunk warning.
- Parsed the reported failed raw output as Markdown fallback: 5 volumes detected, 200 target chapters recovered.
- `cargo check` passed with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed: 9 tests.
- `npm run build` passed for Markdown fallback parsing with the existing large Vite chunk warning.
- `git diff --check` passed with only Windows LF-to-CRLF warnings.
