# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Project initialization wizard parsing is being hardened so newer model outputs can still populate the confirmation page instead of leaving it blank.
- Model debug mode is implemented for common LLM request paths, with in-memory frontend logs and backend request/response/error events that omit API keys.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Added model debug mode in Settings with recent request logs, copy/clear controls, request body display, and backend stream/fetch logging events.
- Hardened `ProjectWizard` parsing with fenced/balanced JSON extraction, output repair, alias normalization, and default structure filling for missing arrays/volumes.
- Added deterministic writing context pack backend module for outline, previous chapter tails, summaries, character profiles/states, plot threads, and timeline.
- Reworked writing Agent into staged required tool calls before final no-tool story generation.
- Added provider/model capability detection for OpenAI, DeepSeek, generic OpenAI-compatible gateways, DeepSeek reasoner fallback, and OpenAI reasoning token-parameter handling.

## Next Step
- Extend model debug logging to the remaining direct HTTP paths in knowledge extraction and skill analysis if deeper tracing is needed.

## Verification Baseline
- `cargo check` passed with only the existing `UnifiedBatchResult` dead_code warning.
- `cargo test llm_shared::tests` passed: 9 tests.
- `npm run build` passed for model debug mode with the existing large Vite chunk warning.
- `npm run build` passed for the ProjectWizard parsing fix with the existing large Vite chunk warning.
- `git diff --check` passed with only Windows LF-to-CRLF warnings.
