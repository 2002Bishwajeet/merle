#!/usr/bin/env node
// Seeded-defect reviewer eval cases. A merged harness PR's diff with one known defect injected into an added line
// is a case whose expected verdict is "changes", with the defect's location as the expected blocker. The untouched
// diff is the "approve" control, held as unverified (merged is not defect-free) until a person confirms it.
//   seed-cases.mjs --from <n merged PRs> [--per-pr 2] [--seed 1] [--out <dir>]   default out: evals.reviewer_cases
// An operator is { name, ext: '.rs' | ['.rs', …], tests?: true, apply(line, file) }: apply returns the mutated line,
// '' to delete the line, or null when it doesn't apply. `tests: true` operators run on test files, the rest on
// source files only. evals.seed_operators names a module whose default export adds operators (one or a list).
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { extname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { loadConfig } from './config.mjs';

const CODE = ['.rs', '.js', '.mjs', '.cjs', '.ts', '.tsx', '.jsx', '.py', '.go', '.java', '.kt', '.swift', '.c', '.h', '.cc', '.cpp', '.rb'];

/** The first match of re outside string literals, or null. */
function outsideStrings(line, re) {
    for (const m of line.matchAll(new RegExp(re.source, re.flags.includes('g') ? re.flags : `${re.flags}g`))) {
        const before = line.slice(0, m.index);
        if (['"', "'", '`'].every((q) => before.split(q).length % 2 === 1)) return m;
    }
    return null;
}
const replaceAt = (line, m, text) => line.slice(0, m.index) + text + line.slice(m.index + m[0].length);

const FLIP = { '<': '<=', '<=': '<', '>': '>=', '>=': '>', '==': '!=', '!=': '==', '===': '!==', '!==': '===' };
export function flipComparison(line) {
    const m = outsideStrings(line, / (===|!==|<=|>=|==|!=|<|>) /);
    return m ? replaceAt(line, m, ` ${FLIP[m[1]]} `) : null;
}

export function offByOne(line) {
    const inclusive = outsideStrings(line, /\.\.=/);
    if (inclusive) return replaceAt(line, inclusive, '..');
    const range = outsideStrings(line, /(?<=[\w)\]])\.\.(?=[\w(])/);
    if (range) return replaceAt(line, range, '..=');
    const n = outsideStrings(line, /(?<![\w.$])\d+(?![\w.])/);
    return n ? replaceAt(line, n, String(Number(n[0]) + 1)) : null;
}

export function dropErrorPath(line, file = '') {
    if (extname(file) === '.rs') {
        const q = outsideStrings(line, /[\w)\]]\?(?=[\s;).,]|$)/);
        if (q) return `${line.slice(0, q.index + 1)}.unwrap()${line.slice(q.index + 2)}`;
    }
    const early = /^\s*if\b.*\b(return|throw|continue|break)\b/.test(line) || /^\s*(return\s+Err\b|bail!|throw\b)/.test(line);
    return early && balanced(line) ? '' : null;
}

