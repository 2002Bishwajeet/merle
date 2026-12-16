#!/usr/bin/env node
// Reads .harness/config.toml from the target repo, merged over Ergane's defaults. Shared by every bin/ script
// (through `config.mjs shell`) and by /implement, which passes `config.mjs dump` to the workflow as args.
//   config.mjs get <key.path> [--json]   one value: scalars as text, arrays one per line, tables as JSON
//   config.mjs dump                      the whole merged config as JSON
//   config.mjs shell                     bash assignments (C_<path>=…) for `eval`
//   config.mjs path                      the config file in use (empty when there is none)
//   config.mjs check                     exits 1 with a message when the config is unusable
// Locks go under $ERGANE_LOCK_DIR (default /tmp). The repo is $ERGANE_ROOT, else the git toplevel of the current directory (falling back to the main checkout
// when a worktree has no config of its own).
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

export const DEFAULTS = {
    repo: '',
    default_branch: 'main',
    lanes: 5,
    fix_rounds: 5,
    fails_in_a_row: 3,
    max_issues: 20,
    branch_prefix: 'agent/',
    worktree_dir: '.claude/worktrees',
    run: { max_attempts: 3 },
    labels: {
        ready: 'agent-ready',
        needs_fix: 'needs-fix',
        blocked: 'blocked',
        hold: 'hold',
        ci_failed: 'ci-failed',
        harness_pr: 'agent-harness',
        owner: 'owner',
        needs_design: 'needs-design',
    },
    gate: {
        command: '',
        ci_workflow: 'ci.yml',
        ci_jobs: ['gate'],
        ci_wait_minutes: 9,
        autofix: [],
        autofix_message: 'style: autofix',
        failure_pattern: '^(FAIL|PASS|SKIP) |^error(\\[|:)|panicked at|^FAILED|AssertionError|^not ok ',
        local_hint: '',
        fast: '',
    },
    checks: {},
    resources: {},
    diff_guard: {
        files: [],
        forbidden: '',
        test_files: '(^|/)(tests?|__tests__|spec)/|_test\\.[a-z]+$|\\.(test|spec)\\.[a-z]+$',
        test_fn: '',
        protected: [],
    },
    redgreen: { command: '', name: 'fn\\s+([A-Za-z_]\\w*)|def\\s+(test\\w*)|\\b(?:it|test)\\(\\s*[\'"`]([^\'"`]+)' },
    throttle: { command: '', lock: '', heavy: 'builds and full test runs', wrap: false, timeout_minutes: 30, tail_lines: 60 },
    cleanup: {
        idle_minutes: 120,
        cache_dir: '',
        cache_max_gb: 30,
        min_free_gb: 40,
        worktree_cache_dir: '',
        prune: [],
        prune_days: 14,
        evidence: ['evidence', '.harness/gate'],
        evidence_days: 7,
    },
    sync: { lockfiles: [] },
    liveness: { enabled: true, factor: 1.5, floor_minutes: 30 },
    smoke: { enabled: true, command: '' },
    flaky: { rerun: '', test_pattern: '' },
    postmerge: { command: '', sample: 2 },
    merge: { method: 'squash', auto: true, max_ci_rounds: 2, delete_branch: true, owner_checks: ['cla'] },
    commit: { attribution: 'none', style: 'Conventional commits that reference the issue (`feat: … (#12)`)', name: '', email: '' },
    agent: {
        models: { S: 'sonnet', M: 'opus', L: 'opus', small: 'sonnet', oracle: 'opus' },
        effort: { S: 'medium', M: 'high', L: 'xhigh' },
        docs: '',
        stop_doc: '',
        licensing_doc: '',
        prior_art: '',
        skills: [],
        area_skills: {},
        ui_areas: '',
        ui_notes: '',
        review_focus: '',
        default_area: '',
        skip_stages: {},
    },
    skills: { simplify: [], review: [] },
    report: { journal: '', journal_tag: '', owner_issue: 0, notify: '', runs_dir: '.harness/runs', fallback_dir: 'docs/reports' },
    hooks: { post_run: '', format: {}, stop_max_blocks: 3 },
    repo_map: { max_tokens: 4000 },
    enforce: { min_prs: 3 },
    evals: { reviewer_min_precision: 0.8, reviewer_cases: '.harness/reviewer-eval' },
    runner: { session: '', log_dir: '.harness/logs', path: [], min_mem_gb: 2, max_restarts: 6 },
    explain: {
        backends: ['mflux', 'gemini', 'none'],
        label_language: 'en',
        timeout_seconds: 300,
        gemini_model: 'gemini-nano-banana-3',
        mflux: { host: '', command: 'mflux-generate', model: 'schnell', quantize: 4, steps: 4 },
    },
};

