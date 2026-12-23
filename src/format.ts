import { Chalk, type ChalkInstance } from "chalk";
import Table from "cli-table3";

import stringWidth from "string-width";
import { standalonePairs } from "./clusters.js";
import type {
  AnalyzeReport,
  AnalyzerLocation,
  AnalyzerMode,
  AnalyzerWarning,
  SimilarityCluster,
  SimilarityPair,
} from "./types.js";
import { toRelativePath } from "./utils/path.js";

export interface PrettyReportOptions {
  color?: boolean;
}

interface Styles {
  bold: (text: string) => string;
  warning: (text: string) => string;
  table: { head: string[]; border: string[] };
}

function stylesFor(color: boolean): Styles {
  const paint: ChalkInstance = new Chalk({ level: color ? 1 : 0 });
  return {
    bold: (text) => paint.bold(text),
    warning: (text) => paint.yellow(text),
    table: color ? { head: ["cyan"], border: ["grey"] } : { head: [], border: [] },
  };
}

const COLUMN_WIDTHS = { similarity: 12, location: 56 };
const LOCATION_TEXT_WIDTH = COLUMN_WIDTHS.location - 2;

function formatLocation(location: AnalyzerLocation, cwd: string): string {
  const relativePath = toRelativePath(location.filePath, cwd);
  return `${relativePath}:${location.startLine}-${location.endLine} ${location.symbolName}`;
}

function breakWord(word: string, width: number): string[] {
  const pieces: string[] = [];
  let piece = "";
  let pieceWidth = 0;
  let separatorEnd = 0;
  for (const character of word) {
    const characterWidth = stringWidth(character);
    while (piece.length > 0 && pieceWidth + characterWidth > width) {
      const cut = separatorEnd > 0 ? separatorEnd : piece.length;
      pieces.push(piece.slice(0, cut));
      piece = piece.slice(cut);
      pieceWidth = stringWidth(piece);
      separatorEnd = 0;
    }
    piece += character;
    pieceWidth += characterWidth;
    if (character === "/" || character === "\\") {
      separatorEnd = piece.length;
    }
  }
  pieces.push(piece);
  return pieces;
}

function wrapLongWords(text: string, width: number): string {
  return text
    .split(" ")
    .map((word) => (stringWidth(word) > width ? breakWord(word, width).join("\n") : word))
    .join(" ");
}

const MODE_WORDING: Record<AnalyzerMode, { heading: string; members: string }> = {
  functions: { heading: "Function Similarity", members: "functions" },
  types: { heading: "Type Similarity", members: "types" },
  classes: { heading: "Class Similarity", members: "classes" },
  overlap: { heading: "Overlap Detection", members: "fragments" },
};

function wordingOf(mode: AnalyzerMode): { heading: string; members: string } {
  return Object.hasOwn(MODE_WORDING, mode)
    ? MODE_WORDING[mode]
    : { heading: mode, members: "declarations" };
}

export function formatWarning(warning: AnalyzerWarning, cwd: string): string {
  if (warning.filePath === undefined || warning.message.includes(warning.filePath)) {
    return warning.message;
  }
  return `${toRelativePath(warning.filePath, cwd)}: ${warning.message}`;
}

function plural(count: number, singular: string, pluralForm = `${singular}s`): string {
  return `${count} ${count === 1 ? singular : pluralForm}`;
}

function renderCluster(
  cluster: SimilarityCluster,
  index: number,
  mode: AnalyzerMode,
  cwd: string,
  styles: Styles,
): string[] {
  const similarity = cluster.minSimilarity === cluster.maxSimilarity
    ? cluster.maxSimilarity.toFixed(3)
    : `${cluster.minSimilarity.toFixed(3)}–${cluster.maxSimilarity.toFixed(3)} ` +
      `(avg ${cluster.averageSimilarity.toFixed(3)})`;
  const shape = cluster.fragment
    ? ` (${cluster.fragment.nodeType}, ${plural(cluster.fragment.nodeCount, "node")})`
    : "";
  const lines = [
    styles.bold(
      `Cluster ${index + 1}: ${cluster.members.length} ${wordingOf(mode).members}${shape}, ` +
        `${plural(cluster.pairCount, "pairwise match", "pairwise matches")}, ` +
        `similarity ${similarity}`,
    ),
  ];
  for (const member of cluster.members) {
    lines.push(`  ${formatLocation(member, cwd)}`);
  }
  return lines;
}

function renderPairTable(pairs: SimilarityPair[], cwd: string, styles: Styles): string {
  const table = new Table({
    head: ["Similarity", "Left", "Right"],
    style: styles.table,
    wordWrap: true,
    colWidths: [COLUMN_WIDTHS.similarity, COLUMN_WIDTHS.location, COLUMN_WIDTHS.location],
  });
  const cell = (location: AnalyzerLocation) =>
    wrapLongWords(formatLocation(location, cwd), LOCATION_TEXT_WIDTH);
  for (const pair of pairs) {
    table.push([pair.similarity.toFixed(3), cell(pair.left), cell(pair.right)]);
  }
  return table.toString();
}

function renderMode(
  mode: AnalyzerMode,
  pairs: SimilarityPair[],
  reportClusters: SimilarityCluster[],
  cwd: string,
  styles: Styles,
): string {
  const lines: string[] = [];
  lines.push(styles.bold(`=== ${wordingOf(mode).heading} ===`));
  if (pairs.length === 0) {
    lines.push("No similar pairs found.");
    lines.push("");
    return lines.join("\n");
  }

  const clusters = reportClusters.filter((cluster) => cluster.mode === mode);
  const standalone = standalonePairs(mode, pairs, clusters);
  clusters.forEach((cluster, index) => {
    lines.push(...renderCluster(cluster, index, mode, cwd, styles));
    lines.push("");
  });
  if (standalone.length > 0) {
    lines.push(renderPairTable(standalone, cwd, styles));
  }

  if (clusters.length === 0) {
    lines.push(`Total pairs: ${pairs.length}`);
  } else {
    const clustered = pairs.length - standalone.length;
    lines.push(
      `Total pairs: ${pairs.length} (${clustered} in ${plural(clusters.length, "cluster")}, ` +
        `${standalone.length} standalone)`,
    );
  }
  lines.push("");
  return lines.join("\n");
}

export function formatPrettyReport(
  report: AnalyzeReport,
  cwd: string,
  modes: readonly AnalyzerMode[],
  options: PrettyReportOptions = {},
): string {
  const styles = stylesFor(options.color ?? false);
  const lines: string[] = [];
  lines.push(styles.bold("Analyzing code similarity..."));
  lines.push(`Files analyzed: ${report.stats.fileCount}`);
  lines.push(`Pairs detected: ${report.stats.pairCount}`);
  if (report.clusters.length > 0) {
    lines.push(`Duplicate clusters: ${report.clusters.length}`);
  }
  lines.push(`Elapsed: ${report.stats.elapsedMs} ms`);
  lines.push("");

  for (const mode of modes) {
    const pairs = Object.hasOwn(report.byMode, mode) ? report.byMode[mode] : [];
    lines.push(renderMode(mode, pairs, report.clusters, cwd, styles));
  }

  if (report.warnings.length > 0) {
    lines.push(styles.warning("Warnings:"));
    for (const warning of report.warnings) {
      lines.push(`- ${formatWarning(warning, cwd)}`);
    }
  }

  return lines.join("\n").trimEnd();
}

export function formatJsonReport(report: AnalyzeReport): string {
  return JSON.stringify(report, null, 2);
}
