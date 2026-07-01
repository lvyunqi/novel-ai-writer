# Development Memory

## Current State
- Writing Agent four-stage modernization is locally implemented and verified: provider capabilities, strict tool schemas, staged tool state machine, deterministic context pack, and model-specific fallbacks.
- Frontend writing flow now passes chapter location and involved characters into `agent_write`, and prompts prefer the backend context pack before optional fine-grained lookup.
- Claude native adaptation remains intentionally out of scope for now.

## Recent Completion
- Added deterministic writing context pack backend module for outline, previous chapter tails, summaries, character profiles/states, plot threads, and timeline.
- Reworked writing Agent into staged required tool calls before final no-tool story generation.
- Added provider/model capability detection for OpenAI, DeepSeek, generic OpenAI-compatible gateways, DeepSeek reasoner fallback, and OpenAI reasoning token-parameter handling.
- Added tool-stage fallback to backend context pack when compatible gateways reject tool calls.

## Next Step
- Commit and push the completed writing Agent tool modernization slice.

## Verification Baseline
- `cargo test llm_shared::tests` passed: 9 tests.
- `cargo check` passed with only the existing `UnifiedBatchResult` dead_code warning.
- `npm run build` passed with the existing large Vite chunk warning.
- `git diff --check` passed with only Windows LF-to-CRLF warnings.