// ---- TOML subset: tables, dotted keys, strings (basic, literal, multi-line), numbers, booleans, arrays,
// inline tables, comments. No dates and no arrays of tables.

export function parseToml(text) {
    const root = {};
    let table = root;
    let i = 0;
    const line = () => text.slice(0, i).split('\n').length;
    const fail = (msg) => { throw new Error(`config.toml line ${line()}: ${msg}`); };
    const ws = () => { while (i < text.length && (text[i] === ' ' || text[i] === '\t')) i++; };
    const comment = () => { if (text[i] === '#') while (i < text.length && text[i] !== '\n') i++; };
    // Whitespace, newlines and comments, as allowed inside arrays.
    const gap = () => { for (;;) { ws(); comment(); if (text[i] === '\n' || text[i] === '\r') i++; else return; } };
    const endOfLine = () => {
        ws(); comment();
        if (text[i] === '\r') i++;
        if (i < text.length && text[i] !== '\n') fail(`unexpected "${text[i]}"`);
        i++;
    };

    function key() {
        ws();
        if (text[i] === '"' || text[i] === "'") return string();
        const m = /^[A-Za-z0-9_-]+/.exec(text.slice(i));
        if (!m) fail('expected a key');
        i += m[0].length;
        return m[0];
    }
    function keyPath() {
        const parts = [key()];
        for (ws(); text[i] === '.'; ws()) { i++; parts.push(key()); }
        return parts;
    }
    function descend(obj, parts) {
        for (const p of parts) {
            if (obj[p] === undefined) obj[p] = {};
            else if (typeof obj[p] !== 'object' || Array.isArray(obj[p])) fail(`"${p}" is not a table`);
            obj = obj[p];
        }
        return obj;
    }
    function string() {
        const q = text[i];
        const triple = text.startsWith(q.repeat(3), i);
        i += triple ? 3 : 1;
        if (triple && text[i] === '\n') i++;
        else if (triple && text.startsWith('\r\n', i)) i += 2;
        let out = '';
        for (;;) {
            if (i >= text.length) fail('unterminated string');
            if (triple ? text.startsWith(q.repeat(3), i) : text[i] === q) { i += triple ? 3 : 1; return out; }
            const c = text[i];
            if (!triple && c === '\n') fail('newline in string');
            if (q === '"' && c === '\\') {
                const e = text[i + 1];
                const simple = { n: '\n', t: '\t', r: '\r', '"': '"', '\\': '\\', b: '\b', f: '\f' };
                if (e in simple) { out += simple[e]; i += 2; continue; }
                if (e === 'u' || e === 'U') {
                    const n = e === 'u' ? 4 : 8;
                    out += String.fromCodePoint(parseInt(text.slice(i + 2, i + 2 + n), 16));
                    i += 2 + n;
                    continue;
                }
                if (triple && (e === '\n' || e === '\r')) { i++; while (/\s/.test(text[i])) i++; continue; }
                fail(`bad escape \\${e}`);
            }
            out += c;
            i++;
        }
    }
    function value() {
        ws();
        const c = text[i];
        if (c === '"' || c === "'") return string();
        if (c === '[') {
            i++;
            const arr = [];
            for (gap(); text[i] !== ']'; gap()) {
                arr.push(value());
                gap();
                if (text[i] === ',') i++;
                else if (text[i] !== ']') fail('expected , or ] in array');
            }
            i++;
            return arr;
        }
        if (c === '{') {
            i++;
            const obj = {};
            for (ws(); text[i] !== '}';) {
                const parts = keyPath();
                ws();
                if (text[i] !== '=') fail('expected =');
                i++;
                const last = parts.pop();
                descend(obj, parts)[last] = value();
                ws();
                if (text[i] === ',') { i++; ws(); } else if (text[i] !== '}') fail('expected , or } in inline table');
            }
            i++;
            return obj;
        }
        const m = /^[^\s,\]}#]+/.exec(text.slice(i));
        if (!m) fail('expected a value');
        i += m[0].length;
        const raw = m[0];
        if (raw === 'true') return true;
        if (raw === 'false') return false;
        const num = raw.replace(/_/g, '');
        if (/^[+-]?(\d+(\.\d+)?([eE][+-]?\d+)?|0x[0-9a-fA-F]+)$/.test(num)) return Number(num);
        fail(`unsupported value "${raw}" (quote strings)`);
    }

    while (i < text.length) {
        gap();
        if (i >= text.length) break;
        if (text[i] === '[') {
            if (text[i + 1] === '[') fail('arrays of tables are not supported');
            i++;
            const parts = keyPath();
            ws();
            if (text[i] !== ']') fail('expected ]');
            i++;
            table = descend(root, parts);
            endOfLine();
            continue;
        }
        const parts = keyPath();
        ws();
        if (text[i] !== '=') fail('expected =');
        i++;
        const last = parts.pop();
        const target = descend(table, parts);
        if (last in target) fail(`duplicate key "${last}"`);
        target[last] = value();
        endOfLine();
    }
    return root;
}

