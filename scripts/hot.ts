import { watch, type FSWatcher } from "node:fs";
import { mkdir } from "node:fs/promises";
import { isAbsolute, join, relative, resolve } from "node:path";
import { Readable } from "node:stream";
import { parseArgs } from "node:util";
import { dataDir, devBinDir, removeOldCopies, replaceFile, resetDevState } from "./dev-state";

const root = resolve(import.meta.dir, "..");
const { values, positionals: appArgs } = parseArgs({
    args: Bun.argv.slice(2),
    options: {
        cargo: { type: "string" },
        "target-dir": { type: "string" },
        safe: { type: "boolean" },
        fresh: { type: "boolean" },
    },
    allowPositionals: true,
});
const cargo = values.cargo ?? "cargo";
const target = resolve(root, values["target-dir"] ?? (process.env.CARGO_TARGET_DIR || "target"));
const executables = ["codenotch.exe", "codenotch-hook.exe"];
const buildFiles = new Set(["Cargo.toml", "Cargo.lock"]);
// The session's own data folder, kept between runs (see scripts/dev-state.ts).
const data = dataDir(root, process.env);
if (values.fresh) {
    try {
        const existed = await resetDevState(root, process.env);
        console.log(`[hot] --fresh: ${existed ? "deleted" : "nothing to delete in"} ${data.dir}.`);
    } catch (error) {
        console.error(`[hot] --fresh refused: ${error instanceof Error ? error.message : error}`);
        process.exit(1);
    }
}
const bin = devBinDir(root);
await mkdir(bin, { recursive: true });
await removeOldCopies(bin);
console.log(`[hot] Data folder: ${data.dir}${data.explicit ? " (CODENOTCH_DATA_DIR)" : ""}.`);
const appEnv = {
    ...process.env,
    CODENOTCH_DATA_DIR: data.dir,
    ...(values.safe ? { CODENOTCH_NO_SPAWN: "1" } : {}),
};

const stop = new AbortController();
const watchers: FSWatcher[] = [];
let app: Bun.Subprocess<"pipe", "pipe", "pipe"> | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let build: Promise<void> | undefined;
let pending = false;

async function closeApp() {
    const child = app;
    app = undefined;
    if (!child || child.exitCode !== null || child.signalCode !== null) return;

    child.stdin.end();
    const deadline = setTimeout(() => child.kill("SIGKILL"), 10_000);
    try {
        await child.exited;
    } finally {
        clearTimeout(deadline);
    }
}

async function rebuild() {
    console.log("[hot] Building CodeNotch...");
    const compilation = Bun.spawn([cargo, "build", "--workspace", "--target-dir", target], {
        cwd: root,
        stdin: "ignore",
        stdout: "inherit",
        stderr: "inherit",
    });

    if (await compilation.exited !== 0) {
        if (!stop.signal.aborted) console.error("[hot] Build failed. Waiting for the next save.");
        return;
    }
    if (stop.signal.aborted || pending) return;

    // Windows locks running executables. Keep the previous build running from
    // .dev\bin until Cargo successfully links both new binaries.
    await closeApp();
    if (stop.signal.aborted) return;
    for (const executable of executables) {
        const aside = await replaceFile(join(target, "debug", executable), join(bin, executable));
        if (aside) {
            console.log(`[hot] ${executable} in .dev\\bin was still running (another make dev?); moved it aside.`);
        }
    }
    if (stop.signal.aborted) return;
    app = Bun.spawn([join(bin, executables[0]), "--hot-reload", ...appArgs], {
        cwd: root,
        env: appEnv,
        // Bun handles Ctrl+C and closes stdin so the app can shut down cleanly.
        detached: true,
        stdin: "pipe",
        stdout: "pipe",
        stderr: "pipe",
    });
    Readable.fromWeb(app.stdout).pipe(process.stdout, { end: false });
    Readable.fromWeb(app.stderr).pipe(process.stderr, { end: false });
    console.log("[hot] CodeNotch started (PID " + app.pid + ").");
    const started = app;
    // Says so when it ends on its own (tray Quit, a crash, or another CodeNotch already using
    // this data folder, which then gets asked to open its settings instead).
    void started.exited.then((code) => {
        if (app === started) {
            app = undefined;
            console.log(`[hot] CodeNotch exited (code ${code}). It starts again on the next save.`);
        }
    });
}

function fail(error: unknown) {
    console.error(error);
    process.exitCode = 1;
    stop.abort();
}

function startBuild() {
    if (build || !pending || stop.signal.aborted) return;
    pending = false;
    build = rebuild().catch(fail).finally(() => {
        build = undefined;
        if (!timer) startBuild();
    });
}

function onChange() {
    pending = true;
    clearTimeout(timer);
    timer = setTimeout(() => {
        timer = undefined;
        startBuild();
    }, 200);
}

function watchSources(name: string) {
    const directory = join(root, name);
    watchers.push(watch(directory, { recursive: true }, (_, filename) => {
        if (filename !== null) {
            const fromTarget = relative(target, resolve(directory, filename));
            if (fromTarget === "" || (!isAbsolute(fromTarget) && !/^\.\.(?:[\\/]|$)/.test(fromTarget))) {
                return;
            }
            if (/(^|[\\/])(?:target|dist|\.git|\.dev)([\\/]|$)/i.test(filename)) return;
            if (/(^|[\\/])(?:4913$|\.#|~\$)|~$|\.(?:sw[pox]|tmp|bak|orig)$/i.test(filename)) return;
        }
        onChange();
    }));
}

const requestStop = () => stop.abort();
process.on("SIGINT", requestStop);
process.on("SIGTERM", requestStop);

try {
    watchers.push(watch(root, (_, filename) => {
        if (filename === null || buildFiles.has(filename)) onChange();
    }));
    watchSources("crates");
    watchSources(".cargo");
    for (const watcher of watchers) watcher.on("error", fail);

    console.log("[hot] Watching crates, Cargo.toml, Cargo.lock and .cargo. Press Ctrl+C to stop.");
    pending = true;
    startBuild();
    await new Promise<void>((done) => stop.signal.addEventListener("abort", () => done(), { once: true }));
} finally {
    stop.abort();
    clearTimeout(timer);
    for (const watcher of watchers) watcher.close();
    await build;
    await closeApp();
    await removeOldCopies(bin);
    process.off("SIGINT", requestStop);
    process.off("SIGTERM", requestStop);
}
