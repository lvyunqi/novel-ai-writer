// Explicit, paid integration test. Keep model configuration out of Cargo and
// build scripts. Only the exact ignored test is allowed to receive it.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const usage = 'npm run test:agent:live -- [signal|pledge|chart|all|arc20] [--no-strict]';
const root = fileURLToPath(new URL('../', import.meta.url));
const testName = 'commands::agent_evaluation::live::live_story_agent';

function run(args) {
    if (args.length === 1 && args[0] === '--help') {
        console.log(usage);
        console.log('使用 LLM_API_URL、LLM_API_KEY 和 LLM_MODEL 请求真实模型，可能产生费用。');
        return 0;
    }
    const strict = args.at(-1) !== '--no-strict';
    if (!strict) args.pop();
    const [suite = 'signal'] = args;
    if (args.length > 1 || !['signal', 'pledge', 'chart', 'all', 'arc20'].includes(suite)) {
        console.error(usage);
        return 2;
    }

    const keys = ['LLM_API_URL', 'LLM_API_KEY', 'LLM_MODEL'];
    const missing = keys.filter(key => !process.env[key]?.trim());
    if (missing.length) {
        console.error('缺少环境变量 ' + missing.join(', '));
        return 2;
    }
    const buildEnv = Object.fromEntries(Object.entries(process.env)
        .filter(([key]) => !keys.includes(key.toUpperCase())));
    const build = spawnSync('cargo', [
        'test', '--manifest-path', 'src-tauri/Cargo.toml', '--locked', '--lib',
        '--no-run', '--message-format=json-render-diagnostics',
    ], {
        cwd: root, env: buildEnv, encoding: 'utf8', windowsHide: true,
        stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 64 * 1024 * 1024,
    });
    if (build.status !== 0) {
        console.error('测试编译失败，请检查 Rust 和 Tauri 开发环境。');
        return 1;
    }
    let binary;
    for (const line of build.stdout.split(/\r?\n/)) {
        if (!line.startsWith('{')) continue;
        const msg = JSON.parse(line);
        if (msg.reason === 'compiler-artifact' && msg.profile?.test &&
            msg.target?.name === 'tauri_app_lib' && msg.executable) {
            binary = msg.executable;
        }
    }
    if (!binary) {
        console.error('没有找到写作内核的测试程序。');
        return 1;
    }

    const temp = mkdtempSync(join(tmpdir(), 'novel-live-'));
    try {
        const report = join(temp, 'metrics.json');
        console.log('正在请求真实模型，测试组 ' + suite);
        const selectedTest = suite === 'arc20'
            ? 'commands::longitudinal_evaluation::live_twenty_chapter_continuity' : testName;
        const result = spawnSync(binary, ['--ignored', '--exact', selectedTest], {
            cwd: root, windowsHide: true, stdio: 'ignore',
            env: {
                ...process.env, NOVEL_LIVE_SUITE: suite,
                NOVEL_LIVE_STRICT: strict ? '1' : '0', NOVEL_LIVE_REPORT: report,
            },
        });
        const metrics = JSON.parse(readFileSync(report, 'utf8'));
        if (suite === 'arc20' ? !metrics.chapters?.length : !metrics.cases?.length) return 1;
        console.log(JSON.stringify(metrics, null, 2));
        if (process.env.NOVEL_LIVE_REPORT) {
            copyFileSync(report, resolve(root, process.env.NOVEL_LIVE_REPORT));
        }
        if (result.status !== 0) console.error('真实生成或严格评分未通过。');
        return result.status === 0 ? 0 : 1;
    } finally {
        rmSync(temp, { recursive: true, force: true });
    }
}

try {
    process.exitCode = run(process.argv.slice(2));
} catch {
    console.error('无法完成测试或读取结果，请核对接口地址、环境配置及报告路径。');
    process.exitCode = 1;
}
