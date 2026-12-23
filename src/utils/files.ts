import type { Dirent } from "node:fs";
import fs from "node:fs/promises";
import path from "node:path";
import ignore, { type Ignore } from "ignore";
import { DEFAULT_EXCLUDES } from "../defaults.js";
import { errorMessage } from "./errors.js";
import { compareStrings, isInsideDirectory, normalizeExtensions, toPosixPath } from "./path.js";

export interface CollectFilesOptions {
  cwd: string;
  paths: string[];
  extensions: string[];
  exclude: string[];
}

export interface CollectFilesResult {
  files: string[];
  skipped: string[];
  warnings: string[];
}

interface IgnoreLayer {
  base: string;
  matcher: Ignore;
}

interface IgnoreRules {
  exclude: IgnoreLayer | undefined;
  gitignores: IgnoreLayer[];
  defaults: IgnoreLayer | undefined;
}

const MAX_REPOSITORY_DEPTH = 128;

function ruledOut(layer: IgnoreLayer, absolutePath: string, isDirectory: boolean) {
  const relative = toPosixPath(path.relative(layer.base, absolutePath));
  if (relative === "" || relative === ".." || relative.startsWith("../")) {
    return { ignored: false, unignored: false };
  }
  return layer.matcher.test(isDirectory ? `${relative}/` : relative);
}

function isIgnored(rules: IgnoreRules, absolutePath: string, isDirectory: boolean): boolean {
  if (rules.exclude && ruledOut(rules.exclude, absolutePath, isDirectory).ignored) {
    return true;
  }
  for (let index = rules.gitignores.length - 1; index >= 0; index -= 1) {
    const verdict = ruledOut(rules.gitignores[index] as IgnoreLayer, absolutePath, isDirectory);
    if (verdict.ignored) {
      return true;
    }
    if (verdict.unignored) {
      return false;
    }
  }
  return rules.defaults !== undefined && ruledOut(rules.defaults, absolutePath, isDirectory).ignored;
}

function extensionOf(fileName: string): string {
  return path.extname(fileName).slice(1).toLowerCase();
}

export async function collectTypeScriptFiles(
  options: CollectFilesOptions,
): Promise<CollectFilesResult> {
  const cwd = path.resolve(options.cwd);
  const extensions = new Set(normalizeExtensions(options.extensions));

  const discovered = new Set<string>();
  const skipped = new Set<string>();
  const warnings: string[] = [];

  const gitignoreCache = new Map<string, Promise<IgnoreLayer | undefined>>();
  function gitignoreOf(directory: string): Promise<IgnoreLayer | undefined> {
    let cached = gitignoreCache.get(directory);
    if (!cached) {
      cached = fs.readFile(path.join(directory, ".gitignore"), "utf8").then(
        (content) =>
          content.trim().length > 0 ? { base: directory, matcher: ignore().add(content) } : undefined,
        () => undefined,
      );
      gitignoreCache.set(directory, cached);
    }
    return cached;
  }

  const repositoryRootCache = new Map<string, Promise<string | undefined>>();
  function findRepositoryRoot(directory: string): Promise<string | undefined> {
    let cached = repositoryRootCache.get(directory);
    if (!cached) {
      cached = (async () => {
        let current = directory;
        for (let depth = 0; depth < MAX_REPOSITORY_DEPTH; depth += 1) {
          try {
            await fs.stat(path.join(current, ".git"));
            return current;
          } catch {
            // Not a repository root; keep walking up.
          }
          const parent = path.dirname(current);
          if (parent === current) {
            return undefined;
          }
          current = parent;
        }
        return undefined;
      })();
      repositoryRootCache.set(directory, cached);
    }
    return cached;
  }

  function excludeLayer(base: string): IgnoreLayer | undefined {
    return options.exclude.length > 0
      ? { base, matcher: ignore().add(options.exclude) }
      : undefined;
  }

  async function rulesFor(directory: string): Promise<IgnoreRules> {
    const insideCwd = isInsideDirectory(cwd, directory);
    const repositoryRoot = await findRepositoryRoot(directory);
    const top = repositoryRoot ?? (insideCwd ? cwd : directory);

    const gitignores: IgnoreLayer[] = [];
    const below = path.relative(top, directory);
    let current = top;
    for (const segment of ["", ...below.split(path.sep).filter((part) => part.length > 0)]) {
      current = path.join(current, segment);
      const layer = await gitignoreOf(current);
      if (layer) {
        gitignores.push(layer);
      }
    }
    return { exclude: excludeLayer(insideCwd ? cwd : top), gitignores, defaults: undefined };
  }

  async function walk(directory: string, rules: IgnoreRules): Promise<void> {
    let entries: Dirent[];
    try {
      entries = await fs.readdir(directory, { withFileTypes: true });
    } catch (error) {
      warnings.push(`Failed to read directory ${directory}: ${errorMessage(error)}`);
      return;
    }
    entries.sort((left, right) => compareStrings(left.name, right.name));

    for (const entry of entries) {
      if (entry.name.startsWith(".")) {
        continue;
      }
      const entryPath = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        if (isIgnored(rules, entryPath, true)) {
          continue;
        }
        const own = await gitignoreOf(entryPath);
        await walk(entryPath, own ? { ...rules, gitignores: [...rules.gitignores, own] } : rules);
      } else if (entry.isFile() && extensions.has(extensionOf(entry.name))) {
        if (isIgnored(rules, entryPath, false)) {
          skipped.add(entryPath);
        } else {
          discovered.add(entryPath);
        }
      }
    }
  }

  for (const targetPath of options.paths) {
    const target = path.resolve(cwd, targetPath);
    let stat: Awaited<ReturnType<typeof fs.stat>>;
    try {
      stat = await fs.stat(target);
    } catch {
      warnings.push(`Path not found or not accessible: ${targetPath}`);
      continue;
    }

    if (stat.isFile()) {
      const rules = await rulesFor(path.dirname(target));
      if (!extensions.has(extensionOf(target)) || isIgnored(rules, target, false)) {
        skipped.add(target);
      } else {
        discovered.add(target);
      }
    } else if (stat.isDirectory()) {
      const rules = await rulesFor(target);
      if (isIgnored(rules, target, true)) {
        skipped.add(target);
        continue;
      }
      await walk(target, {
        ...rules,
        defaults: { base: target, matcher: ignore().add(DEFAULT_EXCLUDES) },
      });
    } else {
      warnings.push(`Unsupported path type: ${targetPath}`);
    }
  }

  return {
    files: [...discovered].sort(compareStrings),
    skipped: [...skipped].filter((file) => !discovered.has(file)).sort(compareStrings),
    warnings,
  };
}
