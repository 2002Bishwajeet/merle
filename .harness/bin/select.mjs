#!/usr/bin/env node
// Picks the issues the harness (/implement) can work on now, or lints the issue contract.
//   select.mjs <issue#|epic#…> [--json]   classify the issues and every sub-issue of an epic, recursively
//   select.mjs --lint [--json]            open issues labelled ready (labels.ready) that break the contract
// Repo and labels come from .harness/config.toml. With ERGANE_FIXTURES=<file.json>, GitHub is replaced by a
// fixture ({ issues: { "<n>": {…, subIssues: [n…]} }, prs: [{number, body, state}] }), for tests.
// An issue another operator or a person holds (bin/claim.mjs: an assignee, or a live claim comment) is skipped, and so
// is an issue nobody holds when claims.only_assigned is set.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { holder } from './claim.mjs';
import { loadConfig, operator } from './config.mjs';

export const SECTIONS = ['Goal', 'Scope', 'Acceptance criteria', 'Verification', 'STOP conditions', 'Metadata'];
export const SIZES = ['S', 'M', 'L'];

/** Body of a `## <title>` section, up to the next `## ` heading or a `---` line, with list bullets dropped. */
export function section(body, title) {
    const lines = (body ?? '').split(/\r?\n/);
    const start = lines.findIndex((l) => l.trim() === `## ${title}`);
    if (start === -1) return null;
    const out = [];
    for (const line of lines.slice(start + 1)) {
        if (line.startsWith('## ') || line.trim() === '---') break;
        out.push(line.replace(/^[-*] /, ''));
    }
    return out;
}

/** Value of a `Key:` line in `## Metadata`, trimmed; undefined when absent. */
export function meta(body, key) {
    return section(body, 'Metadata')?.find((l) => l.startsWith(`${key}:`))?.slice(key.length + 1).trim();
}

