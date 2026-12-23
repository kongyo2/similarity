import type { ANALYZER_MODES, TYPE_FILTERS } from "./defaults.js";

export type AnalyzerMode = (typeof ANALYZER_MODES)[number];
export type TypeFilter = (typeof TYPE_FILTERS)[number];

export interface AnalyzerLocation {
  filePath: string;
  startLine: number;
  endLine: number;
  symbolName: string;
  kind: string;
}

export interface SimilarityPair {
  mode: AnalyzerMode;
  similarity: number;
  left: AnalyzerLocation;
  right: AnalyzerLocation;
  details?: Record<string, unknown>;
}

export interface SimilarityFragment {
  nodeCount: number;
  nodeType: string;
}

export interface SimilarityCluster {
  mode: AnalyzerMode;
  members: AnalyzerLocation[];
  fragment?: SimilarityFragment;
  pairCount: number;
  maxSimilarity: number;
  minSimilarity: number;
  averageSimilarity: number;
}

export interface AnalyzerWarning {
  filePath?: string;
  message: string;
}

export interface AnalyzeProjectOptions {
  paths: string[];
  cwd?: string;
  modes?: AnalyzerMode[];
  threshold?: number;
  minLines?: number;
  minTokens?: number;
  noSizePenalty?: boolean;
  sameFileOnly?: boolean;
  crossFileOnly?: boolean;
  extensions?: string[];
  exclude?: string[];
  typesOnly?: TypeFilter;
  allowCrossKind?: boolean;
  includeTypeLiterals?: boolean;
  overlapMinWindow?: number;
  overlapMaxWindow?: number;
  overlapSizeTolerance?: number;
}

export interface LoadedFile {
  filePath: string;
  content: string;
}

export interface AnalyzeReport {
  analyzedFiles: string[];
  skippedFiles: string[];
  warnings: AnalyzerWarning[];
  results: SimilarityPair[];
  byMode: Record<AnalyzerMode, SimilarityPair[]>;
  clusters: SimilarityCluster[];
  stats: {
    fileCount: number;
    pairCount: number;
    clusterCount: number;
    elapsedMs: number;
  };
}
