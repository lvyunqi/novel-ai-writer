# 小说连续性评测

写作与修订共用 Rust 内核。第一阶段用下方离线命令建立基线，第二阶段把章节范围、人物记忆和证据检索接入生成流程。第三阶段可使用文末接口替换工具调度策略。

在仓库根目录执行以下命令。评测只在系统临时目录生成一次性小说，结束时自动清理。离线运行不请求模型。

```sh
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib agent_evaluation -- --nocapture
```

运行日志中的 `NOVEL_EVAL` 行包含完整 JSON。也可在执行前设置 `NOVEL_EVAL_REPORT`，将报告写到指定文件，推荐使用绝对路径。Cargo 测试中的相对路径从 `src-tauri` 起算。PowerShell 示例使用系统临时目录。

```powershell
$env:NOVEL_EVAL_REPORT = Join-Path ([System.IO.Path]::GetTempPath()) 'novel-evaluation.json'
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib story_continuity_suite -- --nocapture
Get-Content -Raw -LiteralPath $env:NOVEL_EVAL_REPORT
Remove-Item Env:NOVEL_EVAL_REPORT
```

## 流水线报告

在 GitHub Actions 的 `Build & Release` 运行页打开 Artifacts。现有 Rust 单元测试只在 Ubuntu 和 Windows 执行，每个任务复用同一次 `cargo test --locked --release --lib` 生成 JSON。两个压缩包分别为 `agent-evaluation-ubuntu-22.04` 和 `agent-evaluation-windows-latest`，解压后得到同名的 `.json` 文件。macOS、Android 和 iOS 构建未运行这组测试。

报告会在评测阈值断言前写入运行器临时目录。即使阈值断言失败，仍会尝试上传已有报告。编译失败或测试提前中断时可能没有文件，此时保留原始测试错误。测试通过却缺少报告会使上传步骤失败。任务被取消或跳过测试时不上传报告。

## 固定语料与回归标准

评测用《雾港》80 章模拟重写第 60 章，20 个问题包括同音人名、不同归属的相似物件、跨几十章的伏笔和中英文关键词。后文刻意放入关键词高度匹配的片段。题目、标准答案及来源位于 `src-tauri/src/commands/agent_evaluation.rs` 的 `QUESTIONS`。

- `offline.unrestricted_control` 先对同一套问题执行全书检索，让当前章和后文也进入索引。对照组至少应有一道题能召回目标章或后文，以证明语料能检测到章节边界丢失。随后写作检索复用同一项目，检查已有索引能否正确限制章节范围。对照组只用于验证语料，不能据此估算模型实际写出剧透的概率。
- `offline.retrieval.top5` 统计前五条结果中同时命中正确卷、文件、起止行和原句的查询数，至少应命中 19/20。
- `offline.retrieval.leakage` 统计前五条结果中出现第 60 章及以后原文的查询数，必须是 0/20。检查直接使用语料的文件序号作为答案，独立于检索的章节判断。
- `offline.scenarios` 的各项检查都应为真。覆盖首章、无证据、角色知情范围、提前剧透、同字节长度改稿、旧记忆失效、角色位置和物品、死亡角色行动、伏笔回退、必写点缺失与超长前文裁剪。质检项目使用预先构造的正反例。
- `offline.scenarios.tools` 在真实的检索工具入口检查首次命中、备用查询命中、备用查询遵守章节边界、两次搜索无结果和读取失败。主查询缺失时，只执行一次有效的备用查询。两个查询去除首尾空白后相同时，仅执行一次。两个查询均缺失时不执行检索。无结果、两个查询均缺失及读取失败都不应标记为已有证据。
- `offline.scenarios.dispatch` 通过写作工具调度接口检查按行读取原文、章节列表、首章和越界读取限制、未知工具、摘要和大纲范围。即使工具调用传入更靠后的章节编号，也要继续遵守本次写作范围。`rewrite.disclosure_tool` 检查已知情和未知情角色获得不同的查询结果。离线评测未调用模型，无法测量模型是否主动选对工具。
- `offline.scenarios.cross_volume` 另建一个三卷样本，卷内均有同名、同文件名的章节，目录字典序与大纲顺序不同。重写中间卷首章时，原文检索与开头衔接应只引用上一卷。缺少卷名的歧义来源应保留为未知。
- `offline.scenarios.rewrite` 用已确认的变化记录检查知情角色能否查到事实、来源章、逐字引句与行号。原文改写后，旧事实应从角色知识、活跃伏笔和写作上下文消失。
- `offline.elapsed_ms` 是整套离线操作耗时。磁盘速度、编译配置和并发测试都会影响它。可在同一平台、同一配置下多次运行比较。

## 汇总真实生成的验收记录

