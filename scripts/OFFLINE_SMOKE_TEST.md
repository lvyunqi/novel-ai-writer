# Offline Manual Smoke Test

This checklist verifies the writing-system optimization flow without making paid/live model calls by default.

## Preconditions

- Run from the repository root on Windows PowerShell.
- Keep model/API calls disabled unless you deliberately switch to a sandbox provider.
- Do not commit `target/`, `dist/`, or local Cargo line-ending noise.

## Automated Baseline

Run these first:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml llm_shared::tests -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml write_quality -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml agent_context -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml agent::tests -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml state_delta -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml knowledge::tests -- --nocapture
cargo test --manifest-path src-tauri/Cargo.toml skill::tests -- --nocapture
cargo check --manifest-path src-tauri/Cargo.toml
npm run build
git diff --check
```

## Manual UI Smoke

1. Project initialization
   - Start the app with a disposable test project.
   - Create a novel from a compact prompt.
   - Confirm the initialization preview renders volumes/chapters instead of a blank parse page.
   - If parsing fails, copy the raw model output and verify the Markdown/JSON fallback message is actionable.

2. Context preview
   - Open `Write`, select a chapter with Chinese volume/chapter names.
   - Click `刷新` in `上下文预览`.
   - Confirm the panel shows context pack version, hash, token estimate, chapter contract, opening bridge, gaps/conflicts, and copy button.
   - Edit target words, chapter goal, required beats, forbidden moves, ending hook, and emotional target.
   - Confirm the contract state switches to `待确认`, then click `确认契约`.

3. Single-chapter generation gate
   - Try `AI 一键生成本章` before confirming the contract; it must block and ask for confirmation.
   - After confirmation, make a small project change that affects context, then generate; stale hash detection must block and ask for re-preview.
   - With debug enabled, inspect Settings debug logs and confirm request body contains no API key but does include prompt/context version and the confirmed contract payload.

4. Quality blocking
   - Paste deliberately bad output, for example missing `<story>`, repeated paragraphs, or engineering terms.
   - Run `重新质检`.
   - Confirm blocked issues appear, manual save remains possible, and state extraction/write buttons are blocked for blocked quality.

5. State update
   - Paste a valid chapter and save.
   - Click `重新抽取状态`.
   - Confirm candidate deltas show category/change type/evidence/confidence and blocked candidates are not selectable.
   - Apply selected candidates and verify sync status becomes `synced`.
   - Edit the chapter afterward and confirm sync becomes stale; test rollback or re-extract.

6. Next-chapter continuity
   - Select the next chapter and refresh context preview.
   - Confirm the context pack includes the previous chapter summary/state changes and opening bridge.

7. Skill coherent reading
   - Import a short disposable text novel into a skill.
   - Use `连贯读文` mode.
   - Confirm Stage 0 boundaries, staged progress, cancellation, `继续分析（使用阶段缓存）`, and `预览产物` all work.
   - Confirm previews default to readable summaries and raw YAML/JSON is hidden behind advanced expansion.

## Pass Criteria

- No live model batch tests are required for regression baseline.
- Debug snapshots must redact API keys.
- Chinese paths and chapter names must display and round-trip correctly.
- Existing warnings are acceptable only if they are the known `UnifiedBatchResult` dead code warning and Vite large chunk warning.