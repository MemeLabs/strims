// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { spawn } from "child_process";
import fs from "fs";
import path from "path";

import type { LoaderDefinitionFunction } from "webpack";

const TARGET = "wasm32-unknown-unknown";
const PROFILES = ["dev", "release-wasm"] as const;

type Profile = (typeof PROFILES)[number];

interface Options {
  /** "release-wasm" builds with `--locked`. */
  profile: Profile;
  features?: string[];
}

type LoaderContext = ThisParameterType<LoaderDefinitionFunction<Options>>;

/** The most stderr kept for an error message; cargo's output can be long. */
const STDERR_LIMIT = 1 << 20;

/** An error webpack reports by its message alone: the loader's stack says nothing. */
const buildError = (message: string) => Object.assign(new Error(message), { hideStack: true });

/** The tail of the build queue: each build starts once the one before it settles. */
let queue: Promise<unknown> = Promise.resolve();

/** Runs builds in this process one at a time; cargo's target dir lock orders processes. */
const serialize = <T>(task: () => Promise<T>): Promise<T> => {
  const result = queue.then(task);
  queue = result.catch(() => undefined);
  return result;
};

interface RunResult {
  code: number | null;
  signal: NodeJS.Signals | null;
  stdout: string;
  stderr: string;
}

interface RunOptions {
  cwd?: string;
  onStderr?: (chunk: string) => void;
}

/** Runs a command to completion; rejects only when it can't be started. */
const run = (command: string, args: string[], { cwd, onStderr }: RunOptions = {}) =>
  new Promise<RunResult>((resolve, reject) => {
    const child = spawn(command, args, {
      cwd,
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk: string) => {
      stderr = (stderr + chunk).slice(-STDERR_LIMIT);
      onStderr?.(chunk);
    });
    child.on("error", reject);
    child.on("close", (code, signal) => resolve({ code, signal, stdout, stderr }));
  });

const failed = (what: string, { code, signal, stderr }: RunResult) =>
  buildError(`${what} failed (${signal ? `signal ${signal}` : `exit ${code}`}):\n${stderr}`);

/** The version in the manifest's `wasm-bindgen = "=X"` pin. */
const bindgenPin = (manifest: string): string | undefined => {
  const pin =
    /^\s*wasm-bindgen\s*=\s*(?:"=\s*([^"\s]+)"|\{[^}\n]*?\bversion\s*=\s*"=\s*([^"\s]+)")/m.exec(
      manifest
    );
  return pin ? pin[1] || pin[2] : undefined;
};

/** The crate name in the manifest's `[package]` table. */
const packageName = (manifest: string): string | undefined => {
  const table = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(manifest);
  const name = table && /^\s*name\s*=\s*"([^"]+)"/m.exec(table[1]);
  return name ? name[1] : undefined;
};

/** The crate's lib target: its name with `_` for `-`, as cargo names it. */
const libName = (crate: string) => crate.replace(/-/g, "_");

/** Fails unless the wasm-bindgen CLI is the crate's pinned release, which its glue must match. */
const checkBindgen = async (crate: string, pin: string) => {
  const hint = `${crate} needs wasm-bindgen-cli ${pin}: cargo install wasm-bindgen-cli --version ${pin} --locked`;
  let out: RunResult;
  try {
    out = await run("wasm-bindgen", ["--version"]);
  } catch (e) {
    throw buildError(`${hint}\n(wasm-bindgen could not be run: ${(e as Error).message})`);
  }
  const found = /^wasm-bindgen\s+(\S+)/m.exec(out.stdout);
  if (out.code !== 0 || !found || found[1] !== pin) {
    const what = found ? `wasm-bindgen ${found[1]}` : `"${(out.stdout + out.stderr).trim()}"`;
    throw buildError(`${hint}\n(found ${what})`);
  }
};

interface Workspace {
  root: string;
  targetDir: string;
}

const workspaces = new Map<string, Workspace>();

/** The workspace root and target dir for the crate in `crateDir`, from `cargo metadata`. */
const workspace = async (crateDir: string): Promise<Workspace> => {
  const cached = workspaces.get(crateDir);
  if (cached) return cached;
  const out = await run("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    cwd: crateDir,
  });
  if (out.code !== 0) throw failed("cargo metadata", out);
  const metadata = JSON.parse(out.stdout) as { workspace_root: string; target_directory: string };
  const ws = { root: metadata.workspace_root, targetDir: metadata.target_directory };
  workspaces.set(crateDir, ws);
  return ws;
};

/** Makes the module depend on every input of the cargo build. */
const watch = (loader: LoaderContext, root: string) => {
  loader.addContextDependency(path.join(root, "crates"));
  // strims-proto's build script compiles the .proto files under schema/.
  loader.addContextDependency(path.join(root, "schema"));
  for (const file of ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", "rust-toolchain.toml"]) {
    const p = path.join(root, file);
    if (fs.existsSync(p)) {
      loader.addDependency(p);
    } else {
      loader.addMissingDependency(p);
    }
  }
};

interface CargoMessage {
  reason?: string;
  target?: { name: string; kind: string[] };
  filenames?: string[];
}