按模型和版本分别保存一份 JSON 数组，生成时记录从提交到正文结束的耗时、各轮实际 Token 用量以及工具执行结果。审阅者对照大纲与截至目标章前的事实，标记每个必写点是否完成，以及是否有严重设定冲突。每份样本使用唯一 `id`，重试生成的稿件单独编号。下面的数字仅演示输入格式。

```json
[
  {
    "id": "fog-port-060-attempt-1",
    "serious_conflict": false,
    "required_beats": [true, true, false],
    "tool_results": [false, true, true],
    "elapsed_ms": 15340,
    "total_tokens": 8020
  }
]
```

将 `NOVEL_EVAL_RUNS` 设为该文件的绝对路径后运行同一命令。报告的 `reviewed_generation` 计算严重冲突稿件占比、逐项必写点覆盖率、逐次工具调用成功率、总耗时和总 Token 数。工具重试分别计数。没有必写点或工具调用时填空数组，分母为零的比率返回 `null`。任一稿件缺少实际用量时省略该稿的 `total_tokens`，汇总用量即为 `null`。未提供验收文件时整个 `reviewed_generation` 为 `null`。评测不会向模型发送这些记录。

生成完成时，`agent-run-event` 的 `done` 事件在 `payload.metrics` 提供 `elapsed_ms`、`total_tokens`、`tool_names`、`tool_results` 和 `search_status`。结果与工具名按顺序对应。强制调用被拒绝也记作一次失败，工具内部换词补查计入同一次调用，后端自动执行的检索也会记录。耗时包含准备资料和重试等待，Token 只汇总成功请求中服务商实际返回的用量。写作日志展示本轮汇总，应用不会自动保存评审稿件或代替审阅者填写主观指标。

## 写作资料和工具

1. 从编辑器提交卷目录、章节 ID、文件名和卷内序号。写作前再次核对预览哈希，若原文有变化，刷新后请作者确认。后端仅采纳字数、场景目标、情绪、必写点、禁写项和章末钩子，重新读取原文与状态。当前章契约和全书方向属于创作计划。手动维护的无章节来源设定没有可靠时间戳，作者应标注首次出现章节。
2. `StoryScope` 优先按大纲顺序确定前文，旧书按卷章编号回退。同卷无法确定先后的章节会被排除。正文检索先过滤再计算 BM25，同一词出现在未来章节不会影响当前评分。人物和关键事件完整匹配会给候选片段加分。工具返回卷、文件、行号、原文、来源哈希和命中渠道，可用 `read_chapter(volume, filename, line_start)` 从对应行回读。
3. 生成后确认状态变化时核对逐字引文与知情人。只有明确披露记录和本人已知秘密能进入角色认知查询。重写会隔离原文哈希不匹配的记录，请在新稿保存后重新确认。已回收、已废弃的伏笔与可推进伏笔分开提供。
4. 可选的项目文件 `config/search_vectors.json` 是本地同维词向量表，例如 `{"鲛珠":[1,0],"海泪":[1,0],"雪夜":[0,1]}`。文件上限 8 MiB，每词 1 至 32 个字符，维数 1 至 2048。取最长词匹配的平均向量，按余弦相似度补充候选。缺少文件时使用词法检索。当前不下载模型，不向外部向量服务发送正文。

检索缓存位于进程内，手机最多保留一本书，桌面最多两本。每次仍读取允许范围内的正文核对内容哈希，只对变动章节重新分词和建索引。词向量表发生变化后重建投影。离线用例验证同长度改稿和删除，真机内存、长篇磁盘读取和真实模型成绩需分别测量。

## 第三阶段接口

桌面端与手机端沿用同一组 Tauri 命令和 `AgentManager` 的生成 ID、取消信号、顺序事件。后续可将 `agent.rs` 的 `AgentToolState` 和轮次选择替换为新的规划器，继续复用以下约束。

- `agent_context::WritingContext::load` 固定一次生成的章节范围、知识投影、摘要和大纲。`pack` 组装模型输入，预览端兼容的 `legacy` 副本不进入模型。
- `writing_tools::StoryRetriever::retrieve` 统一显式查询和后端补查。返回 `SearchOutcome`，只有 `found` 表示有候选原文。缺少证据时应明确保留未知。新增检索器必须先应用相同的范围约束。
- `WritingTools::dispatch` 返回 `ToolReply`。规划器先用本轮工具名单和 JSON 对象校验参数，再执行受限读取。新工具要同步更新工具定义、允许列表和越章拒读测试。通用聊天的全书工具不参与写作。
- 新规划器应同时通过本文件中的离线评测和 `node scripts/check-writing-prompt.mjs`。比较真实模型时固定书稿、章节、采样参数和模型版本，保留每次独立生成的人工复核记录。