/** Issue numbers from the single `Depends on:` line in `## Metadata`; [] for none, null if missing/malformed/duplicated. */
export function parseDependsOn(body) {
    const lines = section(body, 'Metadata');
    if (!lines) return null;
    const dep = lines.filter((l) => l.startsWith('Depends on:'));
    if (dep.length !== 1) return null;
    const m = dep[0].match(/^Depends on: (none|#\d+(, #\d+)*)\s*$/);
    if (!m) return null;
    return m[1] === 'none' ? [] : m[1].split(', ').map((s) => Number(s.slice(1)));
}

/** Backticked commands in `## Verification`, in order. */
export function parseVerification(body) {
    const lines = section(body, 'Verification') ?? [];
    return lines.flatMap((l) => [...l.matchAll(/`([^`]+)`/g)].map((m) => m[1]));
}

/** The `## Acceptance criteria` boxes' text, in order; [] when there are none. */
export function parseCriteria(body) {
    return (section(body, 'Acceptance criteria') ?? []).map((l) => /^\[[ xX]\] (.+)/.exec(l.trim())?.[1]).filter(Boolean);
}

/** Entries of the optional `Touches:` line (resource names or globs), comma-separated; [] when absent. */
export function parseTouches(body) {
    const v = meta(body, 'Touches');
    return v ? v.split(',').map((s) => s.trim().replace(/^`|`$/g, '')).filter(Boolean) : [];
}

/** Paths named in `## Scope` (words with a "/"), for issues that declare no `Touches:` line. */
export function scopePaths(body) {
    return (section(body, 'Scope') ?? []).join(' ').match(/[\w.@*-]*\/[\w./@*-]*/g)?.map((p) => p.replace(/[.,]$/, '')) ?? [];
}

// A glob, or a path ending in "/", stands for everything under its literal prefix; any other path for itself.
const wild = (p) => /[*?[{]|\/$/.test(p);
const literalPrefix = (p) => p.split(/[*?[{]/)[0];
export function overlaps(a, b) {
    if (!wild(a) && !wild(b)) return a === b;
    if (!wild(a)) return `${a}/`.startsWith(literalPrefix(b));
    if (!wild(b)) return `${b}/`.startsWith(literalPrefix(a));
    const x = literalPrefix(a);
    const y = literalPrefix(b);
    return x.startsWith(y) || y.startsWith(x);
}

/** Names of the [resources] entries a list of touches hits: by name, or by a path or glob that overlaps one of its globs. */
export function resourcesFor(touches, resources = {}) {
    return Object.entries(resources).filter(([name, globs]) => touches.some((t) => t === name || globs.some((g) => overlaps(t, g)))).map(([name]) => name);
}

const ROUTING = { model: ['opus', 'sonnet', 'haiku'], effort: ['low', 'medium', 'high', 'xhigh'] };

/** Optional `Model:` / `Effort:` lines in `## Metadata`; a key is omitted when absent or not a known value. */
export function parseRouting(body) {
    const out = {};
    for (const [key, allowed] of Object.entries(ROUTING)) {
        const value = meta(body, `${key[0].toUpperCase()}${key.slice(1)}`)?.toLowerCase();
        if (allowed.includes(value)) out[key] = value;
    }
    return out;
}

/** A PR may be auto-merged only when it is not a draft and carries no hold label. */
export function isMergeEligible(pr, hold = 'hold') {
    if (pr.isDraft) return false;
    return !(pr.labels ?? []).some((l) => (typeof l === 'string' ? l : l.name) === hold);
}

/**
 * Contract problems in an issue body. `skip` ones make the selector pass the issue over (it can't order it);
 * `warn` ones let it run but leave the agent guessing (no criteria, no way to verify, no STOP conditions).
 */
export function lintIssue(body) {
    const skip = [];
    const warn = [];
    if (!section(body, 'Metadata')) skip.push('no ## Metadata section');
    else if (parseDependsOn(body) === null) skip.push('no valid "Depends on: none | #n, #m" line in ## Metadata');
    for (const s of SECTIONS.filter((s) => s !== 'Metadata')) if (!section(body, s)) warn.push(`no ## ${s} section`);
    if (section(body, 'Acceptance criteria') && !section(body, 'Acceptance criteria').some((l) => /^\[[ xX]\] /.test(l.trim()))) {
        warn.push('## Acceptance criteria has no "- [ ]" boxes');
    }
    if (section(body, 'Verification') && !parseVerification(body).length) warn.push('## Verification names no `command`');
    if (section(body, 'Metadata')) {
        if (!SIZES.includes(meta(body, 'Size'))) warn.push('Size is not S, M or L');
        if (!meta(body, 'Area')) warn.push('no Area line');
    }
    return { skip, warn };
}

export function classify(issue, { subIssueCount, openPrForIssue, deps, me = '', onlyAssigned = false }, labelsCfg = {}) {
    const L = { ready: 'agent-ready', blocked: 'blocked', needs_design: 'needs-design', ...labelsCfg };
    const labels = issue.labels.map((l) => l.name ?? l);
    if (issue.state.toLowerCase() === 'closed') return { ready: false, reason: 'closed' };
    if (subIssueCount > 0) return { ready: false, reason: 'epic' };
    if (labels.includes(L.needs_design)) return { ready: false, reason: L.needs_design };
    if (labels.includes(L.blocked)) return { ready: false, reason: `${L.blocked} (see last comment)` };
    if (!labels.includes(L.ready)) return { ready: false, reason: `not ${L.ready}` };
    const depNums = parseDependsOn(issue.body);
    if (depNums === null) return { ready: false, reason: 'no valid Depends on line' };
    if (openPrForIssue) return { ready: false, reason: `open PR #${openPrForIssue}` };
    const held = holder(issue, me);
    if (held.state === 'taken') return { ready: false, reason: `claimed by ${held.by}` };
    if (held.state === 'free' && onlyAssigned) return { ready: false, reason: `not assigned to ${me || 'the operator'}` };
    // A merged PR counts as done too: `gh issue view` on a PR reports MERGED, not CLOSED
    const open = depNums.filter((n) => !['closed', 'merged'].includes(deps[n]?.state.toLowerCase()));
    if (open.length) return { ready: false, reason: `waiting on ${open.map((n) => `#${n}`).join(', ')}` };
    const dropped = depNums.filter((n) => deps[n].stateReason === 'NOT_PLANNED');
    if (dropped.length) {
        return { ready: false, reason: `dependency ${dropped.map((n) => `#${n}`).join(', ')} closed as not planned` };
    }
    return { ready: true };
}

/** First open PR whose body says `Closes #n` exactly (GitHub search alone also matches #2 for #23). */
export function openPrFor(prs, n) {
    return prs.find((pr) => (pr.state ?? 'OPEN').toUpperCase() === 'OPEN' && new RegExp(`\\bCloses #${n}\\b`, 'i').test(pr.body ?? ''))?.number;
}

export function ghSource(repo) {
    const gh = (...args) => execFileSync('gh', args, { encoding: 'utf8' });
    return {
        issue: (n) => JSON.parse(gh('issue', 'view', String(n), '-R', repo, '--json', 'number,title,state,stateReason,labels,body,assignees,comments')),
        // The endpoint pages at 30 by default and an epic can hold more, so page through all of them.
        subIssues: (n) => gh('api', '--paginate', `repos/${repo}/issues/${n}/sub_issues?per_page=100`, '--jq', '.[].number').split('\n').filter(Boolean).map(Number),
        openPr: (n) => openPrFor(JSON.parse(gh('pr', 'list', '-R', repo, '--state', 'open', '--search', `Closes #${n} in:body`, '--json', 'number,body')), n),
        labelled: (label) => JSON.parse(gh('issue', 'list', '-R', repo, '--state', 'open', '--label', label, '--limit', '500', '--json', 'number,title,state,labels,body')),
    };
}

export function fixtureSource(file) {
    const data = JSON.parse(readFileSync(file, 'utf8'));
    const issue = (n) => {
        const i = data.issues[String(n)];
        if (!i) throw new Error(`fixture has no issue #${n}`);
        return { number: Number(n), stateReason: null, labels: [], body: '', ...i };
    };
    return {
        issue,
        subIssues: (n) => issue(n).subIssues ?? [],
        openPr: (n) => openPrFor(data.prs ?? [], n),
        labelled: (label) => Object.keys(data.issues).map(issue).filter((i) => i.state.toUpperCase() === 'OPEN' && i.labels.some((l) => (l.name ?? l) === label)),
    };
}

/** Classify the given issues, expanding epics all the way down; `seen` guards against cycles. */
export function select(nums, src, labels, resources = {}, claims = {}) {
    const ready = [];
    const skipped = [];
    const seen = new Set();
    const queue = [...nums];
    while (queue.length) {
        const n = queue.shift();
        if (seen.has(n)) continue;
        seen.add(n);
        const issue = src.issue(n);
        const subs = src.subIssues(n);
        queue.push(...subs);
        const deps = {};
        for (const d of parseDependsOn(issue.body) ?? []) deps[d] = src.issue(d);
        const verdict = classify(issue, { subIssueCount: subs.length, openPrForIssue: src.openPr(n), deps, ...claims }, labels);
        const row = {
            number: n,
            title: issue.title,
            size: meta(issue.body, 'Size'),
            area: meta(issue.body, 'Area'),
            dependsOn: parseDependsOn(issue.body) ?? [],
            criteria: parseCriteria(issue.body),
            touches: parseTouches(issue.body),
            resources: resourcesFor(parseTouches(issue.body).length ? parseTouches(issue.body) : scopePaths(issue.body), resources),
            ...parseRouting(issue.body),
            ...(meta(issue.body, 'Kind') ? { kind: meta(issue.body, 'Kind').toLowerCase() } : {}),
        };
        if (verdict.ready) ready.push(row);
        else skipped.push({ ...row, reason: verdict.reason });
    }
    return { ready, skipped };
}

/** Open ready-labelled issues with contract problems; epics (issues with sub-issues) are exempt. */
export function lint(src, labels) {
    const out = [];
    for (const issue of src.labelled(labels.ready)) {
        if (src.subIssues(issue.number).length) continue;
        const { skip, warn } = lintIssue(issue.body);
        if (skip.length || warn.length) out.push({ number: issue.number, title: issue.title, skipped: skip.length > 0, problems: [...skip, ...warn] });
    }
    return out;
}

function main(argv) {
    const json = argv.includes('--json');
    const { config } = loadConfig();
    const src = process.env.ERGANE_FIXTURES ? fixtureSource(process.env.ERGANE_FIXTURES) : ghSource(config.repo);
    if (argv.includes('--lint')) {
        const bad = lint(src, config.labels);
        if (json) console.log(JSON.stringify(bad, null, 2));
        else if (!bad.length) console.log(`lint: every open ${config.labels.ready} issue follows the contract`);
        else for (const b of bad) console.log(`#${b.number} | ${b.title} | ${b.skipped ? 'SKIPPED by select' : 'incomplete'}: ${b.problems.join('; ')}`);
        process.exit(bad.some((b) => b.skipped) ? 1 : 0);
    }
    const nums = argv.filter((a) => /^\d+$/.test(a)).map(Number);
    if (!nums.length) {
        console.error('usage: select.mjs <issue#|epic#…> [--json] | --lint [--json]');
        process.exit(2);
    }
    const me = process.env.ERGANE_FIXTURES ? config.operator : operator(config);
    const { ready, skipped } = select(nums, src, config.labels, config.resources, { me, onlyAssigned: config.claims.only_assigned });
    if (json) return console.log(JSON.stringify({ ready, skipped }, null, 2));
    console.log('issue | title | size | area | ready/skip reason');
    for (const r of ready) console.log(`#${r.number} | ${r.title} | ${r.size ?? '?'} | ${r.area ?? '?'} | ready`);
    for (const s of skipped) console.log(`#${s.number} | ${s.title} | ${s.size ?? '?'} | ${s.area ?? '?'} | skip: ${s.reason}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
