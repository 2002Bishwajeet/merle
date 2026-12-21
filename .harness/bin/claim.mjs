#!/usr/bin/env node
// Claims on GitHub issues, so several operators' runs never take the same issue. A claim is the operator as an
// assignee plus a hidden comment `<!-- ergane:claim <login> <run-id> <expires> -->` that carries the run and expiry.
//   claim.mjs <issue#> [--deadline <iso>]   claim for this run: exit 0 when the issue is ours, 1 when it is not
//   claim.mjs release-expired               drop expired claims: the comment, and the assignee it added
// An assignee with no claim comment was assigned by a person: an issue assigned to someone else is never taken,
// one assigned to the operator is theirs, and release-expired never unassigns it. GitHub has no compare-and-set,
// so a claim posts its comment, assigns, then reads the issue again: the earliest live claim comment wins, and a
// loser unassigns itself and deletes its comment. The claim expires at the run's deadline (.harness/deadline)
// plus claims.grace_minutes. The operator is `operator` from the config, else the gh login.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { loadConfig, operator } from './config.mjs';

const MARK = /<!-- ergane:claim (\S+) (\S+) (\S+) -->/;
const logins = (people) => (people ?? []).map((p) => p.login ?? p);

/** Claim comments in posting order: { login, run, expires (ms), url }. */
export function claims(comments) {
    return (comments ?? []).flatMap((c) => {
        const m = MARK.exec(c.body ?? '');
        return m ? [{ login: m[1], run: m[2], expires: Date.parse(m[3]), url: c.url ?? '' }] : [];
    });
}

/** Who holds an issue ({ state: 'free' | 'mine' | 'taken', by }): a person's assignment first, else the earliest live claim. */
export function holder(issue, me, now = Date.now()) {
    const all = claims(issue.comments);
    const people = logins(issue.assignees).filter((a) => !all.some((c) => c.login === a));
    if (people.length) return people.includes(me) ? { state: 'mine', by: me } : { state: 'taken', by: people[0] };
    const first = all.find((c) => c.expires > now);
    if (!first) return { state: 'free' };
    return first.login === me ? { state: 'mine', by: me } : { state: 'taken', by: first.login };
}

export const claimComment = (login, run, expires) => `<!-- ergane:claim ${login} ${run} ${expires} -->`;
const commentId = (url) => /issuecomment-(\d+)/.exec(url)?.[1];

export function ghClient(repo) {
    const gh = (...a) => execFileSync('gh', a, { encoding: 'utf8' });
    return {
        view: (n) => JSON.parse(gh('issue', 'view', String(n), '-R', repo, '--json', 'number,assignees,comments')),
        assigned: () => JSON.parse(gh('issue', 'list', '-R', repo, '--state', 'open', '--search', 'is:assigned', '--limit', '500', '--json', 'number,assignees,comments')),
        assign: (n, login) => gh('issue', 'edit', String(n), '-R', repo, '--add-assignee', login),
        unassign: (n, login) => gh('issue', 'edit', String(n), '-R', repo, '--remove-assignee', login),
        comment: (n, body) => gh('issue', 'comment', String(n), '-R', repo, '--body', body),
        drop: (url) => commentId(url) && gh('api', '-X', 'DELETE', `repos/${repo}/issues/comments/${commentId(url)}`),
    };
}

/** Claim issue n for run `run` until `expires` (ISO): { ok, why }. */
export function claim(gh, n, me, { run, expires, onlyAssigned = false, now = Date.now() }) {
    const before = holder(gh.view(n), me, now);
    if (before.state === 'taken') return { ok: false, why: `claimed by ${before.by}` };
    if (before.state === 'mine') return { ok: true, why: `already ${me}'s` };
    if (onlyAssigned) return { ok: false, why: `not assigned to ${me} (claims.only_assigned)` };
    gh.comment(n, claimComment(me, run, expires));
    gh.assign(n, me);
    const issue = gh.view(n);
    const after = holder(issue, me, now);
    if (after.state === 'mine') return { ok: true, why: `claimed by ${me}` };
    gh.unassign(n, me);
    for (const c of claims(issue.comments).filter((c) => c.login === me && c.run === run)) gh.drop(c.url);
    return { ok: false, why: `lost the claim to ${after.by}` };
}

/** Delete expired claim comments, unassigning their login unless it still has a live claim. Never touches a person's assignment. */
export function releaseExpired(gh, now = Date.now()) {
    const out = [];
    for (const issue of gh.assigned()) {
        const all = claims(issue.comments);
        for (const c of all.filter((c) => !(c.expires > now))) {
            if (logins(issue.assignees).includes(c.login) && !all.some((x) => x.login === c.login && x.expires > now)) gh.unassign(issue.number, c.login);
            gh.drop(c.url);
            out.push(`#${issue.number}: released ${c.login}'s claim (run ${c.run})`);
        }
    }
    return out;
}

function main(argv) {
    const { root, config } = loadConfig();
    const gh = ghClient(config.repo);
    if (argv[0] === 'release-expired') return releaseExpired(gh).forEach((l) => console.log(l));
    const n = Number(argv[0]);
    if (!Number.isInteger(n) || n < 1) { console.error('usage: claim.mjs <issue#> [--deadline <iso>] | release-expired'); process.exit(2); }
    const me = operator(config);
    if (!me) { console.error('claim: no operator (set `operator` in the personal config, or log in to gh)'); process.exit(2); }
    const i = argv.indexOf('--deadline');
    const file = join(root, '.harness', 'deadline');
    const deadline = i > -1 ? argv[i + 1] : existsSync(file) ? readFileSync(file, 'utf8').trim() : '';
    const end = Number.isNaN(Date.parse(deadline)) ? Date.now() + 8 * 3600e3 : Date.parse(deadline);
    const expires = new Date(end + config.claims.grace_minutes * 60e3).toISOString();
    const run = deadline.replace(/[^0-9]/g, '').slice(0, 12) || 'run';
    const r = claim(gh, n, me, { run, expires, onlyAssigned: config.claims.only_assigned });
    console.log(`#${n}: ${r.why}`);
    process.exit(r.ok ? 0 : 1);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
