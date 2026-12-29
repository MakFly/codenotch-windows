// Folders of the hot-reload dev session (scripts/hot.ts), kept apart from the installed app:
//
//   <repo>\.dev\state   CODENOTCH_DATA_DIR of the session: config, state, logs, analytics cache.
//                       Kept between two `make dev` (and across `cargo clean`); `--fresh`
//                       deletes it first. An explicit CODENOTCH_DATA_DIR wins.
//   <repo>\.dev\bin     the copies of codenotch.exe and codenotch-hook.exe that run (cargo
//                       keeps target\ free to relink). A stable path, so hooks installed from a
//                       dev session keep pointing at an existing codenotch-hook.exe.
//
// Pure helpers (no side effects except where named), so they can be checked on their own.

import { copyFile, lstat, readdir, realpath, rename, rm } from "node:fs/promises";
import { isAbsolute, join, relative, resolve } from "node:path";

export function devDir(root: string): string {
    return join(root, ".dev");
}

export function devStateDir(root: string): string {
    return join(devDir(root), "state");
}

export function devBinDir(root: string): string {
    return join(devDir(root), "bin");
}

/** The session's data folder: an explicit, non-empty CODENOTCH_DATA_DIR, else `.dev\state`. */
export function dataDir(root: string, env: Record<string, string | undefined>): { dir: string; explicit: boolean } {
    const given = env.CODENOTCH_DATA_DIR?.trim();
    if (given) return { dir: resolve(given), explicit: true };
    return { dir: devStateDir(root), explicit: false };
}

/** `child` is `parent` itself or below it (Windows paths compare case-insensitively). */
export function isInside(parent: string, child: string): boolean {
    const rel = relative(parent.toLowerCase(), child.toLowerCase());
    return rel === "" || (!isAbsolute(rel) && !/^\.\.(?:[\\/]|$)/.test(rel));
}

function samePath(a: string, b: string): boolean {
    return resolve(a).toLowerCase() === resolve(b).toLowerCase();
}

async function exists(path: string): Promise<boolean> {
    try {
        await lstat(path);
        return true;
    } catch (error: any) {
        if (error?.code === "ENOENT") return false;
        throw error;
    }
}

/**
 * Why `--fresh` must not delete anything, or `undefined` when `<repo>\.dev\state` may go.
 * Only that folder is ever deleted: not a CODENOTCH_DATA_DIR pointing elsewhere, not a link or
 * junction (`.dev` or `.dev\state`), nothing that resolves outside the repo.
 */
export async function freshRefusal(root: string, env: Record<string, string | undefined>): Promise<string | undefined> {
    const state = devStateDir(root);
    const data = dataDir(root, env);
    if (data.explicit && !samePath(data.dir, state)) {
        return `CODENOTCH_DATA_DIR is set (${data.dir}): --fresh only resets ${state} and never deletes that folder. Unset CODENOTCH_DATA_DIR, or empty that folder yourself.`;
    }
    for (const path of [devDir(root), state]) {
        if ((await exists(path)) && (await lstat(path)).isSymbolicLink()) {
            return `${path} is a link or junction: not deleted.`;
        }
    }
    if (!(await exists(state))) return undefined;
    const real = await realpath(state);
    if (!isInside(await realpath(root), real) || samePath(real, root)) {
        return `${state} resolves to ${real}, outside the repository: not deleted.`;
    }
    return undefined;
}

/** `--fresh`: delete `<repo>\.dev\state` after [`freshRefusal`] allowed it. Returns whether it existed. */
export async function resetDevState(root: string, env: Record<string, string | undefined>): Promise<boolean> {
    const refusal = await freshRefusal(root, env);
    if (refusal) throw new Error(refusal);
    const state = devStateDir(root);
    if (!(await exists(state))) return false;
    await rm(state, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    return true;
}

const IN_USE = new Set(["EBUSY", "EPERM", "EACCES"]);

/**
 * Copy `source` over `target`. Windows refuses to overwrite a running exe (a CodeNotch still
 * running from `.dev\bin`, e.g. started by another `make dev`) but lets it be renamed: the
 * running file is moved aside to `<name>.<time>.old` (deleted later by [`removeOldCopies`]) and
 * the copy made again. Returns the name it was moved to, if any.
 */
export async function replaceFile(source: string, target: string, now = Date.now()): Promise<string | undefined> {
    try {
        await copyFile(source, target);
        return undefined;
    } catch (error: any) {
        if (!IN_USE.has(error?.code)) throw error;
    }
    const aside = `${target}.${now}.old`;
    await rename(target, aside);
    await copyFile(source, target);
    return aside;
}

/** Delete the `*.old` copies left in `dir` by [`replaceFile`]; those still running stay. */
export async function removeOldCopies(dir: string): Promise<void> {
    let names: string[];
    try {
        names = await readdir(dir);
    } catch {
        return;
    }
    for (const name of names) {
        if (!name.toLowerCase().endsWith(".old")) continue;
        await rm(join(dir, name), { force: true }).catch(() => {});
    }
}
