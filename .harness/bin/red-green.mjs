#!/usr/bin/env node
// Red/green check, run by diff-guard.sh when redgreen.command is set: every test the branch adds or changes
// (found with diff_guard.test_fn on the diff, named with redgreen.name) must pass on HEAD and fail on the base
// commit. The base runs in a temporary worktree with the branch's versions of the test files that hold those
// tests (diff_guard.test_files), so a test that only exists on the branch is judged against the old code.
// `{tests}` in the command is the names, regex-escaped and joined with `|`. Never runs on the default branch.
// A test-only change (every changed line in diff_guard.files is in a test file or a Rust test module) is skipped:
// tests for existing, correct code can't fail on the base.
//   red-green.mjs [<base>]      exits 1 when a test isn't red on base or green on HEAD
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DEFAULTS, loadConfig } from './config.mjs';
import { addedLines } from './seed-cases.mjs';

export const DEFAULT_NAME = DEFAULTS.redgreen.name;
const LOOKAHEAD = 5;

/** Each test in a file: its name and 1-based line range, from its test_fn line to the next one. */
export function testRanges(text, testFn, nameRe) {
    const lines = text.split('\n');
    const isTest = new RegExp(testFn);
    const name = new RegExp(nameRe);
    const starts = lines.flatMap((l, i) => (isTest.test(l) ? [i] : []));
    return starts.flatMap((s, k) => {
        const end = k + 1 < starts.length ? starts[k + 1] : lines.length;
        for (let i = s; i < Math.min(s + LOOKAHEAD, end); i++) {
            const m = name.exec(lines[i]);
            if (m) return [{ name: m.slice(1).find(Boolean), start: s + 1, end }];
        }
        return [];
    });
}

/** file → new-side line numbers the diff adds or changes, from `git diff -U0`. Deleted files are left out. */
export function changedLines(diff) {
    const out = new Map();
    let file = null;
    for (const l of diff.split('\n')) {
        if (l.startsWith('+++ ')) file = l === '+++ /dev/null' ? null : l.slice(6);
        const m = /^@@ -\S+ \+(\d+)(?:,(\d+))? @@/.exec(l);
        if (m && file) {
            const [start, n] = [Number(m[1]), m[2] === undefined ? 1 : Number(m[2])];
            if (!n) continue;
            if (!out.has(file)) out.set(file, new Set());
            for (let i = start; i < start + n; i++) out.get(file).add(i);
        }
    }
    return out;
}

export function changedTests(lines, read, testFn, nameRe) {
    return [...lines].flatMap(([file, set]) =>
        testRanges(read(file), testFn, nameRe).filter((t) => [...set].some((n) => n >= t.start && n <= t.end)).map((t) => ({ file, name: t.name })));
}

/** True when every line added in `diff` and in `reversed` (the same diff with -R, so its added lines are the removed ones) is test code. */
export function testOnly(diff, reversed, testFiles) {
    const re = new RegExp(testFiles);
    return [diff, reversed].every((d) => addedLines(d.split('\n')).every((l) => l.inTest || re.test(l.file)));
}

const escape = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/'/g, '.');
export const renderCommand = (cmd, names) => cmd.replaceAll('{tests}', names.map(escape).join('|'));

function main(argv) {
    const { config: C, root } = loadConfig();
    const git = (...a) => execFileSync('git', ['-C', root, ...a], { encoding: 'utf8', maxBuffer: 64 << 20 }).trim();
    const sh = (cmd, cwd) => spawnSync('bash', ['-c', cmd], { cwd, encoding: 'utf8', maxBuffer: 64 << 20 });
    const branch = process.env.GITHUB_HEAD_REF || git('branch', '--show-current');
    if (!C.redgreen.command || branch === C.default_branch) return;
    if (!C.diff_guard.test_fn) return console.log('red-green: diff_guard.test_fn is empty, skipped');
    const base = argv[0] || git('merge-base', 'HEAD', `origin/${C.default_branch}`);
    const files = C.diff_guard.files.length ? C.diff_guard.files : ['.'];
    const tests = changedTests(changedLines(git('diff', '-U0', `${base}...HEAD`, '--', ...files)), (f) => git('show', `HEAD:${f}`), C.diff_guard.test_fn, C.redgreen.name);
    if (!tests.length) return console.log('red-green: no new or changed tests');
    const range = [`${base}...HEAD`, '--', ...files];
    if (testOnly(git('diff', ...range), git('diff', '-R', ...range), C.diff_guard.test_files)) {
        return console.log('red-green: test-only change, new tests are not required to fail on the base (skipped)');
    }
    const names = [...new Set(tests.map((t) => t.name))];
    const tail = (r) => `${r.stdout}${r.stderr}`.trim().split('\n').slice(-15).join('\n');

    const head = sh(renderCommand(C.redgreen.command, names), root);
    if (head.status !== 0) {
        console.log(`red-green: the new or changed tests fail on the branch (${names.join(', ')}):\n${tail(head)}`);
        process.exitCode = 1;
        return;
    }
    const dir = mkdtempSync(join(tmpdir(), 'ergane-red-green-'));
    const wt = join(dir, 'base');
    git('worktree', 'add', '-q', '--detach', wt, base);
    try {
        const testFiles = [...new Set(tests.map((t) => t.file))].filter((f) => new RegExp(C.diff_guard.test_files).test(f));
        if (testFiles.length) execFileSync('git', ['-C', wt, 'checkout', git('rev-parse', 'HEAD'), '--', ...testFiles]);
        const green = names.filter((n) => sh(renderCommand(C.redgreen.command, [n]), wt).status === 0);
        for (const n of names.filter((x) => !green.includes(x))) console.log(`red-green: ${n} fails on base, passes on head`);
        if (green.length) {
            console.log(`red-green: ${green.map((n) => `${n} passes on the base commit`).join('; ')}. A new or changed test must fail without the change: make it test what the change does.`);
            process.exitCode = 1;
        }
    } finally {
        git('worktree', 'remove', '--force', wt);
        rmSync(dir, { recursive: true, force: true });
    }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
