# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Project initialization wizard now prefers compact JSON-only generation and can recover a confirmation draft from Markdown prose when a model omits/truncates JSON.
- Long context mode is available in Settings: it recommends official 1M-capable models, raises app-side token budgets, and expands writing context packs without sending non-standard API parameters.
- Model debug mode is implemented for common LLM request paths, with in-memory frontend logs and backend request/response/error/stream-complete events that omit API keys and include stream finish reasons.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Added long context mode based on official model capability behavior: settings toggle, recommended OpenAI/DeepSeek long-context models, larger generation budgets, and expanded writing context packs.
- Hardened project initialization against non-JSON model output: compact JSON prompt, Markdown fallback extraction for title/genre/conflict/volumes/entities, recovered-draft warning, larger generation cap, and stream `finish_reason` debug detail.
- Added model debug mode in Settings with recent request logs, copy/clear controls, request body display, and backend stream/fetch logging events.
- Hardened `ProjectWizard` parsing with fenced/balanced JSON extraction, output repair, alias normalization, and default structure filling for missing arrays/volumes.
- Added deterministic writing context pack backend module for outline, previous chapter tails, summaries, character profiles/states, plot threads, and timeline.
- Reworked writing Agent into staged required tool calls before final no-tool story generation.

## Next Step
- Test long context mode in the running dev app with a 1M-capable model and inspect debug logs for larger max token budgets and expanded context-pack behavior.

## Verification Baseline
- `cargo check` passed for long context mode with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed for long context mode: 9 tests.
- `npm run build` passed for long context mode with the existing large Vite chunk warning.
- Parsed the reported failed raw output as Markdown fallback: 5 volumes detected, 200 target chapters recovered.
- `cargo check` passed with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed: 9 tests.
- `npm run build` passed for Markdown fallback parsing with the existing large Vite chunk warning.
- `git diff --check` passed with only Windows LF-to-CRLF warnings.
