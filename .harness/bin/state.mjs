#!/usr/bin/env node
// Shared run state on the `ergane-state` branch of the repo, so several operators' metrics, stage times and findings
// add up. Each operator writes only its own directory, so pushes never conflict; readers take the union.
//   state.mjs fetch                      fetch the branch (readers only read the fetched ref, never the network)
//   state.mjs push                       mirror .harness/{metrics.tsv,stages.tsv,findings.jsonl,oom.tsv,liveness.tsv,watchdog.log}
//                                        to <operator>/
//   state.mjs save <dir> [files…]        <dir>/ on the branch becomes exactly these files (the lander's own state)
//   state.mjs restore <dir> <dest>       copy <dir>/* from the branch into <dest>
// Writes build the commit with plumbing on a temporary index (no checkout) and retry when another push won the race.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { loadConfig, operator } from './config.mjs';

export const BRANCH = 'ergane-state';
const REF = `refs/remotes/origin/${BRANCH}`;
export const SHARED = ['metrics.tsv', 'stages.tsv', 'findings.jsonl', 'oom.tsv', 'liveness.tsv', 'watchdog.log'];
const IDENTITY = { GIT_AUTHOR_NAME: 'ergane', GIT_AUTHOR_EMAIL: 'ergane@localhost', GIT_COMMITTER_NAME: 'ergane', GIT_COMMITTER_EMAIL: 'ergane@localhost' };

const git = (root, args, opts = {}) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'], maxBuffer: 256 << 20, ...opts }).trim();
const tryGit = (root, args, opts) => { try { return git(root, args, opts); } catch { return null; } };

export const fetchState = (root) => tryGit(root, ['fetch', '-q', 'origin', `+refs/heads/${BRANCH}:${REF}`]) !== null;

/** Paths on the fetched branch. */
const listed = (root) => (tryGit(root, ['ls-tree', '-r', '--name-only', REF]) ?? '').split('\n').filter(Boolean);

/** Texts of `name` from every directory on the fetched branch except `skip` (the operator's own, whose local file is newer). */
export function others(root, name, skip = '') {
    return listed(root).filter((p) => basename(p) === name && p.split('/')[0] !== skip).map((p) => git(root, ['show', `${REF}:${p}`]));
}

/** The local .harness/<name> (if any) followed by every other directory's copy: the union readers use. */
export function union(root, name, me) {
    const local = join(root, '.harness', name);
    return [...(existsSync(local) ? [readFileSync(local, 'utf8')] : []), ...others(root, name, me)];
}

/** Make `dir/` on the branch exactly `files` ([{ name, path }]) and push; retries when the push loses a race. */
export function save(root, dir, files, tries = 5) {
    for (let i = 0; i < tries; i++) {
        fetchState(root);
        const parent = tryGit(root, ['rev-parse', '-q', '--verify', `${REF}^{commit}`]);
        const tmp = mkdtempSync(join(tmpdir(), 'ergane-state-'));
        const env = { ...process.env, ...IDENTITY, GIT_INDEX_FILE: join(tmp, 'index') };
        try {
            git(root, parent ? ['read-tree', parent] : ['read-tree', '--empty'], { env });
            tryGit(root, ['rm', '-q', '-r', '--cached', '--ignore-unmatch', `${dir}/`], { env });
            for (const f of files) {
                const blob = git(root, ['hash-object', '-w', f.path]);
                git(root, ['update-index', '--add', '--cacheinfo', `100644,${blob},${dir}/${f.name}`], { env });
            }
            const tree = git(root, ['write-tree'], { env });
            if (parent && tree === git(root, ['rev-parse', `${parent}^{tree}`])) return 'unchanged';
            const commit = git(root, ['commit-tree', tree, ...(parent ? ['-p', parent] : []), '-m', `state: ${dir}`], { env });
            if (tryGit(root, ['push', '-q', 'origin', `${commit}:refs/heads/${BRANCH}`]) !== null) {
                git(root, ['update-ref', REF, commit]);
                return 'pushed';
            }
        } finally {
            rmSync(tmp, { recursive: true, force: true });
        }
    }
    throw new Error(`could not push ${BRANCH} after ${tries} tries`);
}

export function restore(root, dir, dest) {
    mkdirSync(dest, { recursive: true });
    const files = listed(root).filter((p) => p.startsWith(`${dir}/`) && !p.slice(dir.length + 1).includes('/'));
    for (const p of files) writeFileSync(join(dest, basename(p)), git(root, ['show', `${REF}:${p}`]) + '\n');
    return files.length;
}

function main(argv) {
    const { root, config } = loadConfig();
    const [cmd, ...rest] = argv;
    if (cmd === 'fetch') return console.log(fetchState(root) ? `state: fetched ${BRANCH}` : `state: no ${BRANCH} branch yet`);
    if (cmd === 'push') {
        const me = operator(config);
        if (!me) { console.error('state: no operator (set `operator` in the personal config, or log in to gh)'); process.exit(2); }
        const files = SHARED.map((name) => ({ name, path: join(root, '.harness', name) })).filter((f) => existsSync(f.path));
        return console.log(`state: ${me}/ ${save(root, me, files)}`);
    }
    if (cmd === 'save' && rest[0]) return console.log(`state: ${rest[0]}/ ${save(root, rest[0], rest.slice(1).filter((p) => existsSync(p)).map((p) => ({ name: basename(p), path: p })))}`);
    if (cmd === 'restore' && rest[1]) { fetchState(root); return console.log(`state: restored ${restore(root, rest[0], rest[1])} files from ${rest[0]}/`); }
    console.error('usage: state.mjs fetch | push | save <dir> [files…] | restore <dir> <dest>');
    process.exit(2);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
