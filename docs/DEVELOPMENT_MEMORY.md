# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Long-form writing optimization has a concrete TODO in `docs/WRITING_SYSTEM_OPTIMIZATION_TODO.md`: ContextPackV2, writing contract, quality gate, serial state update, coherent skill reading, and UI observability.
- ContextPackV2 is implemented and exposed through `preview_chapter_context`; the writing page can preview chapter contract, previous-bridge, gaps, and token budget before generation.
- Project initialization wizard now prefers compact JSON-only generation and can recover a confirmation draft from Markdown prose when a model omits/truncates JSON.
- Long context mode is available in Settings: it recommends official 1M-capable models and expands writing context packs without sending non-standard API parameters.
- Model max output tokens are configurable in Settings, defaulting to 32000, and are shared by chat, initialization, writing, summaries, knowledge extraction, and skill analysis calls.
- Model debug mode is implemented for common LLM request paths, with in-memory frontend logs and backend request/response/error/stream-complete events that omit API keys and include stream finish reasons.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Implemented ContextPackV2 with chapter contract, opening bridge, continuity facts, context gaps, source refs, stable budget hash, Tauri preview command, frontend API/types, and a writing-page preview panel.
- Added detailed writing system optimization TODO with defect map, missing-risk audit, phased implementation tasks, and acceptance criteria.
- Added global max output tokens setting: default 32000, persisted in Settings, normalized before requests, and wired through frontend/backend LLM call paths.
- Decoupled long context mode from output budget so long context only controls context-pack strategy while max_tokens / max_completion_tokens comes from the new setting.
- Added long context mode based on official model capability behavior: settings toggle, recommended OpenAI/DeepSeek long-context models, and expanded writing context packs.
- Hardened project initialization against non-JSON model output: compact JSON prompt, Markdown fallback extraction for title/genre/conflict/volumes/entities, recovered-draft warning, larger generation cap, and stream `finish_reason` debug detail.
- Added model debug mode in Settings with recent request logs, copy/clear controls, request body display, and backend stream/fetch logging events.
- Hardened `ProjectWizard` parsing with fenced/balanced JSON extraction, output repair, alias normalization, and default structure filling for missing arrays/volumes.

## Next Step
- Implement the first `write_quality` Quality Gate slice: story tag extraction, empty/short output, repetition, engineering-term leakage, and a `QualityReport` command.

## Verification Baseline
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
