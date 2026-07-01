# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Long-form writing optimization has a concrete TODO in `docs/WRITING_SYSTEM_OPTIMIZATION_TODO.md`: ContextPackV2, writing contract, quality gate, serial state update, coherent skill reading, and UI observability.
- ContextPackV2 is implemented and exposed through `preview_chapter_context`; the writing page can preview chapter contract, previous-bridge, gaps, and token budget before generation.
- Basic Quality Gate is implemented through `check_write_quality`; the writing page can show/copy/debug-log a report after generation/manual checks, run warning-level opening-bridge/required-beat checks from the context preview, and skip automatic knowledge extraction when blocked.
- P4 state update modernization has a guarded candidate-delta loop: preview, deterministic/knowledge-aware validation, user selection, backend revalidation, confirmed write-in to knowledge entries, plot-thread history, main timeline events, character state snapshots, and deterministic chapter status summaries.
- Project initialization wizard now prefers compact JSON-only generation and can recover a confirmation draft from Markdown prose when a model omits/truncates JSON.
- Long context mode is available in Settings: it recommends official 1M-capable models and expands writing context packs without sending non-standard API parameters.
- Model max output tokens are configurable in Settings, defaulting to 32000, and are shared by chat, initialization, writing, summaries, knowledge extraction, and skill analysis calls.
- Model debug mode is implemented for common LLM request paths, with in-memory frontend logs and backend request/response/error/stream-complete events that omit API keys and include stream finish reasons.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Added deterministic write-after summaries for confirmed StateDelta changes, upserting a Tier 1 chapter status brief that ContextPackV2 can read without another model call.
- Extended confirmed StateDelta write-in to character state snapshots and added an agent-context regression test proving the next chapter context pack reads the newly written latest state.
- Added the StateDelta confirmation/write path: Tauri `apply_state_delta`, frontend candidate selection and write button, backend revalidation, blocked-candidate refusal, alias merge, main-timeline append, source/evidence history, and removal of the old direct model extraction from manual save.
- Added knowledge-aware StateDelta validation: existing KB entries are indexed once for alias hits, same-name/multi-entry conflicts, timeline ordering hints, and plot-thread status transition warnings, with focused unit coverage.
- Added deterministic validation to StateDelta candidates: category/change-type allowlists, source/evidence checks, confidence normalization, duplicate warnings, blocked/warning/valid counts, tests, and frontend validation badges.
- Added `StateDelta` candidate preview: backend `preview_state_delta` reads existing KB/state, asks the model for evidence-backed candidate changes, emits debug logs, and never writes memory; the writing page can preview candidates after quality checks.
- Added a debug handoff for QualityReport: the writing page can copy the full report JSON or push it into the existing in-memory model debug log with chapter and context-pack metadata.
- Extended Quality Gate with context-aware warning checks for opening bridge continuity and required beats. The frontend now passes `opening_bridge.previous_tail_excerpt` and `chapter_contract.required_beats` into `check_write_quality` and shows whether those checks ran.
- Added the first `write_quality` Quality Gate slice: deterministic story tag extraction, empty/short output checks, abnormal finish reason checks, repetition/loop detection, engineering-term leakage, Markdown/JSON leakage, target-length warning, Tauri command, frontend API, and writing-page report UI.
- Generation now runs quality check after the stream finishes; if `<story>` parsing leaves the editor blank but raw text is recoverable, the backend report can refill the story text for user review.
- Manual save now reruns stale quality checks and skips automatic knowledge extraction when the report is `blocked`, so bad output can be saved for inspection without contaminating long-term memory.
- Implemented ContextPackV2 with chapter contract, opening bridge, continuity facts, context gaps, source refs, stable budget hash, Tauri preview command, frontend API/types, and a writing-page preview panel.
- Added detailed writing system optimization TODO with defect map, missing-risk audit, phased implementation tasks, and acceptance criteria.
- Added global max output tokens setting: default 32000, persisted in Settings, normalized before requests, and wired through frontend/backend LLM call paths.
- Decoupled long context mode from output budget so long context only controls context-pack strategy while max_tokens / max_completion_tokens comes from the new setting.
- Added long context mode based on official model capability behavior: settings toggle, recommended OpenAI/DeepSeek long-context models, and expanded writing context packs.
- Hardened project initialization against non-JSON model output: compact JSON prompt, Markdown fallback extraction for title/genre/conflict/volumes/entities, recovered-draft warning, larger generation cap, and stream `finish_reason` debug detail.
- Added model debug mode in Settings with recent request logs, copy/clear controls, request body display, and backend stream/fetch logging events.
- Hardened `ProjectWizard` parsing with fenced/balanced JSON extraction, output repair, alias normalization, and default structure filling for missing arrays/volumes.

## Next Step
- Add retry/partial-failure handling and chapter-level write locks around the StateDelta confirmation flow.

## Verification Baseline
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