/** Builds the crate's cdylib and resolves with the path of its .wasm file. */
const cargoBuild = async (root: string, crate: string, profile: Profile, features: string[]) => {
  const lib = libName(crate);
  const args = ["build", "-p", crate, "--lib", "--target", TARGET, "--profile", profile];
  if (profile === "release-wasm") args.push("--locked");
  if (features.length > 0) args.push("--features", features.join(","));
  args.push("--message-format=json-render-diagnostics");

  const out = await run("cargo", args, {
    cwd: root,
    onStderr: (chunk) => process.stderr.write(chunk),
  }).catch((e: Error) => {
    throw buildError(`cargo could not be run: ${e.message}`);
  });
  if (out.code !== 0) throw failed(`cargo ${args.join(" ")}`, out);

  let wasm: string | undefined;
  for (const line of out.stdout.split("\n")) {
    if (!line.startsWith("{")) continue;
    const msg = JSON.parse(line) as CargoMessage;
    if (
      msg.reason === "compiler-artifact" &&
      msg.target?.name === lib &&
      msg.target.kind.includes("cdylib")
    ) {
      wasm = msg.filenames?.find((f) => f.endsWith(".wasm"));
    }
  }
  if (!wasm) throw buildError(`cargo ${args.join(" ")} reported no ${lib}.wasm`);
  return wasm;
};

const sameBytes = async (a: string, b: string) => {
  try {
    const [x, y] = await Promise.all([fs.promises.readFile(a), fs.promises.readFile(b)]);
    return x.equals(y);
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === "ENOENT") return false;
    throw e;
  }
};

/**
 * Makes `dest` hold exactly the files in `src`. A file whose bytes are
 * unchanged keeps its mtime, so webpack's watcher sees nothing new; a
 * changed one is replaced by renaming, so a reader never sees it
 * half-written. `src` and `dest` share a filesystem.
 */
const sync = async (src: string, dest: string) => {
  await fs.promises.mkdir(dest, { recursive: true });
  const entries = await fs.promises.readdir(src, { withFileTypes: true });
  const names = new Set(entries.map((e) => e.name));
  for (const e of entries) {
    const from = path.join(src, e.name);
    const to = path.join(dest, e.name);
    if (e.isDirectory()) {
      await sync(from, to);
    } else if (!(await sameBytes(from, to))) {
      await fs.promises.rename(from, to);
    }
  }
  for (const e of await fs.promises.readdir(dest, { withFileTypes: true })) {
    if (!names.has(e.name)) {
      await fs.promises.rm(path.join(dest, e.name), { recursive: true, force: true });
    }
  }
};

/** Generates the glue of `lib`'s `wasm` into `outDir` and resolves with the glue's path. */
const bindgen = async (wasm: string, lib: string, outDir: string) => {
  const parent = path.dirname(outDir);
  await fs.promises.mkdir(parent, { recursive: true });
  const tmp = await fs.promises.mkdtemp(path.join(parent, ".tmp-"));
  try {
    const args = ["--target", "web", "--no-typescript", "--out-name", lib];
    const out = await run("wasm-bindgen", [...args, "--out-dir", tmp, wasm]);
    if (out.code !== 0) throw failed(`wasm-bindgen ${args.join(" ")}`, out);
    await sync(tmp, outDir);
  } finally {
    await fs.promises.rm(tmp, { recursive: true, force: true });
  }
  return path.join(outDir, `${lib}.js`);
};

const isProfile = (p: unknown): p is Profile => (PROFILES as readonly unknown[]).includes(p);

const parseOptions = (options: Partial<Options> | undefined) => {
  const { profile, features = [] } = options ?? {};
  if (!isProfile(profile)) {
    throw buildError(`strims-wasm-loader: profile must be one of ${PROFILES.join(", ")}`);
  }
  if (!Array.isArray(features) || !features.every((f) => typeof f === "string" && f !== "")) {
    throw buildError("strims-wasm-loader: features must be an array of feature names");
  }
  return { profile, features };
};

/**
 * A webpack loader for a wasm crate's Cargo.toml. It returns a module that
 * re-exports the crate's wasm-bindgen `--target web` glue, built into
 * `<target dir>/<crate>-web/<profile>[+feature…]/`.
 */
const strimsWasmLoader: LoaderDefinitionFunction<Options> = function (manifest) {
  const { profile, features } = parseOptions(this.getOptions());
  const outName = [profile, ...[...features].sort()].join("+");
  const crateDir = path.dirname(this.resourcePath);

  return serialize(async () => {
    const crate = packageName(manifest);
    if (!crate) throw buildError(`${this.resourcePath} has no [package] name`);
    const { root, targetDir } = await workspace(crateDir);
    watch(this, root);
    const pin = bindgenPin(manifest);
    if (!pin) throw buildError(`${this.resourcePath} has no wasm-bindgen = "=X" pin`);
    await checkBindgen(crate, pin);
    const wasm = await cargoBuild(root, crate, profile, features);
    const glue = await bindgen(wasm, libName(crate), path.join(targetDir, `${crate}-web`, outName));
    const specifier = JSON.stringify(glue);
    return `export * from ${specifier};\nexport { default } from ${specifier};\n`;
  });
};

export default strimsWasmLoader;
