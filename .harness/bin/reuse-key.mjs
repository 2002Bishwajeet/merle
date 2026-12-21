#!/usr/bin/env node
// The keys under which the harness reuses a result, covering everything the result depends on.
//   reuse-key.mjs review [ref] < issue-body        `<patch-id> criteria <h> contract <h>`: the reviewed patch-id
//                                                  marker's value. h = sha256 (16 hex) of the issue's Acceptance
//                                                  criteria and Verification, and of .harness/verify.sh as last
//                                                  committed on ref (or `none`)
//   reuse-key.mjs brief-line <updated_at> <doc>…   the brief's first line: updated_at plus each quoted doc's blob
//                                                  sha on origin/<default branch>
//   reuse-key.mjs brief-fresh <brief> <updated_at> prints `fresh` (exit 0), or `stale: <why>` (exit 1)
// A marker or first line in an older format is a miss, never an error.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { loadConfig } from './config.mjs';
import { section } from './select.mjs';

const sha = (text) => createHash('sha256').update(text).digest('hex').slice(0, 16);
const git = (...a) => execFileSync('git', a, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
const tryGit = (...a) => { try { return git(...a); } catch { return null; } };

export function reviewKey(patch, issueBody, contract) {
    const criteria = ['Acceptance criteria', 'Verification'].map((s) => (section(issueBody, s) ?? []).join('\n')).join('\n## \n');
    return `${patch} criteria ${sha(criteria)} contract ${contract == null ? 'none' : sha(contract)}`;
}

/** .harness/verify.sh at ref, or as it was just before the commit that dropped it (the publisher does); null if never. */
export function contractAt(ref) {
    const path = '.harness/verify.sh';
    const here = tryGit('show', `${ref}:${path}`);
    if (here != null) return here;
    const dropped = tryGit('log', '-1', '--format=%H', ref, '--', path);
    return dropped ? tryGit('show', `${dropped}^:${path}`) : null;
}

export function briefLine(updatedAt, docs, blob) {
    return `<!-- updated_at: ${updatedAt} docs:${docs.map((d) => ` ${d}@${blob(d) ?? 'none'}`).join('')} -->`;
}

/** null when the brief's first line matches updated_at and every doc's current blob, else why not. */
export function briefStale(firstLine, updatedAt, blob) {
    const m = /^<!-- updated_at: (\S+)(?: docs:(.*?))? -->$/.exec(firstLine.trim());
    if (!m) return 'no key line';
    if (m[1] !== updatedAt) return `issue updated (${m[1]} → ${updatedAt})`;
    if (m[2] === undefined) return 'no doc shas (older format)';
    for (const entry of m[2].split(' ').filter(Boolean)) {
        const at = entry.lastIndexOf('@');
        const doc = entry.slice(0, at);
        if (at < 1 || (blob(doc) ?? 'none') !== entry.slice(at + 1)) return `${doc || entry} changed`;
    }
    return null;
}

function main([cmd, ...rest]) {
    const { config } = loadConfig();
    const blob = (doc) => tryGit('rev-parse', `origin/${config.default_branch}:${doc}`);
    if (cmd === 'review') {
        const ref = rest[0] ?? 'HEAD';
        let body = '';
        try { body = readFileSync(0, 'utf8'); } catch { /* no stdin */ }
        if (!body.trim()) { console.error('reuse-key: no issue body on stdin'); process.exit(2); }
        const here = dirname(fileURLToPath(import.meta.url));
        let patch;
        try { patch = execFileSync(join(here, 'patch-id.sh'), [ref], { encoding: 'utf8' }).trim(); } catch { process.exit(2); }
        if (!patch) process.exit(2);
        console.log(reviewKey(patch, body, contractAt(ref)));
    } else if (cmd === 'brief-line' && rest[0]) {
        console.log(briefLine(rest[0], rest.slice(1), blob));
    } else if (cmd === 'brief-fresh' && rest[1]) {
        const why = existsSync(rest[0]) ? briefStale(readFileSync(rest[0], 'utf8').split('\n')[0], rest[1], blob) : 'no brief';
        console.log(why ? `stale: ${why}` : 'fresh');
        process.exit(why ? 1 : 0);
    } else {
        console.error('usage: reuse-key.mjs review [ref] < issue-body | brief-line <updated_at> <doc>… | brief-fresh <brief> <updated_at>');
        process.exit(2);
    }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