/** Deep merge: tables merge key by key, everything else (arrays included) replaces the default. */
export function merge(base, over) {
    const out = { ...base };
    for (const [k, v] of Object.entries(over ?? {})) {
        const b = base?.[k];
        out[k] = v && typeof v === 'object' && !Array.isArray(v) && b && typeof b === 'object' && !Array.isArray(b) ? merge(b, v) : v;
    }
    return out;
}

const expandHome = (v) => {
    if (typeof v === 'string') return v.startsWith('~/') ? join(homedir(), v.slice(2)) : v;
    if (Array.isArray(v)) return v.map(expandHome);
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, expandHome(x)]));
    return v;
};

/** owner/name from a GitHub remote URL, or ''. */
export function slugFromRemote(url) {
    return /github\.com[:/]([^/\s]+\/[^/\s]+?)(\.git)?\/?$/.exec(url ?? '')?.[1] ?? '';
}

const git = (cwd, ...args) => {
    try { return execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim(); } catch { return ''; }
};

/** Where machine-wide locks live: $ERGANE_LOCK_DIR, else /tmp. Tests point it at their own temp dir. */
export const lockDir = () => process.env.ERGANE_LOCK_DIR || '/tmp';

export function findConfig(cwd = process.cwd()) {
    const roots = process.env.ERGANE_ROOT
        ? [process.env.ERGANE_ROOT]
        : [git(cwd, 'rev-parse', '--show-toplevel'), git(cwd, 'worktree', 'list', '--porcelain').split('\n')[0]?.replace(/^worktree /, '')];
    const root = roots.find(Boolean) ?? cwd;
    const file = roots.filter(Boolean).map((r) => join(r, '.harness', 'config.toml')).find((f) => existsSync(f)) ?? '';
    return { root, file };
}

export function loadConfig(cwd = process.cwd()) {
    const { root, file } = findConfig(cwd);
    const cfg = expandHome(merge(DEFAULTS, file ? parseToml(readFileSync(file, 'utf8')) : {}));
    if (!cfg.repo) cfg.repo = slugFromRemote(git(root, 'remote', 'get-url', 'origin'));
    if (!cfg.throttle.lock) cfg.throttle.lock = join(lockDir(), 'ergane-heavy.lock');
    if (!cfg.runner.session) cfg.runner.session = `ergane-${cfg.repo.split('/').pop() || 'run'}`;
    return { root, file, config: cfg };
}

