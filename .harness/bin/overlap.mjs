#!/usr/bin/env node
// Which of the base's changes since a PR branched matter to it: files changed on the base since the merge base
// that the PR also changed, or that hit its issue's `Touches:` resources. The lander updates a branch only then.
//   overlap.mjs <base-ref> <head-ref> < issue-body      prints the overlapping files, one per line
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { loadConfig } from './config.mjs';
import { overlaps, parseTouches } from './select.mjs';

export function overlapping(baseFiles, prFiles, issueBody, resources = {}) {
    const globs = parseTouches(issueBody ?? '').flatMap((t) => resources[t] ?? [t]);
    const pr = new Set(prFiles);
    return baseFiles.filter((f) => pr.has(f) || globs.some((g) => overlaps(f, g)));
}

function main([base, head]) {
    if (!base || !head) { console.error('usage: overlap.mjs <base-ref> <head-ref> < issue-body'); process.exit(2); }
    const git = (...a) => execFileSync('git', a, { encoding: 'utf8' }).trim();
    const files = (from, to) => git('diff', '--name-only', from, to).split('\n').filter(Boolean);
    const mb = git('merge-base', base, head);
    let body = '';
    try { body = readFileSync(0, 'utf8'); } catch { /* no stdin */ }
    const { config } = loadConfig();
    for (const f of overlapping(files(mb, base), files(mb, head), body, config.resources)) console.log(f);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