export function swapLogic(line) {
    const m = outsideStrings(line, /(?<![(,=|]|\bmove) (&&|\|\|) /);
    return m ? replaceAt(line, m, ` ${m[1] === '&&' ? '||' : '&&'} `) : null;
}

const balanced = (line) => line.split('(').length === line.split(')').length && line.split('{').length === line.split('}').length;
export function dropAssertion(line) {
    return /^\s*(assert(_\w+)?!?\s*[(.]|assert\s|expect\s*\()/.test(line) && balanced(line) ? '' : null;
}

export const OPERATORS = [
    { name: 'flip-comparison', ext: CODE, apply: flipComparison },
    { name: 'off-by-one', ext: CODE, apply: offByOne },
    { name: 'drop-error-path', ext: CODE, apply: dropErrorPath },
    { name: 'swap-logic', ext: CODE, apply: swapLogic },
    { name: 'drop-assertion', ext: CODE, tests: true, apply: dropAssertion },
];

export const isTestFile = (f) => /(^|\/)(tests?|__tests__|spec)\//.test(f) || /[._-](test|spec)s?\.[^/]+$/.test(f) || /(^|\/)test_[^/]+$/.test(f);
const isComment = (l) => !l.trim() || /^\s*(\/\/|#|\/\*|\*|--|""")/.test(l);

// A Rust test module inside a source file: its hunk header names it, or a line above the site in the hunk opens it.
const TEST_MODULE = /\bmod tests\b|#\[cfg\(test\)\]/;

/** The added lines of a diff: { index (into lines), file, line (new side), hunk (index of its @@ line), inTest }. */
export function addedLines(lines) {
    const out = [];
    let file = null, hunk = -1, at = 0, inTest = false;
    lines.forEach((l, i) => {
        const f = /^\+\+\+ (?:b\/)?(.+)$/.exec(l);
        if (f) { file = f[1] === '/dev/null' ? null : f[1].trim(); return; }
        if (l.startsWith('diff --git')) { file = null; hunk = -1; return; }
        const h = /^@@ -\S+ \+(\d+)(?:,\d+)? @@/.exec(l);
        if (h) { hunk = i; at = Number(h[1]); inTest = TEST_MODULE.test(l); return; }
        if (!file || hunk < 0) return;
        if (TEST_MODULE.test(l)) inTest = true;
        if (l.startsWith('+')) out.push({ index: i, file, line: at++, hunk, inTest });
        else if (l.startsWith(' ') || l === '') at++;
    });
    return out;
}

/** True when every hunk's header counts match its body. */
export function hunksConsistent(lines) {
    for (let i = 0; i < lines.length; i++) {
        const h = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/.exec(lines[i]);
        if (!h) continue;
        let old = Number(h[1] ?? 1), neu = Number(h[2] ?? 1);
        for (let j = i + 1; j < lines.length && (old > 0 || neu > 0); j++) {
            const c = lines[j][0];
            if (c === '-') old--;
            else if (c === '+') neu--;
            else if (c === ' ' || lines[j] === '') { old--; neu--; }
            else if (c !== '\\') break;
        }
        if (old !== 0 || neu !== 0) return false;
    }
    return true;
}

/** Applies a mutation to the added line at `site`; '' deletes it and shrinks its hunk. Null when the hunk breaks. */
export function mutate(diff, site, after) {
    const lines = diff.split('\n');
    if (after === '') {
        lines.splice(site.index, 1);
        lines[site.hunk] = lines[site.hunk].replace(/^(@@ -\S+ \+\d+)(?:,(\d+))?/, (_, head, n) => `${head},${Number(n ?? 1) - 1}`);
    } else {
        lines[site.index] = `+${after}`;
    }
    return hunksConsistent(lines) ? lines.join('\n') : null;
}

const hash = (s) => createHash('sha256').update(s).digest();
/** dev or test, from the PR alone, so every case of one PR lands in the same split. */
export const splitFor = (pr) => (hash(`pr-${pr}`)[0] < 0.7 * 256 ? 'dev' : 'test');

function rng(seed) {
    let a = hash(seed).readUInt32LE(0);
    return () => {
        a = (a + 0x6d2b79f5) | 0;
        let t = Math.imul(a ^ (a >>> 15), 1 | a);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

/** Every (added line, operator) pair that changes the line. */
export function candidates(diff, operators = OPERATORS) {
    const lines = diff.split('\n');
    return addedLines(lines).flatMap((site) => {
        const text = lines[site.index].slice(1);
        if (isComment(text)) return [];
        const test = site.inTest || isTestFile(site.file);
        return operators.filter((op) => [op.ext].flat().includes(extname(site.file)) && Boolean(op.tests) === test).flatMap((op) => {
            const after = op.apply(text, site.file);
            return after == null || after === text ? [] : [{ site, op, before: text, after }];
        });
    });
}

/** Up to perPr mutated cases of one PR, on distinct lines and preferring distinct operators, plus its control. */
export function seedCases({ pr, title, issue, diff, perPr = 2, seed = 1, operators = OPERATORS }) {
    const random = rng(`${seed}:${pr}`);
    const pool = candidates(diff, operators).map((c) => ({ c, r: random() })).sort((a, b) => a.r - b.r).map(({ c }) => c);
    const split = splitFor(pr);
    const lines = new Set(), ops = new Set(), picked = [];
    for (const fresh of [true, false]) {
        for (const c of pool) {
            const key = `${c.site.file}:${c.site.line}`;
            if (picked.length >= perPr || lines.has(key) || (fresh && ops.has(c.op.name))) continue;
            const mutated = mutate(diff, c.site, c.after);
            if (!mutated) continue;
            lines.add(key); ops.add(c.op.name);
            picked.push({ ...c, mutated });
        }
    }
    const text = issue || title;
    const cases = picked.map(({ site, op, before, after, mutated }, i) => ({
        name: `seed-pr${pr}-${i + 1}-${op.name}`,
        note: `Seeded from merged PR #${pr} (${title}): ${op.name} at ${site.file}:${site.line}, \`${before.trim()}\` → ${after === '' ? 'deleted' : `\`${after.trim()}\``}.`,
        issue: text,
        diff: mutated,
        split,
        source: { pr, operator: op.name },
        expected: { verdict: 'changes', blockers: [{ file: site.file, line: site.line, rule: `seeded:${op.name}` }], rules: [] },
    }));
    cases.push({
        name: `seed-pr${pr}-control`,
        note: `Unmutated control from merged PR #${pr} (${title}). Merged is not defect-free: read the diff, then drop "unverified" to confirm the approve verdict.`,
        issue: text,
        diff,
        split,
        unverified: true,
        source: { pr, operator: null },
        expected: { verdict: 'approve', blockers: false, rules: [] },
    });
    return cases;
}

async function loadOperators(root, path) {
    if (!path) return OPERATORS;
    const mod = await import(pathToFileURL(resolve(root, path)).href);
    return [...OPERATORS, ...[mod.default].flat()];
}

async function main(argv) {
    const opt = (k, d) => { const i = argv.indexOf(k); return i > -1 ? argv[i + 1] : d; };
    const n = Number(opt('--from'));
    if (!Number.isInteger(n) || n < 1) { console.error('usage: seed-cases.mjs --from <n merged PRs> [--per-pr 2] [--seed 1] [--out <dir>]'); process.exit(2); }
    const { root, config } = loadConfig();
    const out = resolve(opt('--out', resolve(root, config.evals.reviewer_cases)));
    const operators = await loadOperators(root, config.evals.seed_operators);
    const gh = (...a) => execFileSync('gh', a, { encoding: 'utf8', maxBuffer: 64 << 20 });
    const prs = JSON.parse(gh('pr', 'list', '-R', config.repo, '--state', 'merged', '--label', config.labels.harness_pr, '--limit', String(n), '--json', 'number,title,closingIssuesReferences'));
    let written = 0;
    for (const p of prs) {
        const closes = p.closingIssuesReferences?.[0]?.number;
        const issue = closes ? gh('issue', 'view', String(closes), '-R', config.repo, '--json', 'body', '--jq', '.body') : '';
        const cases = seedCases({ pr: p.number, title: p.title, issue, diff: gh('pr', 'diff', String(p.number), '-R', config.repo), perPr: Number(opt('--per-pr', 2)), seed: opt('--seed', '1'), operators });
        for (const c of cases) {
            mkdirSync(join(out, c.name), { recursive: true });
            writeFileSync(join(out, c.name, 'case.json'), `${JSON.stringify(c, null, 2)}\n`);
        }
        written += cases.length;
        console.log(`seed-cases: PR #${p.number}: ${cases.length - 1} mutated, 1 control (${cases[0].split})`);
    }
    console.log(`seed-cases: wrote ${written} cases from ${prs.length} PRs to ${out}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