export function checkConfig(cfg) {
    const problems = [];
    if (!/^[^/\s]+\/[^/\s]+$/.test(cfg.repo)) problems.push('repo must be "owner/name" (or the origin remote must point at GitHub)');
    for (const k of ['lanes', 'fix_rounds', 'fails_in_a_row', 'max_issues']) {
        if (!Number.isInteger(cfg[k]) || cfg[k] < 1) problems.push(`${k} must be a positive integer`);
    }
    if (!Number.isInteger(cfg.run.max_attempts) || cfg.run.max_attempts < 1) problems.push('run.max_attempts must be a positive integer');
    const skippable = (stages) => Array.isArray(stages) && stages.every((x) => ['brief', 'simplify', 'review'].includes(x));
    const skip = cfg.agent.skip_stages ?? {};
    if (Array.isArray(skip)) {
        if (!skippable(skip)) problems.push('agent.skip_stages must list stages from: brief, simplify, review');
    } else if (typeof skip !== 'object') {
        problems.push('agent.skip_stages must be a list of stages (every size) or a table of lists by Size');
    } else {
        for (const [size, stages] of Object.entries(skip)) if (!skippable(stages)) problems.push(`agent.skip_stages.${size} must list stages from: brief, simplify, review`);
    }
    if (!['squash', 'merge', 'rebase'].includes(cfg.merge.method)) problems.push('merge.method must be squash, merge or rebase');
    if (typeof cfg.evals.reviewer_min_precision !== 'number' || cfg.evals.reviewer_min_precision < 0 || cfg.evals.reviewer_min_precision > 1) problems.push('evals.reviewer_min_precision must be a number from 0 to 1');
    if (!Number.isInteger(cfg.enforce.min_prs) || cfg.enforce.min_prs < 2) problems.push('enforce.min_prs must be an integer of at least 2');
    if (!Number.isInteger(cfg.repo_map.max_tokens) || cfg.repo_map.max_tokens < 1) problems.push('repo_map.max_tokens must be a positive integer');
    if (!Number.isInteger(cfg.hooks.stop_max_blocks) || cfg.hooks.stop_max_blocks < 0) problems.push('hooks.stop_max_blocks must be a non-negative integer');
    for (const b of cfg.explain.backends) if (!['mflux', 'gemini', 'none'].includes(b)) problems.push(`explain.backends: unknown backend "${b}" (mflux, gemini or none)`);
    if (!Number.isInteger(cfg.explain.timeout_seconds) || cfg.explain.timeout_seconds < 1) problems.push('explain.timeout_seconds must be a positive integer');
    for (const [glob, cmd] of Object.entries(cfg.hooks.format)) if (typeof cmd !== 'string') problems.push(`hooks.format."${glob}" must be a command string`);
    for (const [name, cmd] of Object.entries(cfg.checks)) if (typeof cmd !== 'string') problems.push(`checks.${name} must be a command string`);
    for (const [k, v] of [['gate.failure_pattern', cfg.gate.failure_pattern], ['diff_guard.forbidden', cfg.diff_guard.forbidden], ['diff_guard.test_files', cfg.diff_guard.test_files], ['diff_guard.test_fn', cfg.diff_guard.test_fn], ['agent.ui_areas', cfg.agent.ui_areas], ['redgreen.name', cfg.redgreen.name]]) {
        try { new RegExp(v); } catch { problems.push(`${k} is not a valid regular expression`); }
    }
    return problems;
}

/** Keys that are still accepted but no longer do anything. */
export function deprecations(cfg) {
    return 'should_fix_rounds' in cfg ? ['should_fix_rounds is ignored: only review blockers get fix rounds, and should-fix notes go to the follow-up issue'] : [];
}

export function get(cfg, path) {
    return path.split('.').reduce((o, k) => (o == null ? undefined : o[k]), cfg);
}

const shq = (s) => `'${String(s).replace(/'/g, `'\\''`)}'`;
const scalar = (v) => (v && typeof v === 'object' ? JSON.stringify(v) : String(v));

/** Bash assignments: C_<path> for every value (arrays become bash arrays) and, for every table,
 *  C_<path>__keys / C_<path>__values arrays so scripts can iterate maps such as [checks]. */
export function toShell(cfg, prefix = 'C') {
    const out = [];
    const walk = (obj, name) => {
        const keys = Object.keys(obj);
        out.push(`${name}__keys=(${keys.map(shq).join(' ')})`);
        out.push(`${name}__values=(${keys.map((k) => shq(scalar(obj[k]))).join(' ')})`);
        for (const k of keys) {
            const v = obj[k];
            const n = `${name}_${k.replace(/[^A-Za-z0-9_]/g, '_')}`;
            if (Array.isArray(v)) out.push(`${n}=(${v.map((x) => shq(scalar(x))).join(' ')})`);
            else if (v && typeof v === 'object') walk(v, n);
            else out.push(`${n}=${shq(v)}`);
        }
    };
    walk(cfg, prefix);
    return out.join('\n');
}

function main(argv) {
    const [cmd, key] = argv;
    let loaded;
    try { loaded = loadConfig(); } catch (e) { console.error(`ergane: ${e.message}`); process.exit(2); }
    const { config, file, root } = loaded;
    switch (cmd) {
        case 'get': {
            const v = get(config, key ?? '');
            if (argv.includes('--json')) console.log(JSON.stringify(v ?? null));
            else if (Array.isArray(v)) v.forEach((x) => console.log(scalar(x)));
            else if (v !== undefined && v !== '') console.log(scalar(v));
            return;
        }
        case 'dump': return console.log(JSON.stringify(config, null, 2));
        case 'shell': return console.log(`${toShell(config)}\nERGANE_REPO_ROOT=${shq(root)}`);
        case 'path': return file && console.log(file);
        case 'check': {
            const problems = checkConfig(config);
            if (!file) problems.unshift(`no .harness/config.toml under ${root}; run /harness-init`);
            deprecations(config).forEach((d) => console.error(`config: note: ${d}`));
            problems.forEach((p) => console.error(`config: ${p}`));
            if (problems.length) process.exit(1);
            return console.log(`config: ${file} ok`);
        }
        default:
            console.error('usage: config.mjs get <key.path> [--json] | dump | shell | path | check');
            process.exit(2);
    }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
