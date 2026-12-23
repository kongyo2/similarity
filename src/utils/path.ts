import path from "node:path";

export function toPosixPath(inputPath: string): string {
  return inputPath.split(path.sep).join("/");
}

export function isInsideDirectory(directory: string, candidate: string): boolean {
  const relative = path.relative(directory, candidate);
  return relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

export function toRelativePath(filePath: string, cwd: string): string {
  const relative = path.relative(cwd, filePath);
  if (!relative || !isInsideDirectory(cwd, filePath)) {
    return toPosixPath(filePath);
  }
  return toPosixPath(relative);
}

export function normalizeExtensions(extensions: readonly string[]): string[] {
  const normalized = extensions
    .map((extension) => extension.trim().replace(/^\./, "").toLowerCase())
    .filter((extension) => extension.length > 0);
  return [...new Set(normalized)];
}

export function compareStrings(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}
